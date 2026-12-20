use std::collections::{BTreeMap, BTreeSet, VecDeque};

use taut_format::EscapeAction;

use crate::{EscapeTrigger, RegisterValue, RuntimeError};

/// Default upper bound on consecutive `FallbackNode` hops before forcing terminal escalation.
pub const DEFAULT_MAX_FALLBACK_HOPS: u8 = 2;

/// Structured handoff payload sent to an [`EscapeHandler`] when deterministic execution escalates.
///
/// Contains only clean typed registers and bounded diagnostics—never raw pruned tool outputs.
#[derive(Debug, Clone, PartialEq)]
pub struct EscapeRequest {
    pub user_input: String,
    pub trigger: EscapeTrigger,
    pub action: EscapeAction,
    pub failed_node_id: Option<u32>,
    pub last_output: Option<String>,
    pub diagnostic: String,
    pub registers: BTreeMap<String, RegisterValue>,
    pub steps_completed: usize,
}

/// Resolution returned by a broader-reasoning [`EscapeHandler`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EscapeResolution {
    pub output: String,
    pub escalation_tokens_used: usize,
}

impl EscapeResolution {
    /// Creates a resolved escalation response with explicit token accounting.
    pub fn new(output: impl Into<String>, escalation_tokens_used: usize) -> Self {
        Self {
            output: output.into(),
            escalation_tokens_used,
        }
    }
}

/// Pluggable broader-LLM escalation handler invoked only when the deterministic graph escapes.
pub trait EscapeHandler {
    fn handle_escape(&mut self, request: &EscapeRequest) -> Result<EscapeResolution, RuntimeError>;
}

/// Deterministic offline [`EscapeHandler`] for unit and integration testing.
#[derive(Debug, Default)]
pub struct MockEscapeHandler {
    scripted: VecDeque<Result<EscapeResolution, String>>,
    fallback: Option<EscapeResolution>,
    recorded_requests: Vec<EscapeRequest>,
}

impl MockEscapeHandler {
    /// Creates an empty mock escape handler.
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues a deterministic escalation resolution (consumed in FIFO order).
    pub fn enqueue_resolution(&mut self, resolution: EscapeResolution) -> &mut Self {
        self.scripted.push_back(Ok(resolution));
        self
    }

    /// Queues a deterministic escalation error.
    pub fn enqueue_error(&mut self, message: impl Into<String>) -> &mut Self {
        self.scripted.push_back(Err(message.into()));
        self
    }

    /// Configures a default resolution when no queued item remains.
    pub fn with_default(mut self, resolution: EscapeResolution) -> Self {
        self.fallback = Some(resolution);
        self
    }

    /// Returns all [`EscapeRequest`]s received by this handler in order.
    pub fn recorded_requests(&self) -> &[EscapeRequest] {
        &self.recorded_requests
    }
}

impl EscapeHandler for MockEscapeHandler {
    fn handle_escape(&mut self, request: &EscapeRequest) -> Result<EscapeResolution, RuntimeError> {
        self.recorded_requests.push(request.clone());
        if let Some(next) = self.scripted.pop_front() {
            return next.map_err(RuntimeError::CoProcessorFailure);
        }
        if let Some(fallback) = &self.fallback {
            return Ok(fallback.clone());
        }
        Err(RuntimeError::CoProcessorFailure(
            "no scripted escape resolution queued".to_string(),
        ))
    }
}

/// Directive returned by [`EscapeController::decide`] when a node hits an escape condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscapeDirective {
    /// Jump to a bounded fallback node inside the compiled graph.
    JumpToFallback(u32),
    /// Exit the deterministic graph with the specified terminal [`EscapeAction`].
    Exit(EscapeAction),
}

/// Bounded controller preventing infinite fallback loops during escape handling.
#[derive(Debug, Clone)]
pub struct EscapeController {
    max_fallback_hops: u8,
    fallback_hops_used: u8,
    visited_fallbacks: BTreeSet<u32>,
}

impl Default for EscapeController {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_FALLBACK_HOPS)
    }
}

impl EscapeController {
    /// Creates a new controller with an explicit fallback hop cap.
    pub fn new(max_fallback_hops: u8) -> Self {
        Self {
            max_fallback_hops,
            fallback_hops_used: 0,
            visited_fallbacks: BTreeSet::new(),
        }
    }

    /// Evaluates a node's [`EscapeAction`] against remaining fallback budget and cycle guards.
    ///
    /// If a `FallbackNode` would exceed `max_fallback_hops` or revisit an earlier fallback node,
    /// the controller escalates cleanly to [`EscapeAction::EscalateToLlm`].
    pub fn decide(&mut self, from_node_id: u32, action: EscapeAction) -> EscapeDirective {
        match action {
            EscapeAction::FallbackNode(target_id) => {
                let cyclic =
                    target_id == from_node_id || self.visited_fallbacks.contains(&target_id);
                if cyclic || self.fallback_hops_used >= self.max_fallback_hops {
                    EscapeDirective::Exit(EscapeAction::EscalateToLlm)
                } else {
                    self.fallback_hops_used = self.fallback_hops_used.saturating_add(1);
                    self.visited_fallbacks.insert(from_node_id);
                    self.visited_fallbacks.insert(target_id);
                    EscapeDirective::JumpToFallback(target_id)
                }
            }
            EscapeAction::EscalateToLlm | EscapeAction::Abort => EscapeDirective::Exit(action),
        }
    }

    /// Returns how many fallback hops have been consumed during this turn.
    pub const fn fallback_hops_used(&self) -> u8 {
        self.fallback_hops_used
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_controller_bounds_fallback_hops_and_breaks_cycles() {
        let mut ctrl = EscapeController::new(2);
        assert_eq!(
            ctrl.decide(1, EscapeAction::FallbackNode(2)),
            EscapeDirective::JumpToFallback(2)
        );
        // Revisiting node 2 must break the cycle and escalate.
        assert_eq!(
            ctrl.decide(3, EscapeAction::FallbackNode(2)),
            EscapeDirective::Exit(EscapeAction::EscalateToLlm)
        );
        // Second distinct hop succeeds.
        assert_eq!(
            ctrl.decide(2, EscapeAction::FallbackNode(4)),
            EscapeDirective::JumpToFallback(4)
        );
        assert_eq!(ctrl.fallback_hops_used(), 2);
        // Third hop exceeds budget and escalates.
        assert_eq!(
            ctrl.decide(4, EscapeAction::FallbackNode(5)),
            EscapeDirective::Exit(EscapeAction::EscalateToLlm)
        );
    }
}
