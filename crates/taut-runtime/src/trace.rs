use std::fmt::Write as _;

use taut_format::EscapeAction;

use crate::{idle_context_overhead, PruningStats};

/// Token budget and dynamic pruning summary for a single runtime turn.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TokenBudgetSummary {
    /// Always `0` per Taut's zero-idle-context invariant.
    pub idle_context_tokens: usize,
    /// Always `0` for local `int8` quantized routing.
    pub routing_llm_tokens: usize,
    /// Sum of active micro-prompt shard tokens across executed steps.
    pub total_shard_tokens: usize,
    /// Sum of JIT-assembled prompt tokens (shard + scoped tools + projected reads + user input).
    pub total_prompt_tokens: usize,
    /// Tokens consumed by broader-LLM escape-hatch escalation (`0` when completed deterministically).
    pub escalation_llm_tokens: usize,
    /// Raw intermediate tool output bytes immediately pruned across transitions.
    pub total_pruned_bytes: usize,
    /// Estimated tokens in pruned raw intermediate tool outputs.
    pub total_pruned_tokens: usize,
    /// Estimated tokens retained in compact declared state registers.
    pub total_retained_register_tokens: usize,
    /// Net tokens saved (`total_pruned_tokens - total_retained_register_tokens`).
    pub net_pruning_tokens_saved: usize,
}

impl TokenBudgetSummary {
    /// Applies cumulative [`PruningStats`] to this budget summary.
    pub fn apply_pruning(&mut self, stats: &PruningStats) {
        self.total_pruned_bytes = stats.total_pruned_bytes;
        self.total_pruned_tokens = stats.total_pruned_tokens;
        self.total_retained_register_tokens = stats.total_retained_register_tokens;
        self.net_pruning_tokens_saved = stats.net_tokens_saved();
    }
}

/// Structured event recorded during a deterministic runtime turn.
#[derive(Debug, Clone, PartialEq)]
pub enum TraceEventKind {
    LocalRoute {
        matched: bool,
        target_node_id: Option<u32>,
        confidence: Option<f32>,
        llm_tokens: usize,
    },
    NodeExecuted {
        step_index: usize,
        node_id: u32,
        attempt: u8,
        shard_tokens: u16,
        prompt_tokens: usize,
        scoped_tool_count: usize,
        confidence: f32,
    },
    ToolDispatched {
        step_index: usize,
        node_id: u32,
        tool_id: u32,
        succeeded: bool,
        pruned_bytes: usize,
        pruned_tokens: usize,
        net_tokens_saved: usize,
    },
    ToolPolicyBlocked {
        step_index: usize,
        node_id: u32,
        tool_id: u32,
        tool_name: String,
        reason: String,
    },
    FallbackTransition {
        from_node_id: u32,
        to_node_id: u32,
        reason: String,
    },
    EscapeTriggered {
        action: EscapeAction,
        reason: String,
        escalated: bool,
        escalation_tokens: usize,
    },
    TurnFinished {
        final_node_id: Option<u32>,
        completed: bool,
        escalated: bool,
    },
}

/// Sequenced trace event emitted by [`crate::StateMachineExecutor`].
#[derive(Debug, Clone, PartialEq)]
pub struct TraceEvent {
    pub seq: usize,
    pub kind: TraceEventKind,
}

/// Structured execution trace log recording routing, steps, escape transitions, and token/pruning budgets.
#[derive(Debug, Clone, PartialEq)]
pub struct ExecutionTrace {
    pub bundle_name: String,
    pub events: Vec<TraceEvent>,
    pub budget: TokenBudgetSummary,
}

impl ExecutionTrace {
    /// Creates an empty trace initialized with Taut's zero-idle-context baseline.
    pub fn new(bundle_name: impl Into<String>) -> Self {
        Self {
            bundle_name: bundle_name.into(),
            events: Vec::new(),
            budget: TokenBudgetSummary {
                idle_context_tokens: idle_context_overhead(),
                ..TokenBudgetSummary::default()
            },
        }
    }

    /// Appends a sequenced event to the trace log.
    pub fn push(&mut self, kind: TraceEventKind) {
        let seq = self.events.len();
        self.events.push(TraceEvent { seq, kind });
    }

