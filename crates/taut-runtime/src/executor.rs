use std::fmt;

use taut_format::{
    EscapeAction, FormatError, GraphNode, TautBundle, Transition, TransitionCondition,
    TransitionTarget,
};
use taut_router::{EscapeReason, QuantizedRouter, RouteDecision, RouterConfig, RouterError};

use crate::{
    CoProcessor, ContextPruner, EscapeController, EscapeDirective, EscapeHandler, EscapeRequest,
    ExecutionTrace, HarnessConfig, JitContextAssembler, NodeRequest, PruningStats, RegisterStore,
    ToolExecutor, ToolPolicy, TraceEventKind,
};

/// Default upper bound on executed state-machine steps per turn to prevent runaway loops.
pub const DEFAULT_MAX_EXECUTION_STEPS: usize = 32;

/// Typed errors emitted by the deterministic runtime executor.
#[derive(Debug, Clone, PartialEq)]
pub enum RuntimeError {
    Format(FormatError),
    Router(RouterError),
    UnknownNode(u32),
    MissingShard {
        node_id: u32,
        shard_id: u32,
    },
    MissingTool {
        node_id: u32,
        tool_id: u32,
    },
    UnauthorizedToolCall {
        node_id: u32,
        tool_id: u32,
    },
    ToolPolicyViolation {
        node_id: u32,
        tool_id: u32,
        tool_name: String,
        reason: String,
        trace: Box<ExecutionTrace>,
    },
    UndeclaredRegisterWrite {
        node_id: u32,
        register: String,
    },
    InvalidConfidence {
        node_id: u32,
        value: f32,
    },
    MaxStepsExceeded {
        max_steps: usize,
    },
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
            Self::ToolPolicyViolation {
                node_id,
                tool_id,
                tool_name,
                reason,
                ..
            } => {
                write!(
                    f,
                    "node {node_id} tool #{tool_id} ('{tool_name}') blocked by runtime policy: {reason}"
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
#[derive(Debug, Clone, PartialEq)]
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
    /// Unexpected tool or schema failure exhausted bounded retries.
    UnexpectedToolFailure {
        node_id: u32,
        tool_id: u32,
        detail: String,
    },
}

impl EscapeTrigger {
    /// Returns the node ID associated with this trigger, if any.
    pub const fn node_id(&self) -> Option<u32> {
        match self {
            Self::RoutingEscape(_) => None,
            Self::ConfidenceBelowThreshold { node_id, .. }
            | Self::TransitionEscape { node_id }
            | Self::RetryBudgetExhausted { node_id, .. }
            | Self::UnexpectedToolFailure { node_id, .. } => Some(*node_id),
        }
    }

    /// Formats a concise diagnostic summary for structured traces and escape requests.
    pub fn diagnostic(&self) -> String {
        match self {
            Self::RoutingEscape(reason) => format!("local routing escaped: {reason:?}"),
            Self::ConfidenceBelowThreshold {
                node_id,
                confidence,
                min_confidence,
            } => format!(
                "node {node_id} confidence {confidence:.3} below threshold {min_confidence:.3}"
            ),
            Self::TransitionEscape { node_id } => {
                format!("node {node_id} followed explicit escape transition")
            }
            Self::RetryBudgetExhausted { node_id, attempts } => {
                format!("node {node_id} exhausted retry budget after {attempts} attempt(s)")
            }
            Self::UnexpectedToolFailure {
                node_id,
                tool_id,
                detail,
            } => format!("node {node_id} tool {tool_id} failed unexpectedly: {detail}"),
        }
    }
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
    /// Exited the deterministic graph via an explicit bounded escape hatch without an attached handler.
    Escaped {
        trigger: EscapeTrigger,
        action: EscapeAction,
        last_output: Option<String>,
    },
    /// Escalated to broader LLM reasoning via an [`EscapeHandler`] and resolved cleanly.
    Escalated {
        trigger: EscapeTrigger,
        output: String,
        escalation_tokens: usize,
    },
}

/// Complete report returned by [`StateMachineExecutor::run_turn`], [`StateMachineExecutor::run_turn_with_escape`],
/// or [`StateMachineExecutor::run_from_node`].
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
    /// Structured execution trace log recording events, token budgets, and pruning savings.
    pub trace: ExecutionTrace,
}

/// Deterministic state-machine executor ("Harness-as-CPU, LLM-as-Co-Processor").
pub struct StateMachineExecutor<'a> {
    bundle: &'a TautBundle,
    router: QuantizedRouter<'a>,
    config: HarnessConfig,
    tool_policy: ToolPolicy,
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
            tool_policy: ToolPolicy::default(),
        })
    }

    /// Attaches a runtime [`ToolPolicy`] enforcing side-effect denials and tool allowlists.
    pub fn with_tool_policy(mut self, tool_policy: ToolPolicy) -> Self {
        self.tool_policy = tool_policy;
        self
    }

    /// Returns the active runtime [`ToolPolicy`].
    pub fn tool_policy(&self) -> &ToolPolicy {
        &self.tool_policy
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
        self.run_turn_internal(
            user_input,
            coprocessor,
            tool_executor,
            None::<&mut NoopEscape>,
        )
    }

    /// Routes `user_input` locally at zero LLM token cost, executes the state graph, and invokes
    /// `escape_handler` whenever execution escalates to broader LLM reasoning (`EscalateToLlm`).
    pub fn run_turn_with_escape<C: CoProcessor, T: ToolExecutor, E: EscapeHandler>(
        &self,
        user_input: &str,
        coprocessor: &mut C,
        tool_executor: &mut T,
        escape_handler: &mut E,
    ) -> Result<ExecutionReport, RuntimeError> {
        self.run_turn_internal(user_input, coprocessor, tool_executor, Some(escape_handler))
    }

    fn run_turn_internal<C: CoProcessor, T: ToolExecutor, E: EscapeHandler>(
        &self,
        user_input: &str,
        coprocessor: &mut C,
        tool_executor: &mut T,
        escape_handler: Option<&mut E>,
    ) -> Result<ExecutionReport, RuntimeError> {
        let route_trace = self.router.route_hierarchical_with_trace(user_input, 3)?;
        let bundle_name = self.bundle.metadata().bundle_name.clone();

        match route_trace.final_decision {
            RouteDecision::EscapeHatch { reason } => {
                let trigger = EscapeTrigger::RoutingEscape(reason);
                let mut trace = ExecutionTrace::new(bundle_name);
                trace.budget.routing_llm_tokens = route_trace.llm_tokens_used;
                trace.push(TraceEventKind::LocalRoute {
                    matched: false,
                    target_node_id: None,
                    confidence: None,
                    llm_tokens: route_trace.llm_tokens_used,
                });

                let registers = RegisterStore::new();
                if let Some(handler) = escape_handler {
                    let req = EscapeRequest {
                        user_input: user_input.to_string(),
                        trigger: trigger.clone(),
                        action: EscapeAction::EscalateToLlm,
                        failed_node_id: None,
                        last_output: None,
                        diagnostic: trigger.diagnostic(),
                        registers: registers
                            .iter()
                            .map(|(k, v)| (k.to_string(), v.clone()))
                            .collect(),
                        steps_completed: 0,
                    };
                    let res = handler.handle_escape(&req)?;
                    trace.budget.escalation_llm_tokens = res.escalation_tokens_used;
                    trace.push(TraceEventKind::EscapeTriggered {
                        action: EscapeAction::EscalateToLlm,
                        reason: trigger.diagnostic(),
                        escalated: true,
                        escalation_tokens: res.escalation_tokens_used,
                    });
                    trace.push(TraceEventKind::TurnFinished {
                        final_node_id: None,
                        completed: false,
                        escalated: true,
                    });
                    return Ok(ExecutionReport {
                        status: ExecutionStatus::Escalated {
                            trigger,
                            output: res.output,
                            escalation_tokens: res.escalation_tokens_used,
                        },
                        routing_llm_tokens: route_trace.llm_tokens_used,
                        entry_node_id: None,
                        steps: Vec::new(),
                        registers,
                        pruning_stats: PruningStats::default(),
                        trace,
                    });
                }

                trace.push(TraceEventKind::EscapeTriggered {
                    action: EscapeAction::EscalateToLlm,
                    reason: trigger.diagnostic(),
                    escalated: false,
                    escalation_tokens: 0,
                });
                trace.push(TraceEventKind::TurnFinished {
                    final_node_id: None,
                    completed: false,
                    escalated: false,
                });
                Ok(ExecutionReport {
                    status: ExecutionStatus::Escaped {
                        trigger,
                        action: EscapeAction::EscalateToLlm,
                        last_output: None,
                    },
                    routing_llm_tokens: route_trace.llm_tokens_used,
                    entry_node_id: None,
                    steps: Vec::new(),
                    registers,
                    pruning_stats: PruningStats::default(),
                    trace,
                })
            }
            RouteDecision::Matched {
                target_node_id,
                confidence,
            } => {
                let mut trace = ExecutionTrace::new(bundle_name);
                trace.budget.routing_llm_tokens = route_trace.llm_tokens_used;
                trace.push(TraceEventKind::LocalRoute {
                    matched: true,
                    target_node_id: Some(target_node_id),
                    confidence: Some(confidence),
                    llm_tokens: route_trace.llm_tokens_used,
                });
                let mut report = self.run_from_node_internal(
                    target_node_id,
                    user_input,
                    RegisterStore::new(),
                    coprocessor,
                    tool_executor,
                    escape_handler,
                    trace,
                )?;
                report.routing_llm_tokens = route_trace.llm_tokens_used;
                report.trace.budget.routing_llm_tokens = route_trace.llm_tokens_used;
                Ok(report)
            }
        }
    }

    /// Executes the compiled state machine starting from `start_node_id`.
    pub fn run_from_node<C: CoProcessor, T: ToolExecutor>(
        &self,
        start_node_id: u32,
        user_input: &str,
        registers: RegisterStore,
        coprocessor: &mut C,
        tool_executor: &mut T,
    ) -> Result<ExecutionReport, RuntimeError> {
        let trace = ExecutionTrace::new(self.bundle.metadata().bundle_name.clone());
        self.run_from_node_internal(
            start_node_id,
            user_input,
            registers,
            coprocessor,
            tool_executor,
            None::<&mut NoopEscape>,
            trace,
        )
    }

    /// Executes from `start_node_id` with an attached [`EscapeHandler`] for `EscalateToLlm` events.
    pub fn run_from_node_with_escape<C: CoProcessor, T: ToolExecutor, E: EscapeHandler>(
        &self,
        start_node_id: u32,
        user_input: &str,
        registers: RegisterStore,
        coprocessor: &mut C,
        tool_executor: &mut T,
        escape_handler: &mut E,
    ) -> Result<ExecutionReport, RuntimeError> {
        let trace = ExecutionTrace::new(self.bundle.metadata().bundle_name.clone());
        self.run_from_node_internal(
            start_node_id,
            user_input,
            registers,
            coprocessor,
            tool_executor,
            Some(escape_handler),
            trace,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn run_from_node_internal<C: CoProcessor, T: ToolExecutor, E: EscapeHandler>(
        &self,
        start_node_id: u32,
        user_input: &str,
        mut registers: RegisterStore,
        coprocessor: &mut C,
        tool_executor: &mut T,
        mut escape_handler: Option<&mut E>,
        mut trace: ExecutionTrace,
    ) -> Result<ExecutionReport, RuntimeError> {
        if self.bundle.graph().get(start_node_id).is_none() {
            return Err(RuntimeError::UnknownNode(start_node_id));
        }

        let max_steps = self.config.max_steps.max(1);
        let mut current_node_id = start_node_id;
        let mut attempt: u8 = 0;
        let mut steps = Vec::new();
        let mut pruner = ContextPruner::new();
        let mut escape_controller = EscapeController::new(self.config.max_fallback_hops);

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

            trace.budget.total_shard_tokens += usize::from(shard_tokens);
            trace.budget.total_prompt_tokens += prompt_tokens;
            trace.push(TraceEventKind::NodeExecuted {
                step_index,
                node_id: node.node_id,
                attempt,
                shard_tokens,
                prompt_tokens,
                scoped_tool_count,
                confidence: response.confidence,
            });

            let effective_max_retries = node
                .escape_policy
                .max_retries
                .min(self.config.max_node_retries);

            let mut tool_executed = None;
            let mut tool_succeeded = None;
            let mut raw_tool_output_pruned = false;
            let mut unexpected_tool_err: Option<(u32, String)> = None;

            if let Some(call) = &response.tool_call {
                let scoped = request
                    .scoped_tools
                    .iter()
                    .find(|tool| tool.tool_id == call.tool_id)
                    .ok_or(RuntimeError::UnauthorizedToolCall {
                        node_id: node.node_id,
                        tool_id: call.tool_id,
                    })?;

                if let Err(reason) = self.tool_policy.check(scoped) {
                    trace.push(TraceEventKind::ToolPolicyBlocked {
                        step_index,
                        node_id: node.node_id,
                        tool_id: scoped.tool_id,
                        tool_name: scoped.name.clone(),
                        reason: reason.clone(),
                    });
                    trace.push(TraceEventKind::TurnFinished {
                        final_node_id: Some(node.node_id),
                        completed: false,
                        escalated: false,
                    });
                    trace.budget.apply_pruning(pruner.stats());
                    return Err(RuntimeError::ToolPolicyViolation {
                        node_id: node.node_id,
                        tool_id: scoped.tool_id,
                        tool_name: scoped.name.clone(),
                        reason,
                        trace: Box::new(trace),
                    });
                }

                match tool_executor.execute(scoped, &call.arguments) {
                    Ok(tool_result) => {
                        tool_executed = Some(call.tool_id);
                        tool_succeeded = Some(tool_result.success);

                        if self.config.prune_on_transition {
                            let rec = pruner.prune_tool_output(
                                step_index,
                                node.node_id,
                                tool_result,
                                &node.register_writes,
                                &mut registers,
                            )?;
                            raw_tool_output_pruned = true;
                            trace.push(TraceEventKind::ToolDispatched {
                                step_index,
                                node_id: node.node_id,
                                tool_id: call.tool_id,
                                succeeded: tool_succeeded == Some(true),
                                pruned_bytes: rec.pruned_bytes,
                                pruned_tokens: rec.pruned_tokens,
                                net_tokens_saved: rec.net_tokens_saved(),
                            });
                        } else {
                            registers.apply_declared_writes(
                                node.node_id,
                                &node.register_writes,
                                tool_result.extracted_registers,
                            )?;
                            trace.push(TraceEventKind::ToolDispatched {
                                step_index,
                                node_id: node.node_id,
                                tool_id: call.tool_id,
                                succeeded: tool_succeeded == Some(true),
                                pruned_bytes: 0,
                                pruned_tokens: 0,
                                net_tokens_saved: 0,
                            });
                        }
                    }
                    Err(RuntimeError::ToolFailure(detail)) => {
                        tool_executed = Some(call.tool_id);
                        tool_succeeded = Some(false);
                        unexpected_tool_err = Some((call.tool_id, detail));
                        trace.push(TraceEventKind::ToolDispatched {
                            step_index,
                            node_id: node.node_id,
                            tool_id: call.tool_id,
                            succeeded: false,
                            pruned_bytes: 0,
                            pruned_tokens: 0,
                            net_tokens_saved: 0,
                        });
                    }
                    Err(other) => return Err(other),
                }
            }

            if let Some((failed_tool_id, detail)) = unexpected_tool_err {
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
                    transition_taken: if attempt < effective_max_retries {
                        Some(TransitionTarget::Node(node.node_id))
                    } else {
                        Some(TransitionTarget::EscapeHatch)
                    },
                });
                if attempt < effective_max_retries {
                    attempt = attempt.saturating_add(1);
                    continue;
                }
                let trigger = EscapeTrigger::UnexpectedToolFailure {
                    node_id: node.node_id,
                    tool_id: failed_tool_id,
                    detail,
                };
                match escape_controller.decide(node.node_id, node.escape_policy.action) {
                    EscapeDirective::JumpToFallback(fallback_id) => {
                        trace.push(TraceEventKind::FallbackTransition {
                            from_node_id: node.node_id,
                            to_node_id: fallback_id,
                            reason: trigger.diagnostic(),
                        });
                        current_node_id = fallback_id;
                        attempt = 0;
                        continue;
                    }
                    EscapeDirective::Exit(action) => {
                        return finalize_escape(
                            user_input,
                            start_node_id,
                            trigger,
                            action,
                            Some(response.output),
                            steps,
                            registers,
                            pruner.into_stats(),
                            trace,
                            escape_handler.as_deref_mut(),
                        );
                    }
                }
            }

            registers.apply_declared_writes(
                node.node_id,
                &node.register_writes,
                response.register_writes,
            )?;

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
                match escape_controller.decide(node.node_id, node.escape_policy.action) {
                    EscapeDirective::JumpToFallback(fallback_id) => {
                        trace.push(TraceEventKind::FallbackTransition {
                            from_node_id: node.node_id,
                            to_node_id: fallback_id,
                            reason: trigger.diagnostic(),
                        });
                        current_node_id = fallback_id;
                        attempt = 0;
                        continue;
                    }
                    EscapeDirective::Exit(action) => {
                        return finalize_escape(
                            user_input,
                            start_node_id,
                            trigger,
                            action,
                            Some(response.output),
                            steps,
                            registers,
                            pruner.into_stats(),
                            trace,
                            escape_handler.as_deref_mut(),
                        );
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
                    let pruning_stats = pruner.into_stats();
                    trace.budget.apply_pruning(&pruning_stats);
                    trace.push(TraceEventKind::TurnFinished {
                        final_node_id: Some(node.node_id),
                        completed: true,
                        escalated: false,
                    });
                    return Ok(ExecutionReport {
                        status: ExecutionStatus::Completed {
                            final_node_id: node.node_id,
                            output: response.output,
                        },
                        routing_llm_tokens: 0,
                        entry_node_id: Some(start_node_id),
                        steps,
                        registers,
                        pruning_stats,
                        trace,
                    });
                }
                Some(TransitionTarget::Node(next_node_id)) => {
                    if next_node_id == node.node_id {
                        if attempt >= effective_max_retries {
                            let trigger = EscapeTrigger::RetryBudgetExhausted {
                                node_id: node.node_id,
                                attempts: attempt.saturating_add(1),
                            };
                            match escape_controller.decide(node.node_id, node.escape_policy.action)
                            {
                                EscapeDirective::JumpToFallback(fallback_id) => {
                                    trace.push(TraceEventKind::FallbackTransition {
                                        from_node_id: node.node_id,
                                        to_node_id: fallback_id,
                                        reason: trigger.diagnostic(),
                                    });
                                    current_node_id = fallback_id;
                                    attempt = 0;
                                }
                                EscapeDirective::Exit(action) => {
                                    return finalize_escape(
                                        user_input,
                                        start_node_id,
                                        trigger,
                                        action,
                                        Some(response.output),
                                        steps,
                                        registers,
                                        pruner.into_stats(),
                                        trace,
                                        escape_handler.as_deref_mut(),
                                    );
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
                Some(TransitionTarget::EscapeHatch) => {
                    let trigger = EscapeTrigger::TransitionEscape {
                        node_id: node.node_id,
                    };
                    match escape_controller.decide(node.node_id, node.escape_policy.action) {
                        EscapeDirective::JumpToFallback(fallback_id) => {
                            trace.push(TraceEventKind::FallbackTransition {
                                from_node_id: node.node_id,
                                to_node_id: fallback_id,
                                reason: trigger.diagnostic(),
                            });
                            current_node_id = fallback_id;
                            attempt = 0;
                        }
                        EscapeDirective::Exit(action) => {
                            return finalize_escape(
                                user_input,
                                start_node_id,
                                trigger,
                                action,
                                Some(response.output),
                                steps,
                                registers,
                                pruner.into_stats(),
                                trace,
                                escape_handler.as_deref_mut(),
                            );
                        }
                    }
                }
                None => {
                    if attempt < effective_max_retries {
                        attempt = attempt.saturating_add(1);
                    } else {
                        let trigger = EscapeTrigger::RetryBudgetExhausted {
                            node_id: node.node_id,
                            attempts: attempt.saturating_add(1),
                        };
                        match escape_controller.decide(node.node_id, node.escape_policy.action) {
                            EscapeDirective::JumpToFallback(fallback_id) => {
                                trace.push(TraceEventKind::FallbackTransition {
                                    from_node_id: node.node_id,
                                    to_node_id: fallback_id,
                                    reason: trigger.diagnostic(),
                                });
                                current_node_id = fallback_id;
                                attempt = 0;
                            }
                            EscapeDirective::Exit(action) => {
                                return finalize_escape(
                                    user_input,
                                    start_node_id,
                                    trigger,
                                    action,
                                    Some(response.output),
                                    steps,
                                    registers,
                                    pruner.into_stats(),
                                    trace,
                                    escape_handler.as_deref_mut(),
                                );
                            }
                        }
                    }
                }
            }
        }

        Err(RuntimeError::MaxStepsExceeded { max_steps })
    }
}

#[allow(clippy::too_many_arguments)]
fn finalize_escape<E: EscapeHandler>(
    user_input: &str,
    start_node_id: u32,
    trigger: EscapeTrigger,
    action: EscapeAction,
    last_output: Option<String>,
    steps: Vec<StepRecord>,
    registers: RegisterStore,
    pruning_stats: PruningStats,
    mut trace: ExecutionTrace,
    escape_handler: Option<&mut E>,
) -> Result<ExecutionReport, RuntimeError> {
    trace.budget.apply_pruning(&pruning_stats);

    if matches!(action, EscapeAction::EscalateToLlm) {
        if let Some(handler) = escape_handler {
            let req = EscapeRequest {
                user_input: user_input.to_string(),
                trigger: trigger.clone(),
                action,
                failed_node_id: trigger.node_id(),
                last_output,
                diagnostic: trigger.diagnostic(),
                registers: registers
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.clone()))
                    .collect(),
                steps_completed: steps.len(),
            };
            let res = handler.handle_escape(&req)?;
            trace.budget.escalation_llm_tokens = res.escalation_tokens_used;
            trace.push(TraceEventKind::EscapeTriggered {
                action,
                reason: trigger.diagnostic(),
                escalated: true,
                escalation_tokens: res.escalation_tokens_used,
            });
            trace.push(TraceEventKind::TurnFinished {
                final_node_id: None,
                completed: false,
                escalated: true,
            });
            return Ok(ExecutionReport {
                status: ExecutionStatus::Escalated {
                    trigger,
                    output: res.output,
                    escalation_tokens: res.escalation_tokens_used,
                },
                routing_llm_tokens: 0,
                entry_node_id: Some(start_node_id),
                steps,
                registers,
                pruning_stats,
                trace,
            });
        }
    }

    trace.push(TraceEventKind::EscapeTriggered {
        action,
        reason: trigger.diagnostic(),
        escalated: false,
        escalation_tokens: 0,
    });
    trace.push(TraceEventKind::TurnFinished {
        final_node_id: None,
        completed: false,
        escalated: false,
    });
    Ok(ExecutionReport {
        status: ExecutionStatus::Escaped {
            trigger,
            action,
            last_output,
        },
        routing_llm_tokens: 0,
        entry_node_id: Some(start_node_id),
        steps,
        registers,
        pruning_stats,
        trace,
    })
}

struct NoopEscape;

impl EscapeHandler for NoopEscape {
    fn handle_escape(
        &mut self,
        _request: &EscapeRequest,
    ) -> Result<crate::EscapeResolution, RuntimeError> {
        unreachable!("NoopEscape is never invoked")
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
