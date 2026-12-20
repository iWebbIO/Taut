#![forbid(unsafe_code)]
#![deny(warnings)]

//! Binary `.taut` single-file skill bundle format definitions, codecs, and core invariants.

pub mod container;
pub mod crc32;
pub mod error;
pub mod graph;
pub mod shards;
pub mod tools;
pub mod vectors;

pub use container::{encode_container, BundleContainer, Header, SectionEntry, SectionInput};
pub use crc32::crc32;
pub use error::FormatError;
pub use graph::{
    EscapeAction, EscapePolicy, GraphNode, StateGraph, Transition, TransitionCondition,
    TransitionTarget,
};
pub use shards::{ShardRecord, ShardTable, SHARD_FLAG_MINIMAL_GUARD};
pub use tools::{SideEffectClass, ToolRecord, ToolRegistry};
pub use vectors::{VectorEntry, VectorIndex, ROOT_SCOPE_NODE_ID};

/// Four-byte ASCII magic header (`TAUT`) for `.taut` v1 bundles.
pub const MAGIC: [u8; 4] = *b"TAUT";

/// Current major format version for `.taut` bundles.
pub const FORMAT_VERSION_MAJOR: u16 = 1;

/// Current minor format version for `.taut` bundles.
pub const FORMAT_VERSION_MINOR: u16 = 0;

/// Fixed byte length of the `.taut` file header.
pub const HEADER_SIZE: usize = 32;

/// Fixed byte length of each section directory entry.
pub const SECTION_ENTRY_SIZE: usize = 24;

/// Fixed byte length of the trailing whole-file CRC32 footer.
pub const FOOTER_SIZE: usize = 4;

/// Minimum recommended token budget for a standard JIT micro-prompt shard.
pub const MIN_SHARD_TOKENS: u16 = 30;

/// Maximum token budget for a JIT micro-prompt shard.
pub const MAX_SHARD_TOKENS: u16 = 80;

/// Minimum scoped tools bound to an active tool-using node.
pub const MIN_TOOLS_PER_NODE: usize = 1;

/// Maximum scoped tools allowed on any single state-machine node.
pub const MAX_TOOLS_PER_NODE: usize = 3;

/// Default cosine-similarity threshold above which two triggers collide at compile time.
pub const DEFAULT_COLLISION_THRESHOLD: f32 = 0.92;

/// Idle LLM context token budget for installed `.taut` bundles.
pub const IDLE_CONTEXT_TOKENS: usize = 0;

/// Section kinds defined in the `.taut` v1 binary specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum SectionKind {
    Metadata = 1,
    Shards = 2,
    Tools = 3,
    Vectors = 4,
    Graph = 5,
}

