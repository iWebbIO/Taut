use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use taut_format::{TautBundle, VectorEntry, VectorIndex};

use crate::encoder::{quantized_dot_slices, FeatureEncoder, QuantizedVector, RouterError};
use crate::{local_routing_llm_tokens, EscapeReason, RouteDecision};

/// Default minimum score separation required between top-1 and top-2 equal-priority
/// target nodes before routing deterministically instead of escalating.
pub const DEFAULT_AMBIGUITY_MARGIN: f32 = 0.05;

/// Default maximum hierarchical sub-rule hops permitted in a single local routing pass.
pub const MAX_HIERARCHY_DEPTH: usize = 8;

/// Configuration governing deterministic local routing gates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RouterConfig {
    /// Minimum similarity margin between the top two distinct target nodes when
    /// `top1.priority <= top2.priority`. Values in `[0.0, 1.0]`.
    pub ambiguity_margin: f32,
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            ambiguity_margin: DEFAULT_AMBIGUITY_MARGIN,
        }
    }
}

impl RouterConfig {
    /// Creates and validates a new [`RouterConfig`].
    pub fn new(ambiguity_margin: f32) -> Result<Self, RouterError> {
        let cfg = Self { ambiguity_margin };
        cfg.validate()?;
        Ok(cfg)
    }

    /// Validates that `ambiguity_margin` is finite and within `[0.0, 1.0]`.
    pub fn validate(&self) -> Result<(), RouterError> {
        if !self.ambiguity_margin.is_finite() || !(0.0..=1.0).contains(&self.ambiguity_margin) {
            return Err(RouterError::InvalidAmbiguityMargin);
        }
        Ok(())
    }
}

/// A scored candidate target node produced by a local quantized routing pass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RouteCandidate {
    /// Target state-machine node ID in the bundle graph.
    pub target_node_id: u32,
    /// Approximate cosine similarity in `[-1.0, 1.0]` computed from `int8` dot product.
    pub score: f32,
    /// Minimum confidence required by the winning trigger entry.
    pub min_confidence: f32,
    /// Tie-breaker priority from the winning trigger entry (higher wins).
    pub priority: u16,
    /// Original index of the winning [`VectorEntry`] inside the [`VectorIndex`].
    pub entry_index: usize,
}

/// Structured trace of a single-level zero-token local routing evaluation.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteTrace {
    /// Final routing decision for this scope (deterministic node match or escape hatch).
    pub decision: RouteDecision,
    /// Ranked top-k distinct target node candidates within this scope.
    pub candidates: Vec<RouteCandidate>,
    /// LLM prompt tokens consumed by routing (always `0`).
    pub llm_tokens_used: usize,
}

/// Single hop recorded during hierarchical root-to-sub-rule routing.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteHop {
    /// Scope evaluated in this hop (`None` = root router, `Some(node_id)` = node sub-rules).
    pub scope_node_id: Option<u32>,
    /// Detailed trace of this scope's evaluation.
    pub trace: RouteTrace,
}

/// Full trace of a hierarchical local routing traversal across root and node-scoped sub-rules.
#[derive(Debug, Clone, PartialEq)]
pub struct HierarchicalRouteTrace {
    /// Final decision reached after descending all applicable sub-rule tables.
    pub final_decision: RouteDecision,
    /// Ordered sequence of routing hops starting from the root scope (`None`).
    pub hops: Vec<RouteHop>,
    /// Total LLM prompt tokens consumed across all hops (always `0`).
    pub llm_tokens_used: usize,
}

/// Fast, zero-token local quantized routing engine over a `.taut` [`VectorIndex`].
#[derive(Debug, Clone)]
pub struct QuantizedRouter<'a> {
    index: &'a VectorIndex,
    encoder: FeatureEncoder,
    config: RouterConfig,
}

impl<'a> QuantizedRouter<'a> {
    /// Constructs a router over a [`VectorIndex`] using [`RouterConfig::default`].
    pub fn new(index: &'a VectorIndex) -> Result<Self, RouterError> {
        Self::with_config(index, RouterConfig::default())
    }

    /// Constructs a router directly from a decoded [`TautBundle`].
    pub fn from_bundle(bundle: &'a TautBundle) -> Result<Self, RouterError> {
        Self::new(bundle.vectors())
    }