    /// Serializes all trace events and the final budget summary as deterministic JSON Lines (NDJSON).
    pub fn to_json_lines(&self) -> String {
        let mut out = String::new();
        for event in &self.events {
            match &event.kind {
                TraceEventKind::LocalRoute {
                    matched,
                    target_node_id,
                    confidence,
                    llm_tokens,
                } => {
                    let target = target_node_id
                        .map(|id| id.to_string())
                        .unwrap_or_else(|| "null".to_string());
                    let conf = confidence
                        .map(|c| format!("{c:.4}"))
                        .unwrap_or_else(|| "null".to_string());
                    let _ = writeln!(
                        out,
                        r#"{{"seq":{},"event":"local_route","bundle":"{}","matched":{},"target_node_id":{},"confidence":{},"llm_tokens":{}}}"#,
                        event.seq,
                        escape_json(&self.bundle_name),
                        matched,
                        target,
                        conf,
                        llm_tokens
                    );
                }
                TraceEventKind::NodeExecuted {
                    step_index,
                    node_id,
                    attempt,
                    shard_tokens,
                    prompt_tokens,
                    scoped_tool_count,
                    confidence,
                } => {
                    let _ = writeln!(
                        out,
                        r#"{{"seq":{},"event":"node_executed","step_index":{},"node_id":{},"attempt":{},"shard_tokens":{},"prompt_tokens":{},"scoped_tool_count":{},"confidence":{:.4}}}"#,
                        event.seq,
                        step_index,
                        node_id,
                        attempt,
                        shard_tokens,
                        prompt_tokens,
                        scoped_tool_count,
                        confidence
                    );
                }
                TraceEventKind::ToolDispatched {
                    step_index,
                    node_id,
                    tool_id,
                    succeeded,
                    pruned_bytes,
                    pruned_tokens,
                    net_tokens_saved,
                } => {
                    let _ = writeln!(
                        out,
                        r#"{{"seq":{},"event":"tool_dispatched","step_index":{},"node_id":{},"tool_id":{},"succeeded":{},"pruned_bytes":{},"pruned_tokens":{},"net_tokens_saved":{}}}"#,
                        event.seq,
                        step_index,
                        node_id,
                        tool_id,
                        succeeded,
                        pruned_bytes,
                        pruned_tokens,
                        net_tokens_saved
                    );
                }
                TraceEventKind::ToolPolicyBlocked {
                    step_index,
                    node_id,
                    tool_id,
                    tool_name,
                    reason,
                } => {
                    let _ = writeln!(
                        out,
                        r#"{{"seq":{},"event":"tool_policy_blocked","step_index":{},"node_id":{},"tool_id":{},"tool_name":"{}","reason":"{}"}}"#,
                        event.seq,
                        step_index,
                        node_id,
                        tool_id,
                        escape_json(tool_name),
                        escape_json(reason)
                    );
                }
                TraceEventKind::FallbackTransition {
                    from_node_id,
                    to_node_id,
                    reason,
                } => {
                    let _ = writeln!(
                        out,
                        r#"{{"seq":{},"event":"fallback_transition","from_node_id":{},"to_node_id":{},"reason":"{}"}}"#,
                        event.seq,
                        from_node_id,
                        to_node_id,
                        escape_json(reason)
                    );
                }
                TraceEventKind::EscapeTriggered {
                    action,
                    reason,
                    escalated,
                    escalation_tokens,
                } => {
                    let _ = writeln!(
                        out,
                        r#"{{"seq":{},"event":"escape_triggered","action":"{}","reason":"{}","escalated":{},"escalation_tokens":{}}}"#,
                        event.seq,
                        action_label(*action),
                        escape_json(reason),
                        escalated,
                        escalation_tokens
                    );
                }
                TraceEventKind::TurnFinished {
                    final_node_id,
                    completed,
                    escalated,
                } => {
                    let final_id = final_node_id
                        .map(|id| id.to_string())
                        .unwrap_or_else(|| "null".to_string());
                    let _ = writeln!(
                        out,
                        r#"{{"seq":{},"event":"turn_finished","final_node_id":{},"completed":{},"escalated":{}}}"#,
                        event.seq, final_id, completed, escalated
                    );
                }
            }
        }
        let _ = writeln!(
            out,
            r#"{{"event":"budget_summary","bundle":"{}","idle_context_tokens":{},"routing_llm_tokens":{},"total_shard_tokens":{},"total_prompt_tokens":{},"escalation_llm_tokens":{},"total_pruned_bytes":{},"total_pruned_tokens":{},"total_retained_register_tokens":{},"net_pruning_tokens_saved":{}}}"#,
            escape_json(&self.bundle_name),
            self.budget.idle_context_tokens,
            self.budget.routing_llm_tokens,
            self.budget.total_shard_tokens,
            self.budget.total_prompt_tokens,
            self.budget.escalation_llm_tokens,
            self.budget.total_pruned_bytes,
            self.budget.total_pruned_tokens,
            self.budget.total_retained_register_tokens,
            self.budget.net_pruning_tokens_saved
        );
        out
    }

    /// Formats a concise human-readable summary of token budgets and pruning savings.
    pub fn to_summary_text(&self) -> String {
        format!(
            "bundle={} events={} idle_tokens={} routing_tokens={} shard_tokens={} prompt_tokens={} escalation_tokens={} pruned_bytes={} net_tokens_saved={}",
            self.bundle_name,
            self.events.len(),
            self.budget.idle_context_tokens,
            self.budget.routing_llm_tokens,
            self.budget.total_shard_tokens,
            self.budget.total_prompt_tokens,
            self.budget.escalation_llm_tokens,
            self.budget.total_pruned_bytes,
            self.budget.net_pruning_tokens_saved
        )
    }
}

fn action_label(action: EscapeAction) -> &'static str {
    match action {
        EscapeAction::EscalateToLlm => "escalate_to_llm",
        EscapeAction::Abort => "abort",
        EscapeAction::FallbackNode(_) => "fallback_node",
    }
}

fn escape_json(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(escaped, "\\u{:04x}", c as u32);
            }
            c => escaped.push(c),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_lines_escapes_strings_and_includes_budget_summary() {
        let mut trace = ExecutionTrace::new("ops\"demo");
        trace.push(TraceEventKind::LocalRoute {
            matched: true,
            target_node_id: Some(1),
            confidence: Some(0.9123),
            llm_tokens: 0,
        });
        trace.budget.total_shard_tokens = 36;
        trace.budget.total_prompt_tokens = 68;
        trace.budget.total_pruned_bytes = 2048;
        trace.budget.total_pruned_tokens = 320;
        trace.budget.total_retained_register_tokens = 8;
        trace.budget.net_pruning_tokens_saved = 312;

        let ndjson = trace.to_json_lines();
        let lines: Vec<&str> = ndjson.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains(r#""bundle":"ops\"demo""#));
        assert!(lines[0].contains(r#""llm_tokens":0"#));
        assert!(lines[1].contains(r#""event":"budget_summary""#));
        assert!(lines[1].contains(r#""idle_context_tokens":0"#));
        assert!(lines[1].contains(r#""net_pruning_tokens_saved":312"#));
    }
}
