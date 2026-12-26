use std::collections::BTreeMap;
use std::fmt;

use taut_format::{
    BundleMetadata, EscapeAction, EscapePolicy, FormatError, GraphNode, ShardRecord, ShardTable,
    StateGraph, TautBundle, ToolRecord, ToolRegistry, Transition, TransitionCondition,
    TransitionTarget, VectorEntry, VectorIndex,
};

use crate::manifest::{
    parse_manifest, ConditionSpec, EscapeActionSpec, ParseError, SkillManifest, TargetSpec,
};
use crate::merger::{merge_manifests, MergeError, MergedGraph};
use crate::CompileConfig;

/// Options controlling `.taut` bundle metadata and compilation guardrails.
#[derive(Debug, Clone, PartialEq)]
pub struct CompileOptions {
    pub bundle_name: String,
    pub bundle_version: String,
    pub compiler_version: String,
    pub compiled_at_epoch_secs: u64,
    pub config: CompileConfig,
}

impl CompileOptions {
    /// Creates deterministic compile options with `compiled_at_epoch_secs = 0` and
    /// default `SPEC.md` guardrails.
    pub fn new(bundle_name: impl Into<String>, bundle_version: impl Into<String>) -> Self {
        Self {
            bundle_name: bundle_name.into(),
            bundle_version: bundle_version.into(),
            compiler_version: env!("CARGO_PKG_VERSION").to_owned(),
            compiled_at_epoch_secs: 0,
            config: CompileConfig::default(),
        }
    }
}

/// Deterministic mapping between canonical `<skill>::<id>` names and numeric `.taut` IDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolTable {
    pub shard_ids: BTreeMap<String, u32>,
    pub tool_ids: BTreeMap<String, u32>,
    pub node_ids: BTreeMap<String, u32>,
}

impl SymbolTable {
    /// Resolves a numeric `node_id` back to its canonical `<skill>::<node>` name.
    pub fn node_name(&self, node_id: u32) -> Option<&str> {
        self.node_ids
            .iter()
            .find_map(|(name, &id)| (id == node_id).then_some(name.as_str()))
    }

    /// Resolves a numeric `shard_id` back to its canonical `<skill>::<shard>` name.
    pub fn shard_name(&self, shard_id: u32) -> Option<&str> {
        self.shard_ids
            .iter()
            .find_map(|(name, &id)| (id == shard_id).then_some(name.as_str()))
    }

    /// Resolves a numeric `tool_id` back to its canonical `<skill>::<tool>` name.
    pub fn tool_name(&self, tool_id: u32) -> Option<&str> {
        self.tool_ids
            .iter()
            .find_map(|(name, &id)| (id == tool_id).then_some(name.as_str()))
    }
}

/// Complete output of the `parse -> validate -> merge -> quantize -> emit` compiler pipeline.
#[derive(Debug, Clone, PartialEq)]
pub struct CompileArtifact {
    pub bundle: TautBundle,
    pub bytes: Vec<u8>,
    pub merged: MergedGraph,
    pub symbols: SymbolTable,
}

/// Errors produced by the end-to-end compiler pipeline.
#[derive(Debug, Clone, PartialEq)]
pub enum CompileError {
    Parse {
        source_index: usize,
        error: ParseError,
    },
    Merge(MergeError),
    Format(FormatError),
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse {
                source_index,
                error,
            } => write!(f, "source #{source_index} parse error: {error}"),
            Self::Merge(err) => write!(f, "merge error: {err}"),
            Self::Format(err) => write!(f, "bundle format error: {err}"),
        }
    }
}

impl std::error::Error for CompileError {}

impl From<MergeError> for CompileError {
    fn from(value: MergeError) -> Self {
        Self::Merge(value)
    }
}

impl From<FormatError> for CompileError {
    fn from(value: FormatError) -> Self {
        Self::Format(value)
    }
}

/// Executes the full compiler pipeline from raw `.taut.toml` source strings to a
/// canonical, CRC32-verified `.taut` binary bundle.
pub fn compile_sources(
    sources: &[&str],
    options: &CompileOptions,
) -> Result<CompileArtifact, CompileError> {
    let mut manifests = Vec::with_capacity(sources.len());
    for (source_index, source) in sources.iter().enumerate() {
        let manifest = parse_manifest(source).map_err(|error| CompileError::Parse {
            source_index,
            error,
        })?;
        manifests.push(manifest);
    }
    compile_manifests(&manifests, options)
}

/// Validates, merges, quantizes, and emits a `.taut` bundle from parsed [`SkillManifest`]s.
pub fn compile_manifests(
    manifests: &[SkillManifest],
    options: &CompileOptions,
) -> Result<CompileArtifact, CompileError> {
    let merged = merge_manifests(manifests, &options.config)?;
    emit_bundle(merged, options)
}