    /// Constructs a router directly from a decoded [`TautBundle`] with custom config.
    pub fn from_bundle_with_config(
        bundle: &'a TautBundle,
        config: RouterConfig,
    ) -> Result<Self, RouterError> {
        Self::with_config(bundle.vectors(), config)
    }

    /// Constructs a router over a [`VectorIndex`] with explicit [`RouterConfig`].
    pub fn with_config(index: &'a VectorIndex, config: RouterConfig) -> Result<Self, RouterError> {
        config.validate()?;
        let encoder = FeatureEncoder::new(index.vector_dim())?;
        Ok(Self {
            index,
            encoder,
            config,
        })
    }

    /// Returns the active [`RouterConfig`].
    pub const fn config(&self) -> RouterConfig {
        self.config
    }

    /// Returns the local [`FeatureEncoder`] sized to this index's `vector_dim`.
    pub const fn encoder(&self) -> FeatureEncoder {
        self.encoder
    }

    /// Returns `true` if the vector index contains at least one sub-rule scoped to `scope_node_id`.
    pub fn has_sub_rules(&self, scope_node_id: u32) -> bool {
        self.index
            .entries()
            .iter()
            .any(|e| e.scope_node_id == Some(scope_node_id))
    }

    /// Scores a single [`VectorEntry`] against a pre-encoded [`QuantizedVector`].
    pub fn score_entry(query: &QuantizedVector, entry: &VectorEntry) -> Result<f32, RouterError> {
        quantized_dot_slices(&query.values, query.scale, &entry.values, entry.scale)
    }

    /// Ranks up to `k` distinct root-level target nodes for `query_text`.
    pub fn top_k_root(
        &self,
        query_text: &str,
        k: usize,
    ) -> Result<Vec<RouteCandidate>, RouterError> {
        let query = self.encoder.encode_quantized(query_text);
        self.top_k_root_vector(&query, k)
    }

    /// Ranks up to `k` distinct root-level target nodes for a pre-quantized vector.
    pub fn top_k_root_vector(
        &self,
        query: &QuantizedVector,
        k: usize,
    ) -> Result<Vec<RouteCandidate>, RouterError> {
        let mut ranked = self.rank_scoped_candidates(None, query)?;
        ranked.truncate(k);
        Ok(ranked)
    }

    /// Ranks up to `k` distinct sub-rule target nodes scoped under `scope_node_id`.
    pub fn top_k_scoped(
        &self,
        scope_node_id: u32,
        query_text: &str,
        k: usize,
    ) -> Result<Vec<RouteCandidate>, RouterError> {
        let query = self.encoder.encode_quantized(query_text);
        self.top_k_scoped_vector(scope_node_id, &query, k)
    }

    /// Ranks up to `k` distinct sub-rule target nodes scoped under `scope_node_id`.
    pub fn top_k_scoped_vector(
        &self,
        scope_node_id: u32,
        query: &QuantizedVector,
        k: usize,
    ) -> Result<Vec<RouteCandidate>, RouterError> {
        let mut ranked = self.rank_scoped_candidates(Some(scope_node_id), query)?;
        ranked.truncate(k);
        Ok(ranked)
    }

    /// Routes `query_text` against root-level routing vectors with zero LLM tokens.
    pub fn route(&self, query_text: &str) -> Result<RouteDecision, RouterError> {
        Ok(self.route_with_trace(query_text, 2)?.decision)
    }

    /// Routes `query_text` against root-level vectors and returns a [`RouteTrace`].
    pub fn route_with_trace(
        &self,
        query_text: &str,
        top_k: usize,
    ) -> Result<RouteTrace, RouterError> {
        let query = self.encoder.encode_quantized(query_text);
        self.route_vector_with_trace(&query, top_k)
    }

    /// Routes a pre-quantized vector against root-level vectors and returns a [`RouteTrace`].
    pub fn route_vector_with_trace(
        &self,
        query: &QuantizedVector,
        top_k: usize,
    ) -> Result<RouteTrace, RouterError> {
        self.route_in_scope_vector(None, query, top_k)
    }

