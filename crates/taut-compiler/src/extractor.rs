use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;

use taut_format::{
    BundleMetadata, EscapeAction, FormatError, GraphNode, ShardRecord, ShardTable, StateGraph,
    TautBundle, ToolRecord, ToolRegistry, TransitionTarget, VectorEntry, VectorIndex,
};

/// Errors returned while extracting a skill or subgraph from a `.taut` bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtractError {
    /// Neither skill names nor entry node IDs were provided.
    EmptySelection,
    /// A requested skill name does not exist in the bundle metadata.
    UnknownSkill {
        skill: String,
        available: Vec<String>,
    },
    /// A requested entry node ID does not exist in the bundle state graph.
    UnknownEntryNode(u32),
    /// A skill in the bundle metadata could not be resolved to any entry node.
    SkillNotResolvable { skill: String },
    /// Underlying `.taut` format validation or encoding error.
    Format(FormatError),
}

impl fmt::Display for ExtractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptySelection => {
                write!(
                    f,
                    "extraction requires at least one --skill name or --entry-node ID"
                )
            }
            Self::UnknownSkill { skill, available } => {
                write!(
                    f,
                    "skill '{}' not found in bundle (available: {})",
                    skill,
                    available.join(", ")
                )
            }
            Self::UnknownEntryNode(id) => {
                write!(f, "entry node #{id} does not exist in bundle state graph")
            }
            Self::SkillNotResolvable { skill } => {
                write!(
                    f,
                    "could not resolve entry nodes for skill '{skill}' (no tools prefixed '{skill}::' found in reachable subgraphs)"
                )
            }
            Self::Format(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for ExtractError {}

impl From<FormatError> for ExtractError {
    fn from(value: FormatError) -> Self {
        Self::Format(value)
    }
}

/// Specification controlling which skills or entry nodes to extract from a `.taut` bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractSpec {
    pub skill_names: Vec<String>,
    pub entry_node_ids: Vec<u32>,
    pub bundle_name: Option<String>,
    pub bundle_version: Option<String>,
    pub dedup_vectors: bool,
}

impl Default for ExtractSpec {
    fn default() -> Self {
        Self {
            skill_names: Vec::new(),
            entry_node_ids: Vec::new(),
            bundle_name: None,
            bundle_version: None,
            dedup_vectors: true,
        }
    }
}

impl ExtractSpec {
    /// Creates an extraction spec targeting one or more named skills.
    pub fn by_skills<I, S>(skills: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            skill_names: skills.into_iter().map(Into::into).collect(),
            ..Self::default()
        }
    }

    /// Creates an extraction spec targeting one or more explicit entry node IDs.
    pub fn by_entry_nodes<I>(entry_nodes: I) -> Self
    where
        I: IntoIterator<Item = u32>,
    {
        Self {
            entry_node_ids: entry_nodes.into_iter().collect(),
            ..Self::default()
        }
    }

    /// Overrides the extracted bundle's `bundle_name` metadata field.
    pub fn with_bundle_name(mut self, name: impl Into<String>) -> Self {
        self.bundle_name = Some(name.into());
        self
    }

    /// Overrides the extracted bundle's `bundle_version` metadata field.
    pub fn with_bundle_version(mut self, version: impl Into<String>) -> Self {
        self.bundle_version = Some(version.into());
        self
    }
}

/// Before/after size and entity counts produced by [`extract_bundle`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtractStats {
    pub bytes_before: usize,
    pub bytes_after: usize,
    pub nodes_before: usize,
    pub nodes_after: usize,
    pub shards_before: usize,
    pub shards_after: usize,
    pub tools_before: usize,
    pub tools_after: usize,
    pub vectors_before: usize,
    pub vectors_after: usize,
}

impl ExtractStats {
    /// Returns the non-negative number of bytes saved compared to the source bundle.
    pub const fn bytes_saved(&self) -> usize {
        self.bytes_before.saturating_sub(self.bytes_after)
    }
}

/// Result of extracting a standalone `.taut` bundle from a larger bundle.
#[derive(Debug, Clone)]
pub struct ExtractArtifact {
    pub bundle: TautBundle,
    pub bytes: Vec<u8>,
    pub selected_entry_nodes: Vec<u32>,
    pub stats: ExtractStats,
}

