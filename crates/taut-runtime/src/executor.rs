use std::fmt;

use taut_format::{
    EscapeAction, FormatError, GraphNode, TautBundle, Transition, TransitionCondition,
    TransitionTarget,
};
use taut_router::{EscapeReason, QuantizedRouter, RouteDecision, RouterConfig, RouterError};

use crate::{
    CoProcessor, ContextPruner, HarnessConfig, JitContextAssembler, NodeRequest, PruningStats,
    RegisterStore, ToolExecutor,
};

/// Default upper bound on executed state-machine steps per turn to prevent runaway loops.
pub const DEFAULT_MAX_EXECUTION_STEPS: usize = 32;

/// Typed errors emitted by the deterministic runtime executor.
#[derive(Debug, Clone, PartialEq)]
pub enum RuntimeError {
    Format(FormatError),
    Router(RouterError),
    UnknownNode(u32),
    MissingShard { node_id: u32, shard_id: u32 },
    MissingTool { node_id: u32, tool_id: u32 },
    UnauthorizedToolCall { node_id: u32, tool_id: u32 },
    UndeclaredRegisterWrite { node_id: u32, register: String },
    InvalidConfidence { node_id: u32, value: f32 },
    MaxStepsExceeded { max_steps: usize },
    CoProcessorFailure(String),
    ToolFailure(String),
}

impl From<FormatError> for RuntimeError {
    fn from(err: FormatError) -> Self {
        Self::Format(err)
    }
}

impl From<RouterError> for RuntimeError {
    fn from(err: RouterError) -> Self {
        Self::Router(err)
    }
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Format(err) => write!(f, "bundle format error: {err}"),
            Self::Router(err) => write!(f, "local router error: {err}"),
            Self::UnknownNode(node_id) => write!(f, "unknown state-machine node {node_id}"),
            Self::MissingShard { node_id, shard_id } => {
                write!(f, "node {node_id} references missing shard {shard_id}")
            }
            Self::MissingTool { node_id, tool_id } => {
                write!(f, "node {node_id} references missing tool {tool_id}")
            }
            Self::UnauthorizedToolCall { node_id, tool_id } => {
                write!(
                    f,
                    "node {node_id} attempted unauthorized tool call {tool_id} outside scoped tool_ids"
                )
            }
            Self::UndeclaredRegisterWrite { node_id, register } => {
                write!(
                    f,
                    "node {node_id} attempted write to undeclared register '{register}'"
                )
            }
            Self::InvalidConfidence { node_id, value } => {
                write!(
                    f,
                    "node {node_id} returned invalid confidence {value} (expected finite 0.0..=1.0)"
                )
            }
            Self::MaxStepsExceeded { max_steps } => {
                write!(
                    f,
                    "state-machine execution exceeded maximum step budget ({max_steps})"
                )
            }
            Self::CoProcessorFailure(msg) => write!(f, "co-processor step failed: {msg}"),
            Self::ToolFailure(msg) => write!(f, "tool execution failed: {msg}"),
        }
    }
}

impl std::error::Error for RuntimeError {}

/// Reason the deterministic executor triggered an explicit escape hatch.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EscapeTrigger {
    /// Local zero-token routing declined to enter a deterministic graph.
    RoutingEscape(EscapeReason),
    /// Node co-processor confidence fell below `escape_policy.min_confidence`.
    ConfidenceBelowThreshold {
        node_id: u32,
        confidence: f32,
        min_confidence: f32,
    },
    /// A prioritized graph transition explicitly targeted `TransitionTarget::EscapeHatch`.
    TransitionEscape { node_id: u32 },
    /// Node retry budget was exhausted without a forward transition.
    RetryBudgetExhausted { node_id: u32, attempts: u8 },
}

/// Deterministic record of a single executed state-machine step.
#[derive(Debug, Clone, PartialEq)]
pub struct StepRecord {
    pub step_index: usize,
    pub node_id: u32,
    pub attempt: u8,
    pub shard_tokens: u16,
    pub prompt_tokens: usize,
    pub scoped_tool_count: usize,
    pub tool_executed: Option<u32>,
    pub tool_succeeded: Option<bool>,
    pub raw_tool_output_pruned: bool,
    pub confidence: f32,
    pub transition_taken: Option<TransitionTarget>,
}

