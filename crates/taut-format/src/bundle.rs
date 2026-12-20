use crate::{
    encode_container, BundleContainer, BundleMetadata, FormatError, SectionInput, SectionKind,
    ShardTable, StateGraph, ToolRegistry, VectorIndex, IDLE_CONTEXT_TOKENS,
};

/// Inspection summary metrics derived from a validated [`TautBundle`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleSummary {
    pub bundle_name: String,
    pub bundle_version: String,
    pub skill_count: usize,
    pub vector_dim: u16,
    pub entry_node_id: u32,
    pub shard_count: usize,
    pub tool_count: usize,
    pub vector_count: usize,
    pub node_count: usize,
    pub max_shard_tokens: u16,
    pub max_tools_per_node: usize,
    pub idle_context_tokens: usize,
}

/// Unified, fully validated `.taut` v1 single-file skill bundle.
#[derive(Debug, Clone, PartialEq)]
pub struct TautBundle {
    metadata: BundleMetadata,
    entry_node_id: u32,
    shards: ShardTable,
    tools: ToolRegistry,
    vectors: VectorIndex,
    graph: StateGraph,
}

impl TautBundle {
    /// Constructs and cross-validates a complete [`TautBundle`].
    ///
    /// Enforces cross-section referential integrity across all five sections:
    /// - `entry_node_id` exists in `graph`
    /// - every node's `shard_id` exists in `shards`
    /// - every node's `tool_ids` exist in `tools`
    /// - every routing vector's `target_node_id` and optional `scope_node_id` exist in `graph`
    pub fn new(
        metadata: BundleMetadata,
        entry_node_id: u32,
        shards: ShardTable,
        tools: ToolRegistry,
        vectors: VectorIndex,
        graph: StateGraph,
    ) -> Result<Self, FormatError> {
        let bundle = Self {
            metadata,
            entry_node_id,
            shards,
            tools,
            vectors,
            graph,
        };
        bundle.validate()?;
        Ok(bundle)
    }

    /// Validates all cross-section references and section invariants.
    pub fn validate(&self) -> Result<(), FormatError> {
        self.metadata.validate()?;

        if self.graph.get(self.entry_node_id).is_none() {
            return Err(FormatError::MissingEntryNode(self.entry_node_id));
        }

        for node in self.graph.nodes() {
            node.validate()?;
            if self.shards.get(node.shard_id).is_none() {
                return Err(FormatError::UnknownShardReference {
                    node_id: node.node_id,
                    shard_id: node.shard_id,
                });
            }
            for &tool_id in &node.tool_ids {
                if self.tools.get(tool_id).is_none() {
                    return Err(FormatError::UnknownToolReference {
                        node_id: node.node_id,
                        tool_id,
                    });
                }
            }
        }

        for entry in self.vectors.entries() {
            entry.validate(self.vectors.vector_dim())?;
            if self.graph.get(entry.target_node_id).is_none() {
                return Err(FormatError::UnknownVectorTargetNode {
                    target_node_id: entry.target_node_id,
                });
            }
            if let Some(scope_node_id) = entry.scope_node_id {
                if self.graph.get(scope_node_id).is_none() {
                    return Err(FormatError::UnknownVectorScopeNode { scope_node_id });
                }
            }
        }

        Ok(())
    }

    pub fn metadata(&self) -> &BundleMetadata {
        &self.metadata
    }

    pub const fn entry_node_id(&self) -> u32 {
        self.entry_node_id
    }

    pub fn shards(&self) -> &ShardTable {
        &self.shards
    }

    pub fn tools(&self) -> &ToolRegistry {
        &self.tools
    }

    pub fn vectors(&self) -> &VectorIndex {
        &self.vectors
    }

    pub fn graph(&self) -> &StateGraph {
        &self.graph
    }

