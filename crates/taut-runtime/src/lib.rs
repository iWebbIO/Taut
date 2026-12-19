#![forbid(unsafe_code)]
#![deny(warnings)]

//! Deterministic runtime-first agent harness with JIT micro-prompt shards and dynamic pruning.

pub mod context;
pub mod coprocessor;
pub mod executor;
pub mod registers;

pub use context::{
    estimate_tokens, AssembledContext, ContextAccounting, ContextPruner, JitContextAssembler,
    PruningRecord, PruningStats,
};
pub use coprocessor::{
    CoProcessor, CoProcessorResponse, MockCoProcessor, MockToolExecutor, NodeRequest,
    RecordedToolCall, ScopedTool, ToolCallRequest, ToolExecutionResult, ToolExecutor,
};
pub use executor::{
    EscapeTrigger, ExecutionReport, ExecutionStatus, RuntimeError, StateMachineExecutor,
    StepRecord, DEFAULT_MAX_EXECUTION_STEPS,
};
pub use registers::{RegisterStore, RegisterValue};

use taut_format::IDLE_CONTEXT_TOKENS;
use taut_router::local_routing_llm_tokens;

/// Runtime configuration for deterministic harness execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HarnessConfig {
    /// Maximum bounded retries per node before invoking the escape hatch.
    pub max_node_retries: u8,
    /// Whether intermediate tool output is pruned immediately on state transition.
    pub prune_on_transition: bool,
    /// Hard upper bound on executed state-machine steps per turn.
    pub max_steps: usize,
}

impl Default for HarnessConfig {
    fn default() -> Self {
        Self {
            max_node_retries: 2,
            prune_on_transition: true,
            max_steps: DEFAULT_MAX_EXECUTION_STEPS,
        }
    }
}

/// Returns total idle context tokens consumed prior to node activation (always zero).
pub const fn idle_context_overhead() -> usize {
    IDLE_CONTEXT_TOKENS + local_routing_llm_tokens()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_harness_enforces_pruning_and_zero_idle_overhead() {
        let cfg = HarnessConfig::default();
        assert!(cfg.prune_on_transition);
        assert_eq!(cfg.max_node_retries, 2);
        assert_eq!(cfg.max_steps, DEFAULT_MAX_EXECUTION_STEPS);
        assert_eq!(idle_context_overhead(), 0);
    }
}
