use std::collections::{BTreeMap, BTreeSet, VecDeque};

use taut_format::{
    EscapeAction, FormatError, GraphNode, ShardRecord, ShardTable, StateGraph, TautBundle,
    ToolRecord, ToolRegistry, TransitionTarget, VectorEntry, VectorIndex,
};

/// Configuration flags controlling which dead-code elimination passes run in [`optimize_bundle`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OptimizeConfig {
    pub prune_unreachable_nodes: bool,
    pub prune_unused_shards: bool,
    pub prune_unused_tools: bool,
    pub dedup_vectors: bool,
}

impl Default for OptimizeConfig {
    fn default() -> Self {
        Self {
            prune_unreachable_nodes: true,
            prune_unused_shards: true,
            prune_unused_tools: true,
            dedup_vectors: true,
        }
    }
}

/// Before/after size and entity counts produced by [`optimize_bundle`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OptimizeStats {
    pub bytes_before: usize,
    pub bytes_after: usize,
    pub nodes_before: usize,
    pub nodes_after: usize,
    pub nodes_removed: usize,
    pub shards_before: usize,
    pub shards_after: usize,
    pub shards_removed: usize,
    pub tools_before: usize,
    pub tools_after: usize,
    pub tools_removed: usize,
    pub vectors_before: usize,
    pub vectors_after: usize,
    pub vectors_removed: usize,
}

impl OptimizeStats {
    /// Returns the non-negative number of bytes saved by optimization.
    pub const fn bytes_saved(&self) -> usize {
        self.bytes_before.saturating_sub(self.bytes_after)
    }
}

/// Result of optimizing a `.taut` bundle, including deterministic encoded bytes and stats.
#[derive(Debug, Clone)]
pub struct OptimizeArtifact {
    pub bundle: TautBundle,
    pub bytes: Vec<u8>,
    pub stats: OptimizeStats,
}

/// Prunes unreachable nodes, unused shards/tools, and redundant lower-priority duplicate vectors
/// from a `.taut` bundle while preserving deterministic routing and CRC32 integrity.
pub fn optimize_bundle(
    bundle: &TautBundle,
    config: &OptimizeConfig,
) -> Result<OptimizeArtifact, FormatError> {
    let bytes_before = bundle.encode()?.len();
    let nodes_before = bundle.graph().nodes().len();
    let shards_before = bundle.shards().shards().len();
    let tools_before = bundle.tools().tools().len();
    let vectors_before = bundle.vectors().entries().len();

    // 1. Reachable node discovery starting from root-level routing vectors.
    let reachable_nodes: BTreeSet<u32> = if config.prune_unreachable_nodes {
        collect_reachable_nodes(bundle)
    } else {
        bundle.graph().nodes().iter().map(|n| n.node_id).collect()
    };

    let mut kept_nodes: Vec<GraphNode> = bundle
        .graph()
        .nodes()
        .iter()
        .filter(|n| reachable_nodes.contains(&n.node_id))
        .cloned()
        .collect();
    kept_nodes.sort_by_key(|n| n.node_id);

    // 2. Filter vectors targeting or scoped to pruned nodes, then deduplicate identical vectors.
    let mut kept_vectors: Vec<VectorEntry> = bundle
        .vectors()
        .entries()
        .iter()
        .filter(|v| {
            let target_ok = reachable_nodes.contains(&v.target_node_id);
            let scope_ok = v
                .scope_node_id
                .map(|s| reachable_nodes.contains(&s))
                .unwrap_or(true);
            target_ok && scope_ok
        })
        .cloned()
        .collect();

    if config.dedup_vectors {
        kept_vectors = deduplicate_vectors(kept_vectors);
    }

    // 3. Prune unreferenced shards.
    let mut kept_shards: Vec<ShardRecord> = if config.prune_unused_shards {
        let used_shards: BTreeSet<u32> = kept_nodes.iter().map(|n| n.shard_id).collect();
        bundle
            .shards()
            .shards()
            .iter()
            .filter(|s| used_shards.contains(&s.shard_id))
            .cloned()
            .collect()
    } else {
        bundle.shards().shards().to_vec()
    };
    kept_shards.sort_by_key(|s| s.shard_id);

    // 4. Prune unreferenced tools.
    let mut kept_tools: Vec<ToolRecord> = if config.prune_unused_tools {
        let used_tools: BTreeSet<u32> = kept_nodes
            .iter()
            .flat_map(|n| n.tool_ids.iter().copied())
            .collect();
        bundle
            .tools()
            .tools()
            .iter()
            .filter(|t| used_tools.contains(&t.tool_id))
            .cloned()
            .collect()
    } else {
        bundle.tools().tools().to_vec()
    };
    kept_tools.sort_by_key(|t| t.tool_id);

    // 5. Reassemble, validate, and encode with fresh CRC32 checksums.
    let shards_table = ShardTable::new(kept_shards)?;
    let tool_registry = ToolRegistry::new(kept_tools)?;
    let vector_index = VectorIndex::new(bundle.vectors().vector_dim(), kept_vectors)?;
    let state_graph = StateGraph::new(kept_nodes)?;

    let optimized = TautBundle::new(
        bundle.metadata().clone(),
        bundle.entry_node_id(),
        shards_table,
        tool_registry,
        vector_index,
        state_graph,
    )?;
    let bytes = optimized.encode()?;

    let nodes_after = optimized.graph().nodes().len();
    let shards_after = optimized.shards().shards().len();
    let tools_after = optimized.tools().tools().len();
    let vectors_after = optimized.vectors().entries().len();

    let stats = OptimizeStats {
        bytes_before,
        bytes_after: bytes.len(),
        nodes_before,
        nodes_after,
        nodes_removed: nodes_before.saturating_sub(nodes_after),
        shards_before,
        shards_after,
        shards_removed: shards_before.saturating_sub(shards_after),
        tools_before,
        tools_after,
        tools_removed: tools_before.saturating_sub(tools_after),
        vectors_before,
        vectors_after,
        vectors_removed: vectors_before.saturating_sub(vectors_after),
    };

    Ok(OptimizeArtifact {
        bundle: optimized,
        bytes,
        stats,
    })
}