/// Terminal outcome of a state-machine execution turn.
#[derive(Debug, Clone, PartialEq)]
pub enum ExecutionStatus {
    /// Reached a deterministic terminal state cleanly.
    Completed { final_node_id: u32, output: String },
    /// Exited the deterministic graph via an explicit bounded escape hatch.
    Escaped {
        trigger: EscapeTrigger,
        action: EscapeAction,
        last_output: Option<String>,
    },
}

/// Complete report returned by [`StateMachineExecutor::run_turn`] or [`StateMachineExecutor::run_from_node`].
#[derive(Debug, Clone, PartialEq)]
pub struct ExecutionReport {
    pub status: ExecutionStatus,
    /// LLM prompt tokens consumed during local routing (always `0`).
    pub routing_llm_tokens: usize,
    pub entry_node_id: Option<u32>,
    pub steps: Vec<StepRecord>,
    pub registers: RegisterStore,
    /// Cumulative dynamic context pruning telemetry across all tool executions in the turn.
    pub pruning_stats: PruningStats,
}

/// Deterministic state-machine executor ("Harness-as-CPU, LLM-as-Co-Processor").
pub struct StateMachineExecutor<'a> {
    bundle: &'a TautBundle,
    router: QuantizedRouter<'a>,
    config: HarnessConfig,
}

impl<'a> StateMachineExecutor<'a> {
    /// Creates an executor over a validated [`TautBundle`] using default router settings.
    pub fn new(bundle: &'a TautBundle, config: HarnessConfig) -> Result<Self, RuntimeError> {
        Self::with_router_config(bundle, config, RouterConfig::default())
    }

    /// Creates an executor with explicit [`RouterConfig`] thresholds.
    pub fn with_router_config(
        bundle: &'a TautBundle,
        config: HarnessConfig,
        router_config: RouterConfig,
    ) -> Result<Self, RuntimeError> {
        bundle.validate()?;
        let router = QuantizedRouter::from_bundle_with_config(bundle, router_config)?;
        Ok(Self {
            bundle,
            router,
            config,
        })
    }

    /// Returns the active harness configuration.
    pub const fn config(&self) -> HarnessConfig {
        self.config
    }

    /// Routes `user_input` locally at zero LLM token cost, then executes the matched state graph.
    pub fn run_turn<C: CoProcessor, T: ToolExecutor>(
        &self,
        user_input: &str,
        coprocessor: &mut C,
        tool_executor: &mut T,
    ) -> Result<ExecutionReport, RuntimeError> {
        let route_trace = self.router.route_hierarchical_with_trace(user_input, 3)?;
        match route_trace.final_decision {
            RouteDecision::EscapeHatch { reason } => Ok(ExecutionReport {
                status: ExecutionStatus::Escaped {
                    trigger: EscapeTrigger::RoutingEscape(reason),
                    action: EscapeAction::EscalateToLlm,
                    last_output: None,
                },
                routing_llm_tokens: route_trace.llm_tokens_used,
                entry_node_id: None,
                steps: Vec::new(),
                registers: RegisterStore::new(),
                pruning_stats: PruningStats::default(),
            }),
            RouteDecision::Matched { target_node_id, .. } => {
                let mut report = self.run_from_node(
                    target_node_id,
                    user_input,
                    RegisterStore::new(),
                    coprocessor,
                    tool_executor,
                )?;
                report.routing_llm_tokens = route_trace.llm_tokens_used;
                Ok(report)
            }
        }
    }