    /// Routes `query_text` against sub-rules scoped to `scope_node_id`.
    pub fn route_scoped(
        &self,
        scope_node_id: u32,
        query_text: &str,
    ) -> Result<RouteDecision, RouterError> {
        Ok(self
            .route_scoped_with_trace(scope_node_id, query_text, 2)?
            .decision)
    }

    /// Routes `query_text` against sub-rules scoped to `scope_node_id` with trace details.
    pub fn route_scoped_with_trace(
        &self,
        scope_node_id: u32,
        query_text: &str,
        top_k: usize,
    ) -> Result<RouteTrace, RouterError> {
        let query = self.encoder.encode_quantized(query_text);
        self.route_scoped_vector_with_trace(scope_node_id, &query, top_k)
    }

    /// Routes a pre-quantized vector against sub-rules scoped to `scope_node_id`.
    pub fn route_scoped_vector_with_trace(
        &self,
        scope_node_id: u32,
        query: &QuantizedVector,
        top_k: usize,
    ) -> Result<RouteTrace, RouterError> {
        self.route_in_scope_vector(Some(scope_node_id), query, top_k)
    }

    /// Performs hierarchical routing starting at the root table and descending into
    /// node-scoped sub-rule tables while matching nodes define sub-rules.
    pub fn route_hierarchical(&self, query_text: &str) -> Result<RouteDecision, RouterError> {
        Ok(self
            .route_hierarchical_with_trace(query_text, 2)?
            .final_decision)
    }

    /// Performs hierarchical routing with a full hop-by-hop [`HierarchicalRouteTrace`],
    /// encoding `query_text` only once and guarding against cyclic scopes.
    pub fn route_hierarchical_with_trace(
        &self,
        query_text: &str,
        top_k: usize,
    ) -> Result<HierarchicalRouteTrace, RouterError> {
        let query = self.encoder.encode_quantized(query_text);
        self.route_hierarchical_vector_with_trace(&query, top_k, MAX_HIERARCHY_DEPTH)
    }

    /// Performs hierarchical routing over a pre-quantized vector with an explicit hop cap.
    pub fn route_hierarchical_vector_with_trace(
        &self,
        query: &QuantizedVector,
        top_k: usize,
        max_depth: usize,
    ) -> Result<HierarchicalRouteTrace, RouterError> {
        let mut hops = Vec::new();
        let mut visited_scopes: HashSet<u32> = HashSet::new();
        let mut current_scope: Option<u32> = None;

        let max_hops = max_depth.max(1);
        let final_decision = loop {
            let trace = self.route_in_scope_vector(current_scope, query, top_k)?;
            let decision = trace.decision;
            hops.push(RouteHop {
                scope_node_id: current_scope,
                trace,
            });

            match decision {
                RouteDecision::Matched { target_node_id, .. } => {
                    if hops.len() >= max_hops
                        || !self.has_sub_rules(target_node_id)
                        || !visited_scopes.insert(target_node_id)
                    {
                        break decision;
                    }
                    current_scope = Some(target_node_id);
                }
                RouteDecision::EscapeHatch { .. } => break decision,
            }
        };

        Ok(HierarchicalRouteTrace {
            final_decision,
            hops,
            llm_tokens_used: local_routing_llm_tokens(),
        })
    }

    fn route_in_scope_vector(
        &self,
        scope_node_id: Option<u32>,
        query: &QuantizedVector,
        top_k: usize,
    ) -> Result<RouteTrace, RouterError> {
        let mut ranked = self.rank_scoped_candidates(scope_node_id, query)?;
        let decision = evaluate_candidates(&ranked, self.config.ambiguity_margin);
        ranked.truncate(top_k);
        Ok(RouteTrace {
            decision,
            candidates: ranked,
            llm_tokens_used: local_routing_llm_tokens(),
        })
    }