fn collect_reachable_nodes(bundle: &TautBundle) -> BTreeSet<u32> {
    let mut reachable = BTreeSet::new();
    let mut queue = VecDeque::new();

    if reachable.insert(bundle.entry_node_id()) {
        queue.push_back(bundle.entry_node_id());
    }
    for entry in bundle.vectors().entries() {
        if entry.scope_node_id.is_none() && reachable.insert(entry.target_node_id) {
            queue.push_back(entry.target_node_id);
        }
    }

    // Index scoped vectors by parent scope node ID so hierarchical sub-rule targets are preserved.
    let mut scoped_targets: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for entry in bundle.vectors().entries() {
        if let Some(scope_id) = entry.scope_node_id {
            scoped_targets
                .entry(scope_id)
                .or_default()
                .push(entry.target_node_id);
        }
    }

    while let Some(node_id) = queue.pop_front() {
        if let Some(node) = bundle.graph().get(node_id) {
            for tr in &node.transitions {
                if let TransitionTarget::Node(next_id) = tr.target {
                    if reachable.insert(next_id) {
                        queue.push_back(next_id);
                    }
                }
            }
            if let EscapeAction::FallbackNode(fb_id) = node.escape_policy.action {
                if reachable.insert(fb_id) {
                    queue.push_back(fb_id);
                }
            }
        }
        if let Some(sub_targets) = scoped_targets.get(&node_id) {
            for &sub_id in sub_targets {
                if reachable.insert(sub_id) {
                    queue.push_back(sub_id);
                }
            }
        }
    }

    reachable
}

/// Deduplicates vectors sharing identical `(scope_node_id, target_node_id, values)`,
/// retaining the highest-priority entry (tie-breaking by lower `min_confidence`, then higher `scale`).
fn deduplicate_vectors(entries: Vec<VectorEntry>) -> Vec<VectorEntry> {
    type Key = (Option<u32>, u32, Vec<i8>);
    let mut best: BTreeMap<Key, VectorEntry> = BTreeMap::new();

    for entry in entries {
        let key: Key = (
            entry.scope_node_id,
            entry.target_node_id,
            entry.values.clone(),
        );
        match best.get(&key) {
            Some(existing) if !is_strictly_better(&entry, existing) => {}
            _ => {
                best.insert(key, entry);
            }
        }
    }

    let mut result: Vec<VectorEntry> = best.into_values().collect();
    result.sort_by(|a, b| {
        a.scope_node_id
            .cmp(&b.scope_node_id)
            .then_with(|| a.target_node_id.cmp(&b.target_node_id))
            .then_with(|| b.priority.cmp(&a.priority))
            .then_with(|| a.values.cmp(&b.values))
    });
    result
}

fn is_strictly_better(candidate: &VectorEntry, current: &VectorEntry) -> bool {
    if candidate.priority != current.priority {
        return candidate.priority > current.priority;
    }
    if candidate.min_confidence.to_bits() != current.min_confidence.to_bits() {
        return candidate.min_confidence < current.min_confidence;
    }
    candidate.scale > current.scale
}

#[cfg(test)]
mod tests {
    use super::*;
    use taut_format::{
        BundleMetadata, EscapePolicy, SideEffectClass, Transition, TransitionCondition,
    };