/// Extracts a standalone, CRC32-verified `.taut` bundle containing only the requested skills
/// and/or entry nodes along with their transitively reachable state graph, shards, tools, and
/// routing vectors.
pub fn extract_bundle(
    bundle: &TautBundle,
    spec: &ExtractSpec,
) -> Result<ExtractArtifact, ExtractError> {
    if spec.skill_names.is_empty() && spec.entry_node_ids.is_empty() {
        return Err(ExtractError::EmptySelection);
    }

    let bytes_before = bundle.encode()?.len();
    let nodes_before = bundle.graph().nodes().len();
    let shards_before = bundle.shards().shards().len();
    let tools_before = bundle.tools().tools().len();
    let vectors_before = bundle.vectors().entries().len();

    let mut selected_entries: Vec<u32> = Vec::new();
    let mut seen_entries: BTreeSet<u32> = BTreeSet::new();

    // 1. Validate and resolve requested skill names to entry nodes.
    let available_skills = &bundle.metadata().skill_names;
    for skill in &spec.skill_names {
        if !available_skills.iter().any(|s| s == skill) {
            return Err(ExtractError::UnknownSkill {
                skill: skill.clone(),
                available: available_skills.clone(),
            });
        }
        let resolved = resolve_skill_entry_nodes(bundle, skill)?;
        for node_id in resolved {
            if seen_entries.insert(node_id) {
                selected_entries.push(node_id);
            }
        }
    }

    // 2. Validate explicit entry node IDs.
    for &node_id in &spec.entry_node_ids {
        if bundle.graph().get(node_id).is_none() {
            return Err(ExtractError::UnknownEntryNode(node_id));
        }
        if seen_entries.insert(node_id) {
            selected_entries.push(node_id);
        }
    }

    if selected_entries.is_empty() {
        return Err(ExtractError::EmptySelection);
    }

    let new_entry_node_id = selected_entries[0];

    // 3. Compute the exact reachable node closure starting strictly from selected entry nodes.
    let reachable_nodes = collect_reachable_from_seeds(bundle, &selected_entries);

    let mut kept_nodes: Vec<GraphNode> = bundle
        .graph()
        .nodes()
        .iter()
        .filter(|n| reachable_nodes.contains(&n.node_id))
        .cloned()
        .collect();
    kept_nodes.sort_by_key(|n| n.node_id);

    // 4. Filter vectors to kept nodes and optionally deduplicate.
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

    if spec.dedup_vectors {
        kept_vectors = deduplicate_vectors(kept_vectors);
    }

    // 5. Prune unreferenced shards and tools.
    let used_shards: BTreeSet<u32> = kept_nodes.iter().map(|n| n.shard_id).collect();
    let mut kept_shards: Vec<ShardRecord> = bundle
        .shards()
        .shards()
        .iter()
        .filter(|s| used_shards.contains(&s.shard_id))
        .cloned()
        .collect();
    kept_shards.sort_by_key(|s| s.shard_id);

    let used_tools: BTreeSet<u32> = kept_nodes
        .iter()
        .flat_map(|n| n.tool_ids.iter().copied())
        .collect();
    let mut kept_tools: Vec<ToolRecord> = bundle
        .tools()
        .tools()
        .iter()
        .filter(|t| used_tools.contains(&t.tool_id))
        .cloned()
        .collect();
    kept_tools.sort_by_key(|t| t.tool_id);

    // 6. Build clean metadata for the extracted bundle.
    let orig_meta = bundle.metadata();
    let out_bundle_name = if let Some(ref name) = spec.bundle_name {
        name.clone()
    } else if spec.skill_names.len() == 1 && spec.entry_node_ids.is_empty() {
        spec.skill_names[0].clone()
    } else {
        format!("{}-extracted", orig_meta.bundle_name)
    };
    let out_bundle_version = spec
        .bundle_version
        .clone()
        .unwrap_or_else(|| orig_meta.bundle_version.clone());

    let out_skills = infer_retained_skills(orig_meta, &spec.skill_names, &kept_tools);

    let metadata = BundleMetadata::new(
        out_bundle_name,
        out_bundle_version,
        orig_meta.compiler_version.clone(),
        orig_meta.compiled_at_epoch_secs,
        out_skills,
    )?;

    // 7. Reassemble, validate, and encode deterministically with fresh CRC32 checksums.
    let shards_table = ShardTable::new(kept_shards)?;
    let tool_registry = ToolRegistry::new(kept_tools)?;
    let vector_index = VectorIndex::new(bundle.vectors().vector_dim(), kept_vectors)?;
    let state_graph = StateGraph::new(kept_nodes)?;

    let extracted = TautBundle::new(
        metadata,
        new_entry_node_id,
        shards_table,
        tool_registry,
        vector_index,
        state_graph,
    )?;
    let bytes = extracted.encode()?;

    // Round-trip verification guarantees CRC32 and cross-section integrity.
    TautBundle::decode(&bytes)?;

    let stats = ExtractStats {
        bytes_before,
        bytes_after: bytes.len(),
        nodes_before,
        nodes_after: extracted.graph().nodes().len(),
        shards_before,
        shards_after: extracted.shards().shards().len(),
        tools_before,
        tools_after: extracted.tools().tools().len(),
        vectors_before,
        vectors_after: extracted.vectors().entries().len(),
    };

    Ok(ExtractArtifact {
        bundle: extracted,
        bytes,
        selected_entry_nodes: selected_entries,
        stats,
    })
}

