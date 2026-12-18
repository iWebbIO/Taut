use std::fmt;

use crate::SectionKind;

/// Errors produced when encoding, decoding, or validating `.taut` binary bundles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatError {
    /// Input buffer was shorter than the required structural length.
    Truncated { expected: usize, actual: usize },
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
    /// Encoded bundle exceeded `u32` byte-offset or length limits.
    LengthOverflow,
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
                write!(f, "bundle length or section count exceeds u32/u16 limits")
            }
        }
    }
}

impl std::error::Error for FormatError {}