    fn sample_bundle_with_dead_code() -> TautBundle {
        let meta = BundleMetadata {
            bundle_name: "opt-test".to_string(),
            bundle_version: "0.5.0".to_string(),
            compiled_at_epoch_secs: 0,
            compiler_version: "0.1.0".to_string(),
            skill_names: vec!["ops".to_string()],
        };

        let shards = ShardTable::new(vec![
            ShardRecord::minimal_guard(1, 10, "Route active incident.").expect("s1"),
            ShardRecord::minimal_guard(2, 10, "Fallback escalation.").expect("s2"),
            ShardRecord::minimal_guard(3, 10, "Dead unreachable shard.").expect("s3"),
            ShardRecord::minimal_guard(4, 10, "Completely unreferenced shard.").expect("s4"),
        ])
        .expect("shards");

        let tools = ToolRegistry::new(vec![
            ToolRecord::new(
                1,
                "fetch_logs",
                "{\"type\":\"object\"}",
                SideEffectClass::ReadOnly,
            )
            .expect("t1"),
            ToolRecord::new(
                2,
                "unused_tool",
                "{\"type\":\"object\"}",
                SideEffectClass::ReadOnly,
            )
            .expect("t2"),
        ])
        .expect("tools");

        let vec_a = vec![100i8, 0, 0, 0];
        let vectors = VectorIndex::new(
            4,
            vec![
                // Duplicate lower-priority vector (should be stripped)
                VectorEntry::new(1, 0.01, 0.60, 5, vec_a.clone()).expect("v_dup_low"),
                // Higher-priority vector (should be retained)
                VectorEntry::new(1, 0.01, 0.50, 20, vec_a).expect("v_high"),
                // Scoped vector attached to unreachable node 99 (should be stripped)
                VectorEntry::scoped(99, 99, 0.01, 0.50, 10, vec![0, 100, 0, 0]).expect("v_dead"),
            ],
        )
        .expect("vectors");

        let graph = StateGraph::new(vec![
            GraphNode {
                node_id: 1,
                shard_id: 1,
                tool_ids: vec![1],
                register_reads: vec![],
                register_writes: vec!["status".to_string()],
                transitions: vec![Transition {
                    priority: 10,
                    condition: TransitionCondition::ToolSuccess,
                    target: TransitionTarget::Terminal,
                }],
                escape_policy: EscapePolicy::new(1, 0.5, EscapeAction::FallbackNode(2))
                    .expect("ep1"),
            },
            // Reachable via node 1's FallbackNode(2)
            GraphNode {
                node_id: 2,
                shard_id: 2,
                tool_ids: vec![],
                register_reads: vec![],
                register_writes: vec![],
                transitions: vec![Transition {
                    priority: 1,
                    condition: TransitionCondition::Always,
                    target: TransitionTarget::Terminal,
                }],
                escape_policy: EscapePolicy::new(0, 0.5, EscapeAction::EscalateToLlm).expect("ep2"),
            },
            // Unreachable node 99 referencing dead shard 3 and dead tool 2
            GraphNode {
                node_id: 99,
                shard_id: 3,
                tool_ids: vec![2],
                register_reads: vec![],
                register_writes: vec![],
                transitions: vec![Transition {
                    priority: 1,
                    condition: TransitionCondition::Always,
                    target: TransitionTarget::Terminal,
                }],
                escape_policy: EscapePolicy::new(0, 0.5, EscapeAction::Abort).expect("ep99"),
            },
        ])
        .expect("graph");

        TautBundle::new(meta, 1, shards, tools, vectors, graph).expect("bundle")
    }

    #[test]
    fn optimizer_strips_dead_nodes_shards_tools_and_duplicate_vectors() {
        let bundle = sample_bundle_with_dead_code();
        let artifact = optimize_bundle(&bundle, &OptimizeConfig::default()).expect("optimize");

        assert_eq!(artifact.stats.nodes_before, 3);
        assert_eq!(artifact.stats.nodes_after, 2);
        assert_eq!(artifact.stats.nodes_removed, 1);

        assert_eq!(artifact.stats.shards_before, 4);
        assert_eq!(artifact.stats.shards_after, 2);
        assert_eq!(artifact.stats.shards_removed, 2);

        assert_eq!(artifact.stats.tools_before, 2);
        assert_eq!(artifact.stats.tools_after, 1);
        assert_eq!(artifact.stats.tools_removed, 1);

        assert_eq!(artifact.stats.vectors_before, 3);
        assert_eq!(artifact.stats.vectors_after, 1);
        assert_eq!(artifact.stats.vectors_removed, 2);
        assert_eq!(artifact.bundle.vectors().entries()[0].priority, 20);
        assert!(artifact.stats.bytes_saved() > 0);

        // Decoded bundle passes full CRC32 + cross-section validation
        let decoded = TautBundle::decode(&artifact.bytes).expect("decode optimized");
        assert_eq!(decoded, artifact.bundle);

        // Second pass is idempotent and byte-identical
        let second = optimize_bundle(&decoded, &OptimizeConfig::default()).expect("second pass");
        assert_eq!(second.stats.nodes_removed, 0);
        assert_eq!(second.stats.shards_removed, 0);
        assert_eq!(second.stats.tools_removed, 0);
        assert_eq!(second.stats.vectors_removed, 0);
        assert_eq!(second.bytes, artifact.bytes);
    }
}