    fn rank_scoped_candidates(
        &self,
        scope_node_id: Option<u32>,
        query: &QuantizedVector,
    ) -> Result<Vec<RouteCandidate>, RouterError> {
        let expected_dim = usize::from(self.index.vector_dim());
        if query.dim() != expected_dim {
            return Err(RouterError::DimensionMismatch {
                expected: expected_dim,
                actual: query.dim(),
            });
        }

        // Keep the strongest trigger vector per distinct target_node_id so multiple
        // triggers pointing to the same node never self-collide on ambiguity margin.
        let mut best_by_target: HashMap<u32, RouteCandidate> = HashMap::new();
        for (entry_index, entry) in self.index.entries().iter().enumerate() {
            if entry.scope_node_id != scope_node_id {
                continue;
            }
            let score = Self::score_entry(query, entry)?;
            let candidate = RouteCandidate {
                target_node_id: entry.target_node_id,
                score,
                min_confidence: entry.min_confidence,
                priority: entry.priority,
                entry_index,
            };
            match best_by_target.get(&candidate.target_node_id) {
                Some(existing) if cmp_candidates(&candidate, existing) != Ordering::Less => {}
                _ => {
                    best_by_target.insert(candidate.target_node_id, candidate);
                }
            }
        }

        let mut ranked: Vec<RouteCandidate> = best_by_target.into_values().collect();
        ranked.sort_by(cmp_candidates);
        Ok(ranked)
    }
}

fn evaluate_candidates(ranked: &[RouteCandidate], ambiguity_margin: f32) -> RouteDecision {
    let Some(&top1) = ranked.first() else {
        return RouteDecision::EscapeHatch {
            reason: EscapeReason::EmptyIndex,
        };
    };

    if top1.score < top1.min_confidence {
        return RouteDecision::EscapeHatch {
            reason: EscapeReason::BelowConfidenceThreshold,
        };
    }

    if let Some(&top2) = ranked.get(1) {
        let margin = top1.score - top2.score;
        if margin < ambiguity_margin && top1.priority <= top2.priority {
            return RouteDecision::EscapeHatch {
                reason: EscapeReason::AmbiguousMargin,
            };
        }
    }

    RouteDecision::Matched {
        target_node_id: top1.target_node_id,
        confidence: top1.score,
    }
}

fn cmp_candidates(a: &RouteCandidate, b: &RouteCandidate) -> Ordering {
    b.score
        .total_cmp(&a.score)
        .then_with(|| b.priority.cmp(&a.priority))
        .then_with(|| a.target_node_id.cmp(&b.target_node_id))
        .then_with(|| a.entry_index.cmp(&b.entry_index))
}

#[cfg(test)]
mod tests {
    use super::*;
    use taut_format::{
        BundleMetadata, EscapeAction, EscapePolicy, GraphNode, ShardRecord, ShardTable,
        SideEffectClass, StateGraph, TautBundle, ToolRecord, ToolRegistry, Transition,
        TransitionCondition, TransitionTarget,
    };

    fn make_entry(
        enc: &FeatureEncoder,
        target_node_id: u32,
        text: &str,
        min_confidence: f32,
        priority: u16,
    ) -> VectorEntry {
        let q = enc.encode_quantized(text);
        VectorEntry::new(target_node_id, q.scale, min_confidence, priority, q.values).unwrap()
    }

    fn make_scoped_entry(
        enc: &FeatureEncoder,
        scope_node_id: u32,
        target_node_id: u32,
        text: &str,
        min_confidence: f32,
        priority: u16,
    ) -> VectorEntry {
        let q = enc.encode_quantized(text);
        VectorEntry::scoped(
            scope_node_id,
            target_node_id,
            q.scale,
            min_confidence,
            priority,
            q.values,
        )
        .unwrap()
    }