impl SectionKind {
    /// Converts a raw `u16` section kind identifier into a typed [`SectionKind`].
    pub const fn from_u16(raw: u16) -> Option<Self> {
        match raw {
            1 => Some(Self::Metadata),
            2 => Some(Self::Shards),
            3 => Some(Self::Tools),
            4 => Some(Self::Vectors),
            5 => Some(Self::Graph),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_invariants_match_documented_limits() {
        assert_eq!(&MAGIC, b"TAUT");
        assert_eq!(FORMAT_VERSION_MAJOR, 1);
        assert_eq!(FORMAT_VERSION_MINOR, 0);
        assert_eq!(HEADER_SIZE, 32);
        assert_eq!(SECTION_ENTRY_SIZE, 24);
        assert_eq!(FOOTER_SIZE, 4);
        assert_eq!(MIN_SHARD_TOKENS, 30);
        assert_eq!(MAX_SHARD_TOKENS, 80);
        assert_eq!(MIN_TOOLS_PER_NODE, 1);
        assert_eq!(MAX_TOOLS_PER_NODE, 3);
        assert_eq!(IDLE_CONTEXT_TOKENS, 0);
        assert!((DEFAULT_COLLISION_THRESHOLD - 0.92).abs() < f32::EPSILON);
    }

    #[test]
    fn section_kind_round_trip() {
        assert_eq!(SectionKind::from_u16(1), Some(SectionKind::Metadata));
        assert_eq!(SectionKind::from_u16(2), Some(SectionKind::Shards));
        assert_eq!(SectionKind::from_u16(3), Some(SectionKind::Tools));
        assert_eq!(SectionKind::from_u16(4), Some(SectionKind::Vectors));
        assert_eq!(SectionKind::from_u16(5), Some(SectionKind::Graph));
        assert_eq!(SectionKind::from_u16(0), None);
        assert_eq!(SectionKind::from_u16(99), None);
    }

    #[test]
    fn all_four_payload_sections_round_trip_inside_bundle_container() {
        let shards = ShardTable::new(vec![
            ShardRecord::standard(
                100,
                48,
                "Parse target repository and call fetch_open_prs to check for collisions.",
            )
            .unwrap(),
            ShardRecord::minimal_guard(101, 14, "Abort if a matching PR already exists.").unwrap(),
        ])
        .unwrap();
        let tools = ToolRegistry::new(vec![ToolRecord::new(
            1,
            "fetch_open_prs",
            br#"{"repo":"string"}"#.to_vec(),
            SideEffectClass::ReadOnly,
        )
        .unwrap()])
        .unwrap();
        let vectors = VectorIndex::new(
            4,
            vec![VectorEntry::new(1, 0.01, 0.80, 10, vec![120, -40, 15, 0]).unwrap()],
        )
        .unwrap();
        let graph = StateGraph::new(vec![GraphNode {
            node_id: 1,
            shard_id: 100,
            tool_ids: vec![1],
            register_reads: vec!["repo".to_owned()],
            register_writes: vec!["open_prs".to_owned()],
            transitions: vec![Transition {
                priority: 1,
                condition: TransitionCondition::ToolSuccess,
                target: TransitionTarget::Terminal,
            }],
            escape_policy: EscapePolicy::new(1, 0.75, EscapeAction::EscalateToLlm).unwrap(),
        }])
        .unwrap();

        let shard_bytes = shards.encode().unwrap();
        let tool_bytes = tools.encode().unwrap();
        let vector_bytes = vectors.encode().unwrap();
        let graph_bytes = graph.encode().unwrap();

        let bundle = encode_container(
            4,
            1,
            &[
                SectionInput {
                    kind: SectionKind::Shards,
                    item_count: shards.item_count().unwrap(),
                    payload: &shard_bytes,
                },
                SectionInput {
                    kind: SectionKind::Tools,
                    item_count: tools.item_count().unwrap(),
                    payload: &tool_bytes,
                },
                SectionInput {
                    kind: SectionKind::Vectors,
                    item_count: vectors.item_count().unwrap(),
                    payload: &vector_bytes,
                },
                SectionInput {
                    kind: SectionKind::Graph,
                    item_count: graph.item_count().unwrap(),
                    payload: &graph_bytes,
                },
            ],
        )
        .unwrap();

        let parsed = BundleContainer::parse(&bundle).unwrap();
        assert_eq!(parsed.header().vector_dim, 4);
        assert_eq!(parsed.header().entry_node_id, 1);

        let (_, s_bytes) = parsed.section(SectionKind::Shards).unwrap();
        assert_eq!(ShardTable::decode(s_bytes).unwrap(), shards);

        let (_, t_bytes) = parsed.section(SectionKind::Tools).unwrap();
        assert_eq!(ToolRegistry::decode(t_bytes).unwrap(), tools);

        let (_, v_bytes) = parsed.section(SectionKind::Vectors).unwrap();
        assert_eq!(VectorIndex::decode(v_bytes).unwrap(), vectors);

        let (_, g_bytes) = parsed.section(SectionKind::Graph).unwrap();
        assert_eq!(StateGraph::decode(g_bytes).unwrap(), graph);
    }
}
