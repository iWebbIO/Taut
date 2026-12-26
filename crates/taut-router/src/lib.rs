#![forbid(unsafe_code)]
#![deny(warnings)]

//! Zero-token local quantized routing engine for `.taut` bundles.

pub mod encoder;
pub mod engine;

pub use encoder::{
    cosine_similarity_f32, quantize_symmetric_i8, quantized_dot_slices, FeatureEncoder,
    QuantizedVector, RouterError, DEFAULT_VECTOR_DIM,
};
pub use engine::{
    HierarchicalRouteTrace, QuantizedRouter, RouteCandidate, RouteHop, RouteTrace, RouterConfig,
    DEFAULT_AMBIGUITY_MARGIN, MAX_HIERARCHY_DEPTH,
};

use taut_format::IDLE_CONTEXT_TOKENS;

/// Reason why local routing deferred execution to the runtime escape hatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscapeReason {
    /// No routing vectors were loaded in the bundle index.
    EmptyIndex,
    /// Top similarity score fell below the node's `min_confidence` gate.
    BelowConfidenceThreshold,
    /// Margin between top-1 and top-2 candidates was too narrow to route deterministically.
    AmbiguousMargin,
}

/// Outcome of a zero-token local routing pass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RouteDecision {
    /// Deterministically routed to a compiled state-machine node.
    Matched {
        target_node_id: u32,
        confidence: f32,
    },
    /// Escalated to broader LLM reasoning via the explicit escape hatch.
    EscapeHatch { reason: EscapeReason },
}

/// Returns the LLM prompt token cost of local routing (always zero).
pub const fn local_routing_llm_tokens() -> usize {
    IDLE_CONTEXT_TOKENS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_routing_incurs_zero_llm_tokens() {
        assert_eq!(local_routing_llm_tokens(), 0);
    }

    #[test]
    fn route_decision_variants_are_distinct() {
        let matched = RouteDecision::Matched {
            target_node_id: 7,
            confidence: 0.95,
        };
        let escaped = RouteDecision::EscapeHatch {
            reason: EscapeReason::BelowConfidenceThreshold,
        };
        assert_ne!(matched, escaped);
    }
}