    fn sample_bundle(enc: &FeatureEncoder) -> TautBundle {
        let metadata = BundleMetadata::new(
            "router-demo",
            "0.1.0",
            "tautc/0.1.0",
            0,
            vec!["refunds".to_owned(), "github".to_owned()],
        )
        .unwrap();
        let shards = ShardTable::new(vec![
            ShardRecord::minimal_guard(1, 10, "Verify refund eligibility.").unwrap(),
            ShardRecord::minimal_guard(2, 10, "Inspect open GitHub PRs.").unwrap(),
        ])
        .unwrap();
        let tools = ToolRegistry::new(vec![
            ToolRecord::new(
                1,
                "issue_refund",
                br#"{"order_id":"string"}"#.to_vec(),
                SideEffectClass::StateMutating,
            )
            .unwrap(),
            ToolRecord::new(
                2,
                "list_prs",
                br#"{"repo":"string"}"#.to_vec(),
                SideEffectClass::ReadOnly,
            )
            .unwrap(),
        ])
        .unwrap();
        let vectors = VectorIndex::new(
            enc.dim(),
            vec![
                make_entry(enc, 10, "issue refund for damaged order", 0.45, 1),
                make_entry(enc, 10, "refund my broken shipment", 0.45, 1),
                make_entry(enc, 20, "list open github pull requests", 0.45, 1),
            ],
        )
        .unwrap();
        let graph = StateGraph::new(vec![
            GraphNode {
                node_id: 10,
                shard_id: 1,
                tool_ids: vec![1],
                register_reads: vec![],
                register_writes: vec![],
                transitions: vec![Transition {
                    priority: 1,
                    condition: TransitionCondition::Always,
                    target: TransitionTarget::Terminal,
                }],
                escape_policy: EscapePolicy::new(1, 0.45, EscapeAction::EscalateToLlm).unwrap(),
            },
            GraphNode {
                node_id: 20,
                shard_id: 2,
                tool_ids: vec![2],
                register_reads: vec![],
                register_writes: vec![],
                transitions: vec![Transition {
                    priority: 1,
                    condition: TransitionCondition::Always,
                    target: TransitionTarget::Terminal,
                }],
                escape_policy: EscapePolicy::new(1, 0.45, EscapeAction::EscalateToLlm).unwrap(),
            },
        ])
        .unwrap();
        TautBundle::new(metadata, 10, shards, tools, vectors, graph).unwrap()
    }

    #[test]
    fn routes_from_taut_bundle_with_zero_llm_tokens_and_deduplicates_triggers() {
        let enc = FeatureEncoder::new(128).unwrap();
        let bundle = sample_bundle(&enc);
        let router = QuantizedRouter::from_bundle(&bundle).unwrap();

        let trace = router
            .route_with_trace("please refund my damaged order", 5)
            .unwrap();
        assert_eq!(trace.llm_tokens_used, 0);
        // Only 2 distinct target nodes (10 and 20) despite 3 vector entries.
        assert_eq!(trace.candidates.len(), 2);
        assert_eq!(trace.candidates[0].target_node_id, 10);
        assert_eq!(trace.candidates[1].target_node_id, 20);
        match trace.decision {
            RouteDecision::Matched {
                target_node_id,
                confidence,
            } => {
                assert_eq!(target_node_id, 10);
                assert!(confidence > 0.55);
            }
            other => panic!("expected matched route for node 10, got {other:?}"),
        }

        let pr_decision = router.route("show open github pull requests").unwrap();
        match pr_decision {
            RouteDecision::Matched { target_node_id, .. } => assert_eq!(target_node_id, 20),
            other => panic!("expected matched route for node 20, got {other:?}"),
        }
    }

    #[test]
    fn escapes_on_empty_or_scoped_only_index() {
        let enc = FeatureEncoder::new(64).unwrap();
        let empty = VectorIndex::new(64, vec![]).unwrap();
        let router = QuantizedRouter::new(&empty).unwrap();
        assert_eq!(
            router.route("anything").unwrap(),
            RouteDecision::EscapeHatch {
                reason: EscapeReason::EmptyIndex,
            }
        );

        let scoped_only = VectorIndex::new(
            64,
            vec![make_scoped_entry(
                &enc,
                10,
                11,
                "scoped subrule only",
                0.3,
                1,
            )],
        )
        .unwrap();
        let scoped_router = QuantizedRouter::new(&scoped_only).unwrap();
        assert_eq!(
            scoped_router.route("scoped subrule only").unwrap(),
            RouteDecision::EscapeHatch {
                reason: EscapeReason::EmptyIndex,
            }
        );
        assert!(scoped_router.has_sub_rules(10));
        assert!(!scoped_router.has_sub_rules(99));
        match scoped_router
            .route_scoped(10, "scoped subrule only")
            .unwrap()
        {
            RouteDecision::Matched { target_node_id, .. } => assert_eq!(target_node_id, 11),
            other => panic!("expected scoped match for node 11, got {other:?}"),
        }
    }