    /// Executes the compiled state machine starting from `start_node_id`.
    pub fn run_from_node<C: CoProcessor, T: ToolExecutor>(
        &self,
        start_node_id: u32,
        user_input: &str,
        mut registers: RegisterStore,
        coprocessor: &mut C,
        tool_executor: &mut T,
    ) -> Result<ExecutionReport, RuntimeError> {
        if self.bundle.graph().get(start_node_id).is_none() {
            return Err(RuntimeError::UnknownNode(start_node_id));
        }

        let max_steps = self.config.max_steps.max(1);
        let mut current_node_id = start_node_id;
        let mut attempt: u8 = 0;
        let mut steps = Vec::new();
        let mut pruner = ContextPruner::new();

        for step_index in 0..max_steps {
            let node = self
                .bundle
                .graph()
                .get(current_node_id)
                .ok_or(RuntimeError::UnknownNode(current_node_id))?;

            let assembled =
                JitContextAssembler::assemble(self.bundle, node, user_input, &registers)?;
            let prompt_tokens = assembled.accounting.total_prompt_tokens();
            let scoped_tool_count = assembled.scoped_tools.len();
            let shard_tokens = assembled.shard_token_count;

            let request = NodeRequest {
                node_id: assembled.node_id,
                user_input: user_input.to_string(),
                shard_id: assembled.shard_id,
                shard_prompt: assembled.shard_prompt,
                shard_token_count: assembled.shard_token_count,
                assembled_prompt: assembled.assembled_prompt,
                context_accounting: assembled.accounting,
                scoped_tools: assembled.scoped_tools,
                registers: assembled.registers,
                attempt,
            };

            let response = coprocessor.step(&request)?;
            if !response.confidence.is_finite() || !(0.0..=1.0).contains(&response.confidence) {
                return Err(RuntimeError::InvalidConfidence {
                    node_id: node.node_id,
                    value: response.confidence,
                });
            }

            let mut tool_executed = None;
            let mut tool_succeeded = None;
            let mut raw_tool_output_pruned = false;

            if let Some(call) = &response.tool_call {
                let scoped = request
                    .scoped_tools
                    .iter()
                    .find(|tool| tool.tool_id == call.tool_id)
                    .ok_or(RuntimeError::UnauthorizedToolCall {
                        node_id: node.node_id,
                        tool_id: call.tool_id,
                    })?;

                let tool_result = tool_executor.execute(scoped, &call.arguments)?;
                tool_executed = Some(call.tool_id);
                tool_succeeded = Some(tool_result.success);

                if self.config.prune_on_transition {
                    pruner.prune_tool_output(
                        step_index,
                        node.node_id,
                        tool_result,
                        &node.register_writes,
                        &mut registers,
                    )?;
                    raw_tool_output_pruned = true;
                } else {
                    registers.apply_declared_writes(
                        node.node_id,
                        &node.register_writes,
                        tool_result.extracted_registers,
                    )?;
                }
            }

            registers.apply_declared_writes(
                node.node_id,
                &node.register_writes,
                response.register_writes,
            )?;

            let effective_max_retries = node
                .escape_policy
                .max_retries
                .min(self.config.max_node_retries);

            let matched_transition =
                select_transition(node, tool_succeeded, &response.output, response.confidence);

            // Enforce node-level min_confidence gate unless an explicit ConfidenceBelow transition matched.
            let confidence_gate_tripped = response.confidence < node.escape_policy.min_confidence
                && !matches!(
                    matched_transition.map(|tr| &tr.condition),
                    Some(TransitionCondition::ConfidenceBelow(_))
                );

            if confidence_gate_tripped {
                let trigger = EscapeTrigger::ConfidenceBelowThreshold {
                    node_id: node.node_id,
                    confidence: response.confidence,
                    min_confidence: node.escape_policy.min_confidence,
                };
                steps.push(StepRecord {
                    step_index,
                    node_id: node.node_id,
                    attempt,
                    shard_tokens,
                    prompt_tokens,
                    scoped_tool_count,
                    tool_executed,
                    tool_succeeded,
                    raw_tool_output_pruned,
                    confidence: response.confidence,
                    transition_taken: Some(TransitionTarget::EscapeHatch),
                });
                match node.escape_policy.action {
                    EscapeAction::FallbackNode(fallback_id) => {
                        current_node_id = fallback_id;
                        attempt = 0;
                        continue;
                    }
                    action @ (EscapeAction::EscalateToLlm | EscapeAction::Abort) => {
                        return Ok(ExecutionReport {
                            status: ExecutionStatus::Escaped {
                                trigger,
                                action,
                                last_output: Some(response.output),
                            },
                            routing_llm_tokens: 0,
                            entry_node_id: Some(start_node_id),
                            steps,
                            registers,
                            pruning_stats: pruner.into_stats(),
                        });
                    }
                }
            }

            let target = match matched_transition {
                Some(tr) => Some(tr.target),
                None if node.transitions.is_empty() => Some(TransitionTarget::Terminal),
                None => None,
            };

            steps.push(StepRecord {
                step_index,
                node_id: node.node_id,
                attempt,
                shard_tokens,
                prompt_tokens,
                scoped_tool_count,
                tool_executed,
                tool_succeeded,
                raw_tool_output_pruned,
                confidence: response.confidence,
                transition_taken: target,
            });

            match target {
                Some(TransitionTarget::Terminal) => {
                    return Ok(ExecutionReport {
                        status: ExecutionStatus::Completed {
                            final_node_id: node.node_id,
                            output: response.output,
                        },
                        routing_llm_tokens: 0,
                        entry_node_id: Some(start_node_id),
                        steps,
                        registers,
                        pruning_stats: pruner.into_stats(),
                    });
                }
                Some(TransitionTarget::Node(next_node_id)) => {
                    if next_node_id == node.node_id {
                        if attempt >= effective_max_retries {
                            match node.escape_policy.action {
                                EscapeAction::FallbackNode(fallback_id) => {
                                    current_node_id = fallback_id;
                                    attempt = 0;
                                }
                                action @ (EscapeAction::EscalateToLlm | EscapeAction::Abort) => {
                                    return Ok(ExecutionReport {
                                        status: ExecutionStatus::Escaped {
                                            trigger: EscapeTrigger::RetryBudgetExhausted {
                                                node_id: node.node_id,
                                                attempts: attempt.saturating_add(1),
                                            },
                                            action,
                                            last_output: Some(response.output),
                                        },
                                        routing_llm_tokens: 0,
                                        entry_node_id: Some(start_node_id),
                                        steps,
                                        registers,
                                        pruning_stats: pruner.into_stats(),
                                    });
                                }
                            }
                        } else {
                            attempt = attempt.saturating_add(1);
                        }
                    } else {
                        current_node_id = next_node_id;
                        attempt = 0;
                    }
                }
                Some(TransitionTarget::EscapeHatch) => match node.escape_policy.action {
                    EscapeAction::FallbackNode(fallback_id) => {
                        current_node_id = fallback_id;
                        attempt = 0;
                    }
                    action @ (EscapeAction::EscalateToLlm | EscapeAction::Abort) => {
                        return Ok(ExecutionReport {
                            status: ExecutionStatus::Escaped {
                                trigger: EscapeTrigger::TransitionEscape {
                                    node_id: node.node_id,
                                },
                                action,
                                last_output: Some(response.output),
                            },
                            routing_llm_tokens: 0,
                            entry_node_id: Some(start_node_id),
                            steps,
                            registers,
                            pruning_stats: pruner.into_stats(),
                        });
                    }
                },
                None => {
                    if attempt < effective_max_retries {
                        attempt = attempt.saturating_add(1);
                    } else {
                        match node.escape_policy.action {
                            EscapeAction::FallbackNode(fallback_id) => {
                                current_node_id = fallback_id;
                                attempt = 0;
                            }
                            action @ (EscapeAction::EscalateToLlm | EscapeAction::Abort) => {
                                return Ok(ExecutionReport {
                                    status: ExecutionStatus::Escaped {
                                        trigger: EscapeTrigger::RetryBudgetExhausted {
                                            node_id: node.node_id,
                                            attempts: attempt.saturating_add(1),
                                        },
                                        action,
                                        last_output: Some(response.output),
                                    },
                                    routing_llm_tokens: 0,
                                    entry_node_id: Some(start_node_id),
                                    steps,
                                    registers,
                                    pruning_stats: pruner.into_stats(),
                                });
                            }
                        }
                    }
                }
            }
        }

        Err(RuntimeError::MaxStepsExceeded { max_steps })
    }
}

/// Evaluates outgoing transitions in ascending `priority` order (lower value = higher precedence).
fn select_transition<'a>(
    node: &'a GraphNode,
    tool_succeeded: Option<bool>,
    output: &str,
    confidence: f32,
) -> Option<&'a Transition> {
    let mut ordered: Vec<(usize, &'a Transition)> = node.transitions.iter().enumerate().collect();
    ordered.sort_by_key(|(idx, tr)| (tr.priority, *idx));

    for (_, tr) in ordered {
        let matches = match &tr.condition {
            TransitionCondition::ToolSuccess => tool_succeeded == Some(true),
            TransitionCondition::ToolFailure => tool_succeeded == Some(false),
            TransitionCondition::MatchOutput(pattern) => output.contains(pattern.as_str()),
            TransitionCondition::ConfidenceBelow(threshold) => confidence < *threshold,
            TransitionCondition::Always => true,
        };
        if matches {
            return Some(tr);
        }
    }

    None
}