/// Splits a multi-skill `.taut` bundle into one standalone `.taut` bundle per skill listed in
/// `bundle.metadata().skill_names`, returned in deterministic sorted order.
pub fn split_bundle_by_skills(
    bundle: &TautBundle,
) -> Result<Vec<(String, ExtractArtifact)>, ExtractError> {
    if bundle.metadata().skill_names.is_empty() {
        return Err(ExtractError::EmptySelection);
    }
    let mut skills = bundle.metadata().skill_names.clone();
    skills.sort();

    let mut outputs = Vec::with_capacity(skills.len());
    for skill in skills {
        let spec = ExtractSpec::by_skills([skill.clone()]).with_bundle_name(skill.clone());
        let artifact = extract_bundle(bundle, &spec)?;
        outputs.push((skill, artifact));
    }
    Ok(outputs)
}

fn resolve_skill_entry_nodes(bundle: &TautBundle, skill: &str) -> Result<Vec<u32>, ExtractError> {
    // Single-skill bundles own all root routing targets plus the bundle entry node.
    if bundle.metadata().skill_names.len() == 1 && bundle.metadata().skill_names[0] == skill {
        let mut seeds = BTreeSet::new();
        seeds.insert(bundle.entry_node_id());
        for entry in bundle.vectors().entries() {
            if entry.scope_node_id.is_none() {
                seeds.insert(entry.target_node_id);
            }
        }
        return Ok(seeds.into_iter().collect());
    }

    let prefix = format!("{skill}::");
    let skill_tool_ids: BTreeSet<u32> = bundle
        .tools()
        .tools()
        .iter()
        .filter(|t| t.name.starts_with(&prefix))
        .map(|t| t.tool_id)
        .collect();

    if skill_tool_ids.is_empty() {
        return Err(ExtractError::SkillNotResolvable {
            skill: skill.to_string(),
        });
    }

    // Collect candidate root entry nodes from root-level routing vectors.
    let mut root_candidates: BTreeSet<u32> = bundle
        .vectors()
        .entries()
        .iter()
        .filter(|v| v.scope_node_id.is_none())
        .map(|v| v.target_node_id)
        .collect();
    root_candidates.insert(bundle.entry_node_id());

    let mut matched_roots = BTreeSet::new();
    for root_id in root_candidates {
        let closure = collect_reachable_from_seeds(bundle, &[root_id]);
        let touches_skill_tool = closure.iter().any(|nid| {
            bundle
                .graph()
                .get(*nid)
                .map(|n| n.tool_ids.iter().any(|tid| skill_tool_ids.contains(tid)))
                .unwrap_or(false)
        });
        if touches_skill_tool {
            matched_roots.insert(root_id);
        }
    }

    if !matched_roots.is_empty() {
        return Ok(matched_roots.into_iter().collect());
    }

    // Fallback: include nodes directly referencing the skill's tools even if unrouted.
    let direct_nodes: Vec<u32> = bundle
        .graph()
        .nodes()
        .iter()
        .filter(|n| n.tool_ids.iter().any(|tid| skill_tool_ids.contains(tid)))
        .map(|n| n.node_id)
        .collect();

    if direct_nodes.is_empty() {
        Err(ExtractError::SkillNotResolvable {
            skill: skill.to_string(),
        })
    } else {
        Ok(direct_nodes)
    }
}