    #[test]
    fn escapes_when_below_confidence_threshold() {
        let enc = FeatureEncoder::new(128).unwrap();
        let index = VectorIndex::new(
            128,
            vec![make_entry(
                &enc,
                1,
                "issue refund for damaged order",
                0.85,
                1,
            )],
        )
        .unwrap();
        let router = QuantizedRouter::new(&index).unwrap();
        assert_eq!(
            router.route("translate this haiku into french").unwrap(),
            RouteDecision::EscapeHatch {
                reason: EscapeReason::BelowConfidenceThreshold,
            }
        );
    }

    #[test]
    fn ambiguity_margin_escalates_equal_priority_but_respects_priority_override() {
        let enc = FeatureEncoder::new(128).unwrap();
        let trigger = "deploy production container image";

        // Equal priority with identical vectors -> margin is 0.0 < 0.05 -> AmbiguousMargin.
        let equal_index = VectorIndex::new(
            128,
            vec![
                make_entry(&enc, 100, trigger, 0.5, 5),
                make_entry(&enc, 200, trigger, 0.5, 5),
            ],
        )
        .unwrap();
        let equal_router = QuantizedRouter::new(&equal_index).unwrap();
        assert_eq!(
            equal_router.route(trigger).unwrap(),
            RouteDecision::EscapeHatch {
                reason: EscapeReason::AmbiguousMargin,
            }
        );

        // Higher priority on node 200 breaks the ambiguity deterministically.
        let prioritized_index = VectorIndex::new(
            128,
            vec![
                make_entry(&enc, 100, trigger, 0.5, 5),
                make_entry(&enc, 200, trigger, 0.5, 10),
            ],
        )
        .unwrap();
        let prioritized_router = QuantizedRouter::new(&prioritized_index).unwrap();
        match prioritized_router.route(trigger).unwrap() {
            RouteDecision::Matched { target_node_id, .. } => assert_eq!(target_node_id, 200),
            other => panic!("expected priority override to match node 200, got {other:?}"),
        }
    }

    #[test]
    fn hierarchical_routing_terminates_safely_on_cyclic_scopes() {
        let enc = FeatureEncoder::new(64).unwrap();
        let trigger = "cyclic subrule dispatch";
        let index = VectorIndex::new(
            64,
            vec![
                make_entry(&enc, 1, trigger, 0.4, 1),
                make_scoped_entry(&enc, 1, 2, trigger, 0.4, 1),
                make_scoped_entry(&enc, 2, 1, trigger, 0.4, 1),
            ],
        )
        .unwrap();
        let router = QuantizedRouter::new(&index).unwrap();
        let trace = router.route_hierarchical_with_trace(trigger, 2).unwrap();
        assert_eq!(trace.llm_tokens_used, 0);
        // Root -> 1 -> 2 -> 1 (cycle detected on 1, stops cleanly).
        assert_eq!(trace.hops.len(), 3);
        match trace.final_decision {
            RouteDecision::Matched { target_node_id, .. } => assert_eq!(target_node_id, 1),
            other => panic!("expected cycle-safe match, got {other:?}"),
        }
    }

    #[test]
    fn validates_config_and_query_vector_dimensions() {
        let enc = FeatureEncoder::new(32).unwrap();
        let index = VectorIndex::new(32, vec![make_entry(&enc, 1, "hello world", 0.2, 1)]).unwrap();

        assert_eq!(
            RouterConfig::new(-0.01),
            Err(RouterError::InvalidAmbiguityMargin)
        );
        assert_eq!(
            RouterConfig::new(1.5),
            Err(RouterError::InvalidAmbiguityMargin)
        );
        assert_eq!(
            RouterConfig::new(f32::NAN),
            Err(RouterError::InvalidAmbiguityMargin)
        );

        let router = QuantizedRouter::new(&index).unwrap();
        let wrong_dim_query = FeatureEncoder::new(64).unwrap().encode_quantized("hello");
        assert_eq!(
            router.top_k_root_vector(&wrong_dim_query, 3),
            Err(RouterError::DimensionMismatch {
                expected: 32,
                actual: 64,
            })
        );
    }
}