    /// Computes a concise inspection summary for diagnostics and CLI reporting.
    pub fn summary(&self) -> BundleSummary {
        let max_shard_tokens = self
            .shards
            .shards()
            .iter()
            .map(|r| r.token_count)
            .max()
            .unwrap_or(0);
        let max_tools_per_node = self
            .graph
            .nodes()
            .iter()
            .map(|n| n.tool_ids.len())
            .max()
            .unwrap_or(0);

        BundleSummary {
            bundle_name: self.metadata.bundle_name.clone(),
            bundle_version: self.metadata.bundle_version.clone(),
            skill_count: self.metadata.skill_names.len(),
            vector_dim: self.vectors.vector_dim(),
            entry_node_id: self.entry_node_id,
            shard_count: self.shards.shards().len(),
            tool_count: self.tools.tools().len(),
            vector_count: self.vectors.entries().len(),
            node_count: self.graph.nodes().len(),
            max_shard_tokens,
            max_tools_per_node,
            idle_context_tokens: IDLE_CONTEXT_TOKENS,
        }
    }

    /// Encodes the validated bundle into canonical `.taut` v1 binary bytes with CRC32 checksums.
    pub fn encode(&self) -> Result<Vec<u8>, FormatError> {
        self.validate()?;

        let metadata_bytes = self.metadata.encode()?;
        let shard_bytes = self.shards.encode()?;
        let tool_bytes = self.tools.encode()?;
        let vector_bytes = self.vectors.encode()?;
        let graph_bytes = self.graph.encode()?;

        encode_container(
            self.vectors.vector_dim(),
            self.entry_node_id,
            &[
                SectionInput {
                    kind: SectionKind::Metadata,
                    item_count: self.metadata.item_count()?,
                    payload: &metadata_bytes,
                },
                SectionInput {
                    kind: SectionKind::Shards,
                    item_count: self.shards.item_count()?,
                    payload: &shard_bytes,
                },
                SectionInput {
                    kind: SectionKind::Tools,
                    item_count: self.tools.item_count()?,
                    payload: &tool_bytes,
                },
                SectionInput {
                    kind: SectionKind::Vectors,
                    item_count: self.vectors.item_count()?,
                    payload: &vector_bytes,
                },
                SectionInput {
                    kind: SectionKind::Graph,
                    item_count: self.graph.item_count()?,
                    payload: &graph_bytes,
                },
            ],
        )
    }

    /// Decodes, checksum-verifies, and cross-validates a complete `.taut` v1 binary bundle.
    pub fn decode(bytes: &[u8]) -> Result<Self, FormatError> {
        let container = BundleContainer::parse(bytes)?;
        let header = container.header();

        let (_, metadata_bytes) = container
            .section(SectionKind::Metadata)
            .ok_or(FormatError::MissingSection(SectionKind::Metadata))?;
        let (_, shard_bytes) = container
            .section(SectionKind::Shards)
            .ok_or(FormatError::MissingSection(SectionKind::Shards))?;
        let (_, tool_bytes) = container
            .section(SectionKind::Tools)
            .ok_or(FormatError::MissingSection(SectionKind::Tools))?;
        let (_, vector_bytes) = container
            .section(SectionKind::Vectors)
            .ok_or(FormatError::MissingSection(SectionKind::Vectors))?;
        let (_, graph_bytes) = container
            .section(SectionKind::Graph)
            .ok_or(FormatError::MissingSection(SectionKind::Graph))?;

        let metadata = BundleMetadata::decode(metadata_bytes)?;
        let shards = ShardTable::decode(shard_bytes)?;
        let tools = ToolRegistry::decode(tool_bytes)?;
        let vectors = VectorIndex::decode(vector_bytes)?;
        let graph = StateGraph::decode(graph_bytes)?;

        if header.vector_dim != vectors.vector_dim() {
            return Err(FormatError::HeaderVectorDimMismatch {
                header_dim: header.vector_dim,
                index_dim: vectors.vector_dim(),
            });
        }

        Self::new(
            metadata,
            header.entry_node_id,
            shards,
            tools,
            vectors,
            graph,
        )
    }
}