fn collect_reachable_from_seeds(bundle: &TautBundle, seeds: &[u32]) -> BTreeSet<u32> {
    let mut reachable = BTreeSet::new();
    let mut queue = VecDeque::new();

    for &seed in seeds {
        if bundle.graph().get(seed).is_some() && reachable.insert(seed) {
            queue.push_back(seed);
        }
    }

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

fn infer_retained_skills(
    orig_meta: &BundleMetadata,
    explicit_skills: &[String],
    kept_tools: &[ToolRecord],
) -> Vec<String> {
    let mut skills: BTreeSet<String> = explicit_skills.iter().cloned().collect();
    for tool in kept_tools {
        if let Some((prefix, _)) = tool.name.split_once("::") {
            if orig_meta.skill_names.iter().any(|s| s == prefix) {
                skills.insert(prefix.to_string());
            }
        }
    }
    if skills.is_empty() {
        orig_meta.skill_names.clone()
    } else {
        skills.into_iter().collect()
    }
}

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
            Some(existing) => {
                let better = entry.priority > existing.priority
                    || (entry.priority == existing.priority
                        && entry.min_confidence < existing.min_confidence)
                    || (entry.priority == existing.priority
                        && (entry.min_confidence - existing.min_confidence).abs() < f32::EPSILON
                        && entry.scale > existing.scale);
                if better {
                    best.insert(key, entry);
                }
            }
            None => {
                best.insert(key, entry);
            }
        }
    }

    let mut deduped: Vec<VectorEntry> = best.into_values().collect();
    deduped.sort_by(|a, b| {
        a.scope_node_id
            .cmp(&b.scope_node_id)
            .then_with(|| a.target_node_id.cmp(&b.target_node_id))
            .then_with(|| b.priority.cmp(&a.priority))
            .then_with(|| a.values.cmp(&b.values))
    });
    deduped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{compile_sources, CompileOptions};

    fn multi_skill_bundle() -> TautBundle {
        let billing = include_str!("../../../examples/multi-skill/billing_refund.taut.toml");
        let git = include_str!("../../../examples/multi-skill/git_release.taut.toml");
        let incident = include_str!("../../../examples/multi-skill/incident_triage.taut.toml");
        let artifact = compile_sources(
            &[billing, git, incident],
            &CompileOptions::new("ops-suite", "0.6.0"),
        )
        .expect("compile multi-skill bundle");
        artifact.bundle
    }

    #[test]
    fn extract_single_skill_prunes_other_skills_and_preserves_integrity() {
        let bundle = multi_skill_bundle();
        let spec = ExtractSpec::by_skills(["billing_refund"]);
        let extracted = extract_bundle(&bundle, &spec).expect("extract billing_refund");

        assert_eq!(extracted.bundle.metadata().bundle_name, "billing_refund");
        assert_eq!(
            extracted.bundle.metadata().skill_names,
            vec!["billing_refund".to_string()]
        );
        assert_eq!(extracted.stats.nodes_before, 6);
        assert_eq!(extracted.stats.nodes_after, 2);
        assert_eq!(extracted.stats.shards_after, 2);
        assert_eq!(extracted.stats.tools_after, 2);
        assert_eq!(extracted.stats.vectors_after, 1);
        assert!(extracted.stats.bytes_saved() > 0);
        assert!(extracted
            .bundle
            .tools()
            .tools()
            .iter()
            .all(|t| t.name.starts_with("billing_refund::")));
    }

    #[test]
    fn extract_by_explicit_entry_node_and_split_by_skills_are_deterministic() {
        let bundle = multi_skill_bundle();
        let split_a = split_bundle_by_skills(&bundle).expect("split a");
        let split_b = split_bundle_by_skills(&bundle).expect("split b");
        assert_eq!(split_a.len(), 3);
        for ((name_a, art_a), (name_b, art_b)) in split_a.iter().zip(split_b.iter()) {
            assert_eq!(name_a, name_b);
            assert_eq!(art_a.bytes, art_b.bytes);
            assert_eq!(art_a.bundle.graph().nodes().len(), 2);
        }

        // Extract incident_triage via its explicit entry node ID.
        let incident_entry = split_a
            .iter()
            .find(|(name, _)| name == "incident_triage")
            .expect("incident_triage")
            .1
            .selected_entry_nodes[0];
        let by_node = extract_bundle(
            &bundle,
            &ExtractSpec::by_entry_nodes([incident_entry]).with_bundle_name("incident-only"),
        )
        .expect("extract by node");
        assert_eq!(by_node.bundle.metadata().bundle_name, "incident-only");
        assert_eq!(
            by_node.bundle.metadata().skill_names,
            vec!["incident_triage".to_string()]
        );
        assert_eq!(by_node.bundle.graph().nodes().len(), 2);
        assert_eq!(by_node.bundle.tools().tools().len(), 1);
    }

    #[test]
    fn extract_rejects_empty_unknown_skill_and_unknown_node() {
        let bundle = multi_skill_bundle();
        assert_eq!(
            extract_bundle(&bundle, &ExtractSpec::default()).unwrap_err(),
            ExtractError::EmptySelection
        );
        assert!(matches!(
            extract_bundle(&bundle, &ExtractSpec::by_skills(["nonexistent"])),
            Err(ExtractError::UnknownSkill { .. })
        ));
        assert_eq!(
            extract_bundle(&bundle, &ExtractSpec::by_entry_nodes([999_999])).unwrap_err(),
            ExtractError::UnknownEntryNode(999_999)
        );
    }
}
