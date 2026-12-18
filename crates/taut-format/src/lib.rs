#![forbid(unsafe_code)]
#![deny(warnings)]

//! Binary `.taut` single-file skill bundle format definitions, codecs, and core invariants.

pub mod bundle;
pub mod container;
pub mod crc32;
pub mod error;
pub mod graph;
pub mod metadata;
pub mod shards;
pub mod tools;
pub mod vectors;

pub use bundle::{BundleSummary, TautBundle};
pub use container::{encode_container, BundleContainer, Header, SectionEntry, SectionInput};
pub use crc32::crc32;
pub use error::FormatError;
pub use graph::{
    EscapeAction, EscapePolicy, GraphNode, StateGraph, Transition, TransitionCondition,
    TransitionTarget,
};
pub use metadata::BundleMetadata;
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
}
