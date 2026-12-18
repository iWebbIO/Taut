use std::fmt;

use crate::SectionKind;

/// Errors produced when encoding, decoding, or validating `.taut` binary bundles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatError {
    /// Input buffer was shorter than the required structural length.
    Truncated { expected: usize, actual: usize },
    /// Section payload contained unexpected trailing bytes after all declared records.
    TrailingBytes { section: SectionKind, extra: usize },
    /// File magic bytes did not match `TAUT`.
    InvalidMagic([u8; 4]),
    /// Bundle major version is not supported by this decoder.
    UnsupportedMajorVersion { found: u16, supported: u16 },
    /// Reserved header flags were non-zero in v1.0.
    NonZeroHeaderFlags(u32),
    /// Reserved header or section padding bytes were non-zero.
    NonZeroReservedBytes,
    /// Section directory entry contained an unrecognized `section_kind`.
    UnknownSectionKind(u16),
    /// Reserved section flags were non-zero in v1.0.
    NonZeroSectionFlags(u16),
    /// Duplicate section kind appeared in the section directory.
    DuplicateSectionKind(SectionKind),
    /// A required section was missing from the `.taut` bundle container.
    MissingSection(SectionKind),
    /// Header `payload_size` did not match the actual file payload length.
    InvalidPayloadSize {
        header_payload_size: u32,
        actual_payload_size: usize,
    },
    /// Section payload started inside the header or section directory.
    SectionOverlapsDirectory {
        kind: SectionKind,
        offset: u32,
        data_start: usize,
    },
    /// Section payload extended past the end of the payload region.
    SectionOutOfBounds {
        kind: SectionKind,
        offset: u32,
        length: u32,
        payload_end: usize,
    },
    /// Two sections in the directory had overlapping byte ranges.
    OverlappingSections {
        first: SectionKind,
        second: SectionKind,
    },
    /// Section payload CRC32 did not match the directory entry checksum.
    SectionChecksumMismatch {
        kind: SectionKind,
        expected: u32,
        actual: u32,
    },
    /// Whole-file trailing CRC32 did not match the computed checksum.
    FileChecksumMismatch { expected: u32, actual: u32 },
    /// Encoded bundle exceeded `u32`/`u16` byte-offset or length limits.
    LengthOverflow,
    /// A byte sequence expected to be UTF-8 failed UTF-8 validation.
    InvalidUtf8 { section: SectionKind },
    /// A metadata identifier field was empty or contained whitespace.
    InvalidMetadataField { field: &'static str },
    /// Metadata listed the same source skill name more than once.
    DuplicateSkillName(String),
    /// Micro-prompt shard contained unknown or reserved flag bits.
    InvalidShardFlags { shard_id: u32, flags: u16 },
    /// Micro-prompt shard token count violated the spec budget.
    ShardTokenBudgetOutOfRange {
        shard_id: u32,
        token_count: u16,
        min: u16,
        max: u16,
    },
    /// Micro-prompt shard text was empty.
    EmptyShardPrompt { shard_id: u32 },
    /// Two micro-prompt shards declared the same `shard_id`.
    DuplicateShardId(u32),
    /// Tool record contained an unrecognized `SideEffectClass` tag.
    UnknownSideEffectClass { tool_id: u32, raw: u8 },
    /// Reserved tool flags were non-zero in v1.0.
    NonZeroToolFlags { tool_id: u32, flags: u16 },
    /// Tool name was empty or contained whitespace.
    InvalidToolName { tool_id: u32 },
    /// Tool compact schema payload was empty.
    EmptyToolSchema { tool_id: u32 },
    /// Two tool records declared the same `tool_id`.
    DuplicateToolId(u32),
    /// Two tool records declared the same tool name.
    DuplicateToolName(String),
    /// Vector index declared `vector_dim == 0`.
    ZeroVectorDimension,
    /// Header `vector_dim` did not match the `VectorIndex` section's `vector_dim`.
    HeaderVectorDimMismatch { header_dim: u16, index_dim: u16 },
    /// Quantized vector length did not match the index's `vector_dim`.
    VectorDimensionMismatch { expected: u16, actual: usize },
    /// Vector `scale` factor was non-finite or not strictly positive.
    InvalidVectorScale { target_node_id: u32 },
    /// Confidence threshold was non-finite or outside `0.0..=1.0`.
    InvalidConfidenceThreshold { context: &'static str },
    /// Reserved vector entry flags were non-zero in v1.0.
    NonZeroVectorFlags { target_node_id: u32, flags: u16 },
    /// Graph node attached more than `MAX_TOOLS_PER_NODE` (3) scoped tools.
    TooManyToolsForNode {
        node_id: u32,
        count: usize,
        max: usize,
    },
    /// Graph node listed the same `tool_id` more than once.
    DuplicateToolOnNode { node_id: u32, tool_id: u32 },
    /// Graph node register name was empty or contained whitespace.
    InvalidRegisterName { node_id: u32 },
    /// Graph node listed the same register name more than once in reads or writes.
    DuplicateRegisterOnNode { node_id: u32, register: String },
    /// Transition `MatchOutput` pattern was empty.
    EmptyMatchPattern { node_id: u32 },
    /// Transition condition tag was not recognized.
    UnknownTransitionCondition(u8),
    /// Transition target tag was not recognized.
    UnknownTransitionTarget(u8),
    /// Escape policy action tag was not recognized.
    UnknownEscapeAction(u8),
    /// Two graph nodes declared the same `node_id`.
    DuplicateNodeId(u32),
    /// A transition or fallback policy targeted a `node_id` not present in the graph.
    UnknownTargetNode {
        from_node_id: u32,
        target_node_id: u32,
    },
    /// Bundle `entry_node_id` did not exist in the state graph.
    MissingEntryNode(u32),
    /// A graph node referenced a `shard_id` not present in the shard table.
    UnknownShardReference { node_id: u32, shard_id: u32 },
    /// A graph node referenced a `tool_id` not present in the tool registry.
    UnknownToolReference { node_id: u32, tool_id: u32 },
    /// A routing vector targeted a `node_id` not present in the state graph.
    UnknownVectorTargetNode { target_node_id: u32 },
    /// A scoped routing vector referenced a `scope_node_id` not present in the state graph.
    UnknownVectorScopeNode { scope_node_id: u32 },
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated { expected, actual } => {
                write!(
                    f,
                    "truncated .taut buffer: expected at least {expected} bytes, got {actual}"
                )
            }
            Self::TrailingBytes { section, extra } => {
                write!(
                    f,
                    "section {section:?} contains {extra} unexpected trailing bytes"
                )
            }
            Self::InvalidMagic(magic) => {
                write!(f, "invalid .taut magic bytes: {magic:?}")
            }
            Self::UnsupportedMajorVersion { found, supported } => {
                write!(
                    f,
                    "unsupported .taut major version {found} (supported: {supported})"
                )
            }
            Self::NonZeroHeaderFlags(flags) => {
                write!(
                    f,
                    "reserved header flags must be zero in v1.0, got {flags:#x}"
                )
            }
            Self::NonZeroReservedBytes => {
                write!(f, "reserved bytes must be zero-filled in v1.0")
            }
            Self::UnknownSectionKind(raw) => {
                write!(f, "unknown section kind: {raw}")
            }
            Self::NonZeroSectionFlags(flags) => {
                write!(
                    f,
                    "reserved section flags must be zero in v1.0, got {flags:#x}"
                )
            }
            Self::DuplicateSectionKind(kind) => {
                write!(f, "duplicate section kind in directory: {kind:?}")
            }
            Self::MissingSection(kind) => {
                write!(f, "required section {kind:?} is missing from .taut bundle")
            }
            Self::InvalidPayloadSize {
                header_payload_size,
                actual_payload_size,
            } => {
                write!(
                    f,
                    "header payload_size {header_payload_size} does not match actual payload size {actual_payload_size}"
                )
            }
            Self::SectionOverlapsDirectory {
                kind,
                offset,
                data_start,
            } => {
                write!(
                    f,
                    "section {kind:?} offset {offset} overlaps header/directory ending at {data_start}"
                )
            }
            Self::SectionOutOfBounds {
                kind,
                offset,
                length,
                payload_end,
            } => {
                write!(
                    f,
                    "section {kind:?} range {offset}..+({length}) exceeds payload end {payload_end}"
                )
            }
            Self::OverlappingSections { first, second } => {
                write!(f, "sections {first:?} and {second:?} overlap")
            }
            Self::SectionChecksumMismatch {
                kind,
                expected,
                actual,
            } => {
                write!(
                    f,
                    "section {kind:?} CRC32 mismatch: expected {expected:#010x}, got {actual:#010x}"
                )
            }
            Self::FileChecksumMismatch { expected, actual } => {
                write!(
                    f,
                    "file CRC32 mismatch: expected {expected:#010x}, got {actual:#010x}"
                )
            }
            Self::LengthOverflow => {
                write!(f, "bundle length or record count exceeds u32/u16 limits")
            }
            Self::InvalidUtf8 { section } => {
                write!(f, "invalid UTF-8 string in section {section:?}")
            }
            Self::InvalidMetadataField { field } => {
                write!(
                    f,
                    "metadata field '{field}' must be non-empty and contain no whitespace"
                )
            }
            Self::DuplicateSkillName(name) => {
                write!(f, "duplicate skill name in bundle metadata: {name}")
            }
            Self::InvalidShardFlags { shard_id, flags } => {
                write!(f, "shard {shard_id} has unsupported flags {flags:#x}")
            }
            Self::ShardTokenBudgetOutOfRange {
                shard_id,
                token_count,
                min,
                max,
            } => {
                write!(
                    f,
                    "shard {shard_id} token_count {token_count} is outside allowed range {min}..={max}"
                )
            }
            Self::EmptyShardPrompt { shard_id } => {
                write!(f, "shard {shard_id} prompt text must not be empty")
            }
            Self::DuplicateShardId(shard_id) => {
                write!(f, "duplicate shard_id in shard table: {shard_id}")
            }
            Self::UnknownSideEffectClass { tool_id, raw } => {
                write!(f, "tool {tool_id} has unknown side_effect_class {raw}")
            }
            Self::NonZeroToolFlags { tool_id, flags } => {
                write!(
                    f,
                    "tool {tool_id} reserved flags must be zero in v1.0, got {flags:#x}"
                )
            }
            Self::InvalidToolName { tool_id } => {
                write!(
                    f,
                    "tool {tool_id} name must be non-empty and contain no whitespace"
                )
            }
            Self::EmptyToolSchema { tool_id } => {
                write!(f, "tool {tool_id} compact_schema must not be empty")
            }
            Self::DuplicateToolId(tool_id) => {
                write!(f, "duplicate tool_id in tool registry: {tool_id}")
            }
            Self::DuplicateToolName(name) => {
                write!(f, "duplicate tool name in tool registry: {name}")
            }
            Self::ZeroVectorDimension => {
                write!(f, "vector_dim must be greater than zero")
            }
            Self::HeaderVectorDimMismatch {
                header_dim,
                index_dim,
            } => {
                write!(
                    f,
                    "header vector_dim {header_dim} does not match vector index dim {index_dim}"
                )
            }
            Self::VectorDimensionMismatch { expected, actual } => {
                write!(
                    f,
                    "quantized vector dimension mismatch: expected {expected}, got {actual}"
                )
            }
            Self::InvalidVectorScale { target_node_id } => {
                write!(
                    f,
                    "vector targeting node {target_node_id} must have finite scale > 0.0"
                )
            }
            Self::InvalidConfidenceThreshold { context } => {
                write!(
                    f,
                    "confidence threshold in {context} must be finite and within 0.0..=1.0"
                )
            }
            Self::NonZeroVectorFlags {
                target_node_id,
                flags,
            } => {
                write!(
                    f,
                    "vector targeting node {target_node_id} reserved flags must be zero in v1.0, got {flags:#x}"
                )
            }
            Self::TooManyToolsForNode {
                node_id,
                count,
                max,
            } => {
                write!(
                    f,
                    "graph node {node_id} declares {count} tools, exceeding max {max}"
                )
            }
            Self::DuplicateToolOnNode { node_id, tool_id } => {
                write!(
                    f,
                    "graph node {node_id} references duplicate tool_id {tool_id}"
                )
            }
            Self::InvalidRegisterName { node_id } => {
                write!(
                    f,
                    "graph node {node_id} register name must be non-empty and contain no whitespace"
                )
            }
            Self::DuplicateRegisterOnNode { node_id, register } => {
                write!(
                    f,
                    "graph node {node_id} references duplicate register '{register}'"
                )
            }
            Self::EmptyMatchPattern { node_id } => {
                write!(
                    f,
                    "graph node {node_id} MatchOutput transition pattern must not be empty"
                )
            }
            Self::UnknownTransitionCondition(raw) => {
                write!(f, "unknown transition condition tag: {raw}")
            }
            Self::UnknownTransitionTarget(raw) => {
                write!(f, "unknown transition target tag: {raw}")
            }
            Self::UnknownEscapeAction(raw) => {
                write!(f, "unknown escape policy action tag: {raw}")
            }
            Self::DuplicateNodeId(node_id) => {
                write!(f, "duplicate node_id in state graph: {node_id}")
            }
            Self::UnknownTargetNode {
                from_node_id,
                target_node_id,
            } => {
                write!(
                    f,
                    "graph node {from_node_id} references unknown target node_id {target_node_id}"
                )
            }
            Self::MissingEntryNode(node_id) => {
                write!(f, "entry_node_id {node_id} does not exist in state graph")
            }
            Self::UnknownShardReference { node_id, shard_id } => {
                write!(
                    f,
                    "graph node {node_id} references unknown shard_id {shard_id}"
                )
            }
            Self::UnknownToolReference { node_id, tool_id } => {
                write!(
                    f,
                    "graph node {node_id} references unknown tool_id {tool_id}"
                )
            }
            Self::UnknownVectorTargetNode { target_node_id } => {
                write!(
                    f,
                    "routing vector references unknown target_node_id {target_node_id}"
                )
            }
            Self::UnknownVectorScopeNode { scope_node_id } => {
                write!(
                    f,
                    "scoped routing vector references unknown scope_node_id {scope_node_id}"
                )
            }
        }
    }
}

impl std::error::Error for FormatError {}