/// Lowers a validated [`MergedGraph`] into numeric `.taut` v1 tables and encodes the
/// final canonical binary artifact.
pub fn emit_bundle(
    merged: MergedGraph,
    options: &CompileOptions,
) -> Result<CompileArtifact, CompileError> {
    let mut shard_ids = BTreeMap::new();
    let mut sorted_shards: Vec<_> = merged.shards.iter().collect();
    sorted_shards.sort_by(|a, b| a.id.cmp(&b.id));
    for (idx, shard) in sorted_shards.iter().enumerate() {
        let id = u32::try_from(idx + 1).map_err(|_| FormatError::LengthOverflow)?;
        shard_ids.insert(shard.id.clone(), id);
    }

    let mut tool_ids = BTreeMap::new();
    let mut sorted_tools: Vec<_> = merged.tools.iter().collect();
    sorted_tools.sort_by(|a, b| a.name.cmp(&b.name));
    for (idx, tool) in sorted_tools.iter().enumerate() {
        let id = u32::try_from(idx + 1).map_err(|_| FormatError::LengthOverflow)?;
        tool_ids.insert(tool.name.clone(), id);
    }

    let mut node_ids = BTreeMap::new();
    let mut sorted_nodes: Vec<_> = merged.nodes.iter().collect();
    sorted_nodes.sort_by(|a, b| a.id.cmp(&b.id));
    for (idx, node) in sorted_nodes.iter().enumerate() {
        let id = u32::try_from(idx + 1).map_err(|_| FormatError::LengthOverflow)?;
        node_ids.insert(node.id.clone(), id);
    }

    let mut shard_records = Vec::with_capacity(sorted_shards.len());
    for shard in sorted_shards {
        let shard_id = shard_ids[&shard.id];
        let record = if shard.minimal_guard {
            ShardRecord::minimal_guard(shard_id, shard.token_count, shard.prompt.clone())?
        } else {
            ShardRecord::standard(shard_id, shard.token_count, shard.prompt.clone())?
        };
        shard_records.push(record);
    }
    let shard_table = ShardTable::new(shard_records)?;

    let mut tool_records = Vec::with_capacity(sorted_tools.len());
    for tool in sorted_tools {
        let tool_id = tool_ids[&tool.name];
        let record = ToolRecord::new(
            tool_id,
            tool.name.clone(),
            tool.schema.as_bytes().to_vec(),
            tool.side_effect,
        )?;
        tool_records.push(record);
    }
    let tool_registry = ToolRegistry::new(tool_records)?;

    let mut vector_entries = Vec::with_capacity(merged.triggers.len());
    for trigger in &merged.triggers {
        let target_node_id = node_ids[&trigger.target_node];
        let entry = match &trigger.scope_node {
            Some(scope_name) => VectorEntry::scoped(
                node_ids[scope_name],
                target_node_id,
                trigger.vector.scale,
                trigger.min_confidence,
                trigger.priority,
                trigger.vector.values.clone(),
            )?,
            None => VectorEntry::new(
                target_node_id,
                trigger.vector.scale,
                trigger.min_confidence,
                trigger.priority,
                trigger.vector.values.clone(),
            )?,
        };
        vector_entries.push(entry);
    }
    let vector_index = VectorIndex::new(merged.vector_dim, vector_entries)?;

    let mut graph_nodes = Vec::with_capacity(sorted_nodes.len());
    for node in sorted_nodes {
        let node_id = node_ids[&node.id];
        let shard_id = shard_ids[&node.shard_id];
        let mapped_tools: Vec<u32> = node.tools.iter().map(|t| tool_ids[t]).collect();
        let escape_action = match &node.escape_policy.action {
            EscapeActionSpec::EscalateToLlm => EscapeAction::EscalateToLlm,
            EscapeActionSpec::ReturnError => EscapeAction::Abort,
            EscapeActionSpec::FallbackNode(target) => EscapeAction::FallbackNode(node_ids[target]),
        };
        let escape_policy = EscapePolicy::new(
            node.escape_policy.max_retries,
            node.escape_policy.min_confidence,
            escape_action,
        )?;

        let transitions = node
            .transitions
            .iter()
            .map(|tr| Transition {
                priority: tr.priority,
                condition: match &tr.condition {
                    ConditionSpec::ToolSuccess => TransitionCondition::ToolSuccess,
                    ConditionSpec::ToolFailure => TransitionCondition::ToolFailure,
                    ConditionSpec::Always => TransitionCondition::Always,
                    ConditionSpec::MatchOutput(p) => TransitionCondition::MatchOutput(p.clone()),
                    ConditionSpec::ConfidenceBelow(t) => TransitionCondition::ConfidenceBelow(*t),
                },
                target: match &tr.target {
                    TargetSpec::Node(target_name) => TransitionTarget::Node(node_ids[target_name]),
                    TargetSpec::Terminal => TransitionTarget::Terminal,
                    TargetSpec::EscapeHatch => TransitionTarget::EscapeHatch,
                },
            })
            .collect();

        graph_nodes.push(GraphNode {
            node_id,
            shard_id,
            tool_ids: mapped_tools,
            register_reads: node.register_reads.clone(),
            register_writes: node.register_writes.clone(),
            transitions,
            escape_policy,
        });
    }
    let state_graph = StateGraph::new(graph_nodes)?;

    let entry_node_id = node_ids[&merged.entry_node];
    let metadata = BundleMetadata::new(
        options.bundle_name.clone(),
        options.bundle_version.clone(),
        options.compiler_version.clone(),
        options.compiled_at_epoch_secs,
        merged.skill_names.clone(),
    )?;

    let bundle = TautBundle::new(
        metadata,
        entry_node_id,
        shard_table,
        tool_registry,
        vector_index,
        state_graph,
    )?;
    let bytes = bundle.encode()?;

    Ok(CompileArtifact {
        bundle,
        bytes,
        merged,
        symbols: SymbolTable {
            shard_ids,
            tool_ids,
            node_ids,
        },
    })
}
