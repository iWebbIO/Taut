use crate::crc32::crc32;
use crate::{
    FormatError, SectionKind, FOOTER_SIZE, FORMAT_VERSION_MAJOR, FORMAT_VERSION_MINOR, HEADER_SIZE,
    MAGIC, SECTION_ENTRY_SIZE,
};

/// Little-endian 32-byte `.taut` v1 fixed file header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub version_major: u16,
    pub version_minor: u16,
    pub flags: u32,
    pub section_count: u16,
    pub vector_dim: u16,
    pub entry_node_id: u32,
    pub payload_size: u32,
}

impl Header {
    /// Creates a new v1.0 header with zeroed reserved flags.
    pub const fn new(
        section_count: u16,
        vector_dim: u16,
        entry_node_id: u32,
        payload_size: u32,
    ) -> Self {
        Self {
            version_major: FORMAT_VERSION_MAJOR,
            version_minor: FORMAT_VERSION_MINOR,
            flags: 0,
            section_count,
            vector_dim,
            entry_node_id,
            payload_size,
        }
    }

    /// Encodes the header into its canonical 32-byte little-endian representation.
    pub fn encode(&self) -> Result<[u8; HEADER_SIZE], FormatError> {
        if self.version_major != FORMAT_VERSION_MAJOR {
            return Err(FormatError::UnsupportedMajorVersion {
                found: self.version_major,
                supported: FORMAT_VERSION_MAJOR,
            });
        }
        if self.flags != 0 {
            return Err(FormatError::NonZeroHeaderFlags(self.flags));
        }

        let mut buf = [0u8; HEADER_SIZE];
        buf[0..4].copy_from_slice(&MAGIC);
        buf[4..6].copy_from_slice(&self.version_major.to_le_bytes());
        buf[6..8].copy_from_slice(&self.version_minor.to_le_bytes());
        buf[8..12].copy_from_slice(&self.flags.to_le_bytes());
        buf[12..14].copy_from_slice(&self.section_count.to_le_bytes());
        buf[14..16].copy_from_slice(&self.vector_dim.to_le_bytes());
        buf[16..20].copy_from_slice(&self.entry_node_id.to_le_bytes());
        buf[20..24].copy_from_slice(&self.payload_size.to_le_bytes());
        Ok(buf)
    }

    /// Decodes and validates a 32-byte `.taut` fixed header.
    pub fn decode(bytes: &[u8]) -> Result<Self, FormatError> {
        if bytes.len() < HEADER_SIZE {
            return Err(FormatError::Truncated {
                expected: HEADER_SIZE,
                actual: bytes.len(),
            });
        }

        let magic = [bytes[0], bytes[1], bytes[2], bytes[3]];
        if magic != MAGIC {
            return Err(FormatError::InvalidMagic(magic));
        }

        let version_major = read_u16_le(bytes, 4);
        if version_major != FORMAT_VERSION_MAJOR {
            return Err(FormatError::UnsupportedMajorVersion {
                found: version_major,
                supported: FORMAT_VERSION_MAJOR,
            });
        }

        let version_minor = read_u16_le(bytes, 6);
        let flags = read_u32_le(bytes, 8);
        if flags != 0 {
            return Err(FormatError::NonZeroHeaderFlags(flags));
        }

        if bytes[24..32].iter().any(|&b| b != 0) {
            return Err(FormatError::NonZeroReservedBytes);
        }

        Ok(Self {
            version_major,
            version_minor,
            flags,
            section_count: read_u16_le(bytes, 12),
            vector_dim: read_u16_le(bytes, 14),
            entry_node_id: read_u32_le(bytes, 16),
            payload_size: read_u32_le(bytes, 20),
        })
    }
}

/// Little-endian 24-byte section directory entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SectionEntry {
    pub kind: SectionKind,
    pub flags: u16,
    pub offset: u32,
    pub length: u32,
    pub item_count: u32,
    pub crc32: u32,
}

impl SectionEntry {
    /// Encodes this directory entry into its canonical 24-byte little-endian layout.
    pub fn encode(&self) -> Result<[u8; SECTION_ENTRY_SIZE], FormatError> {
        if self.flags != 0 {
            return Err(FormatError::NonZeroSectionFlags(self.flags));
        }

        let mut buf = [0u8; SECTION_ENTRY_SIZE];
        buf[0..2].copy_from_slice(&(self.kind as u16).to_le_bytes());
        buf[2..4].copy_from_slice(&self.flags.to_le_bytes());
        buf[4..8].copy_from_slice(&self.offset.to_le_bytes());
        buf[8..12].copy_from_slice(&self.length.to_le_bytes());
        buf[12..16].copy_from_slice(&self.item_count.to_le_bytes());
        buf[16..20].copy_from_slice(&self.crc32.to_le_bytes());
        Ok(buf)
    }

    /// Decodes and validates a 24-byte section directory entry.
    pub fn decode(bytes: &[u8]) -> Result<Self, FormatError> {
        if bytes.len() < SECTION_ENTRY_SIZE {
            return Err(FormatError::Truncated {
                expected: SECTION_ENTRY_SIZE,
                actual: bytes.len(),
            });
        }

        let raw_kind = read_u16_le(bytes, 0);
        let kind =
            SectionKind::from_u16(raw_kind).ok_or(FormatError::UnknownSectionKind(raw_kind))?;

        let flags = read_u16_le(bytes, 2);
        if flags != 0 {
            return Err(FormatError::NonZeroSectionFlags(flags));
        }

        if bytes[20..24].iter().any(|&b| b != 0) {
            return Err(FormatError::NonZeroReservedBytes);
        }

        Ok(Self {
            kind,
            flags,
            offset: read_u32_le(bytes, 4),
            length: read_u32_le(bytes, 8),
            item_count: read_u32_le(bytes, 12),
            crc32: read_u32_le(bytes, 16),
        })
    }
}

/// Raw section input passed to [`encode_container`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SectionInput<'a> {
    pub kind: SectionKind,
    pub item_count: u32,
    pub payload: &'a [u8],
}

/// Zero-copy validated view of a `.taut` v1 binary container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleContainer<'a> {
    header: Header,
    entries: Vec<SectionEntry>,
    raw: &'a [u8],
}

impl<'a> BundleContainer<'a> {
    /// Parses and validates a complete `.taut` binary container (header, directory, bounds,
    /// non-overlapping ranges, per-section CRC32, and trailing whole-file CRC32).
    pub fn parse(bytes: &'a [u8]) -> Result<Self, FormatError> {
        let min_len = HEADER_SIZE + FOOTER_SIZE;
        if bytes.len() < min_len {
            return Err(FormatError::Truncated {
                expected: min_len,
                actual: bytes.len(),
            });
        }

        let footer_offset = bytes.len() - FOOTER_SIZE;
        let expected_file_crc = read_u32_le(bytes, footer_offset);
        let actual_file_crc = crc32(&bytes[..footer_offset]);
        if actual_file_crc != expected_file_crc {
            return Err(FormatError::FileChecksumMismatch {
                expected: expected_file_crc,
                actual: actual_file_crc,
            });
        }

        let header = Header::decode(&bytes[..HEADER_SIZE])?;
        let actual_payload_size = footer_offset - HEADER_SIZE;
        if usize::try_from(header.payload_size).ok() != Some(actual_payload_size) {
            return Err(FormatError::InvalidPayloadSize {
                header_payload_size: header.payload_size,
                actual_payload_size,
            });
        }

        let directory_len = usize::from(header.section_count)
            .checked_mul(SECTION_ENTRY_SIZE)
            .ok_or(FormatError::LengthOverflow)?;
        let data_start = HEADER_SIZE
            .checked_add(directory_len)
            .ok_or(FormatError::LengthOverflow)?;
        if data_start > footer_offset {
            return Err(FormatError::Truncated {
                expected: data_start + FOOTER_SIZE,
                actual: bytes.len(),
            });
        }

        let mut entries = Vec::with_capacity(usize::from(header.section_count));
        let mut seen_kinds = [false; 6];
        let mut ranges: Vec<(usize, usize, SectionKind)> =
            Vec::with_capacity(usize::from(header.section_count));

        for idx in 0..usize::from(header.section_count) {
            let start = HEADER_SIZE + idx * SECTION_ENTRY_SIZE;
            let entry = SectionEntry::decode(&bytes[start..start + SECTION_ENTRY_SIZE])?;

            let kind_slot = entry.kind as usize;
            if seen_kinds[kind_slot] {
                return Err(FormatError::DuplicateSectionKind(entry.kind));
            }
            seen_kinds[kind_slot] = true;

            let sec_offset =
                usize::try_from(entry.offset).map_err(|_| FormatError::LengthOverflow)?;
            let sec_len = usize::try_from(entry.length).map_err(|_| FormatError::LengthOverflow)?;
            if sec_offset < data_start {
                return Err(FormatError::SectionOverlapsDirectory {
                    kind: entry.kind,
                    offset: entry.offset,
                    data_start,
                });
            }
            let sec_end =
                sec_offset
                    .checked_add(sec_len)
                    .ok_or(FormatError::SectionOutOfBounds {
                        kind: entry.kind,
                        offset: entry.offset,
                        length: entry.length,
                        payload_end: footer_offset,
                    })?;
            if sec_end > footer_offset {
                return Err(FormatError::SectionOutOfBounds {
                    kind: entry.kind,
                    offset: entry.offset,
                    length: entry.length,
                    payload_end: footer_offset,
                });
            }

            let payload = &bytes[sec_offset..sec_end];
            let actual_sec_crc = crc32(payload);
            if actual_sec_crc != entry.crc32 {
                return Err(FormatError::SectionChecksumMismatch {
                    kind: entry.kind,
                    expected: entry.crc32,
                    actual: actual_sec_crc,
                });
            }

            ranges.push((sec_offset, sec_end, entry.kind));
            entries.push(entry);
        }

        ranges.sort_unstable_by_key(|&(start, end, _)| (start, end));
        for pair in ranges.windows(2) {
            let (_, prev_end, prev_kind) = pair[0];
            let (next_start, _, next_kind) = pair[1];
            if next_start < prev_end {
                return Err(FormatError::OverlappingSections {
                    first: prev_kind,
                    second: next_kind,
                });
            }
        }

        Ok(Self {
            header,
            entries,
            raw: bytes,
        })
    }

    /// Returns the validated file header.
    pub const fn header(&self) -> Header {
        self.header
    }

    /// Returns the validated section directory entries.
    pub fn entries(&self) -> &[SectionEntry] {
        &self.entries
    }

    /// Returns the directory entry and zero-copy payload slice for a given [`SectionKind`].
    pub fn section(&self, kind: SectionKind) -> Option<(SectionEntry, &'a [u8])> {
        let entry = self.entries.iter().copied().find(|e| e.kind == kind)?;
        let start = entry.offset as usize;
        let end = start + entry.length as usize;
        Some((entry, &self.raw[start..end]))
    }
}

/// Encodes a validated `.taut` v1 binary container with per-section and trailing CRC32 checksums.
pub fn encode_container(
    vector_dim: u16,
    entry_node_id: u32,
    sections: &[SectionInput<'_>],
) -> Result<Vec<u8>, FormatError> {
    let section_count = u16::try_from(sections.len()).map_err(|_| FormatError::LengthOverflow)?;
    let mut seen_kinds = [false; 6];
    for sec in sections {
        let slot = sec.kind as usize;
        if seen_kinds[slot] {
            return Err(FormatError::DuplicateSectionKind(sec.kind));
        }
        seen_kinds[slot] = true;
    }

    let directory_len = sections
        .len()
        .checked_mul(SECTION_ENTRY_SIZE)
        .ok_or(FormatError::LengthOverflow)?;
    let data_start = HEADER_SIZE
        .checked_add(directory_len)
        .ok_or(FormatError::LengthOverflow)?;

    let mut total_section_bytes = 0usize;
    for sec in sections {
        total_section_bytes = total_section_bytes
            .checked_add(sec.payload.len())
            .ok_or(FormatError::LengthOverflow)?;
    }

    let payload_size_usize = directory_len
        .checked_add(total_section_bytes)
        .ok_or(FormatError::LengthOverflow)?;
    let payload_size =
        u32::try_from(payload_size_usize).map_err(|_| FormatError::LengthOverflow)?;

    let header = Header::new(section_count, vector_dim, entry_node_id, payload_size);
    let total_len = HEADER_SIZE
        .checked_add(payload_size_usize)
        .and_then(|n| n.checked_add(FOOTER_SIZE))
        .ok_or(FormatError::LengthOverflow)?;

    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(&header.encode()?);

    let mut cursor = data_start;
    for sec in sections {
        let offset = u32::try_from(cursor).map_err(|_| FormatError::LengthOverflow)?;
        let length = u32::try_from(sec.payload.len()).map_err(|_| FormatError::LengthOverflow)?;
        let entry = SectionEntry {
            kind: sec.kind,
            flags: 0,
            offset,
            length,
            item_count: sec.item_count,
            crc32: crc32(sec.payload),
        };
        out.extend_from_slice(&entry.encode()?);
        cursor = cursor
            .checked_add(sec.payload.len())
            .ok_or(FormatError::LengthOverflow)?;
    }

    for sec in sections {
        out.extend_from_slice(sec.payload);
    }

    let file_crc = crc32(&out);
    out.extend_from_slice(&file_crc.to_le_bytes());
    Ok(out)
}

fn read_u16_le(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn read_u32_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resign_file_crc(buf: &mut [u8]) {
        let end = buf.len() - FOOTER_SIZE;
        let crc = crc32(&buf[..end]);
        buf[end..].copy_from_slice(&crc.to_le_bytes());
    }

    #[test]
    fn header_round_trip() {
        let hdr = Header::new(5, 128, 42, 1024);
        let bytes = hdr.encode().expect("header should encode");
        assert_eq!(bytes.len(), HEADER_SIZE);
        let decoded = Header::decode(&bytes).expect("header should decode");
        assert_eq!(decoded, hdr);
    }

    #[test]
    fn header_rejects_bad_magic_version_flags_and_reserved() {
        let mut bytes = Header::new(1, 128, 0, 24).encode().unwrap();

        let mut bad_magic = bytes;
        bad_magic[0] = b'X';
        assert_eq!(
            Header::decode(&bad_magic),
            Err(FormatError::InvalidMagic(*b"XAUT"))
        );

        let mut bad_version = bytes;
        bad_version[4..6].copy_from_slice(&2u16.to_le_bytes());
        assert_eq!(
            Header::decode(&bad_version),
            Err(FormatError::UnsupportedMajorVersion {
                found: 2,
                supported: 1
            })
        );

        let mut bad_flags = bytes;
        bad_flags[8..12].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(
            Header::decode(&bad_flags),
            Err(FormatError::NonZeroHeaderFlags(1))
        );

        bytes[31] = 0xFF;
        assert_eq!(
            Header::decode(&bytes),
            Err(FormatError::NonZeroReservedBytes)
        );
    }

    #[test]
    fn container_round_trip_with_multiple_sections() {
        let sections = [
            SectionInput {
                kind: SectionKind::Metadata,
                item_count: 1,
                payload: b"taut-demo-v1",
            },
            SectionInput {
                kind: SectionKind::Shards,
                item_count: 2,
                payload: b"shard-payload-bytes",
            },
            SectionInput {
                kind: SectionKind::Graph,
                item_count: 3,
                payload: b"graph-bytes",
            },
        ];

        let encoded = encode_container(128, 7, &sections).expect("container should encode");
        let parsed = BundleContainer::parse(&encoded).expect("container should parse");

        assert_eq!(parsed.header().vector_dim, 128);
        assert_eq!(parsed.header().entry_node_id, 7);
        assert_eq!(parsed.header().section_count, 3);
        assert_eq!(parsed.entries().len(), 3);

        let (meta_entry, meta_bytes) = parsed.section(SectionKind::Metadata).unwrap();
        assert_eq!(meta_entry.item_count, 1);
        assert_eq!(meta_bytes, b"taut-demo-v1");

        let (graph_entry, graph_bytes) = parsed.section(SectionKind::Graph).unwrap();
        assert_eq!(graph_entry.item_count, 3);
        assert_eq!(graph_bytes, b"graph-bytes");
        assert!(parsed.section(SectionKind::Tools).is_none());
    }

    #[test]
    fn container_detects_file_crc_corruption() {
        let sections = [SectionInput {
            kind: SectionKind::Metadata,
            item_count: 1,
            payload: b"hello",
        }];
        let mut encoded = encode_container(64, 0, &sections).unwrap();
        let last_payload_idx = encoded.len() - FOOTER_SIZE - 1;
        encoded[last_payload_idx] ^= 0x01;

        assert!(matches!(
            BundleContainer::parse(&encoded),
            Err(FormatError::FileChecksumMismatch { .. })
        ));
    }

    #[test]
    fn container_detects_section_crc_mismatch_even_with_resigned_file_crc() {
        let sections = [SectionInput {
            kind: SectionKind::Shards,
            item_count: 1,
            payload: b"micro-shard",
        }];
        let mut encoded = encode_container(128, 0, &sections).unwrap();
        let sec_byte_idx = HEADER_SIZE + SECTION_ENTRY_SIZE;
        encoded[sec_byte_idx] ^= 0x80;
        resign_file_crc(&mut encoded);

        assert!(matches!(
            BundleContainer::parse(&encoded),
            Err(FormatError::SectionChecksumMismatch {
                kind: SectionKind::Shards,
                ..
            })
        ));
    }

    #[test]
    fn container_rejects_duplicate_and_overlapping_sections() {
        let dup = [
            SectionInput {
                kind: SectionKind::Tools,
                item_count: 1,
                payload: b"a",
            },
            SectionInput {
                kind: SectionKind::Tools,
                item_count: 1,
                payload: b"b",
            },
        ];
        assert_eq!(
            encode_container(128, 0, &dup),
            Err(FormatError::DuplicateSectionKind(SectionKind::Tools))
        );

        let valid = [
            SectionInput {
                kind: SectionKind::Metadata,
                item_count: 1,
                payload: b"aaaa",
            },
            SectionInput {
                kind: SectionKind::Shards,
                item_count: 1,
                payload: b"bbbb",
            },
        ];
        let mut encoded = encode_container(128, 0, &valid).unwrap();
        let first_offset = read_u32_le(&encoded, HEADER_SIZE + 4);
        let first_crc = read_u32_le(&encoded, HEADER_SIZE + 16);
        let second_entry = HEADER_SIZE + SECTION_ENTRY_SIZE;
        encoded[second_entry + 4..second_entry + 8].copy_from_slice(&first_offset.to_le_bytes());
        encoded[second_entry + 16..second_entry + 20].copy_from_slice(&first_crc.to_le_bytes());
        resign_file_crc(&mut encoded);

        assert_eq!(
            BundleContainer::parse(&encoded),
            Err(FormatError::OverlappingSections {
                first: SectionKind::Metadata,
                second: SectionKind::Shards,
            })
        );
    }

    #[test]
    fn container_rejects_out_of_bounds_section_and_truncated_input() {
        assert!(matches!(
            BundleContainer::parse(&[0u8; 10]),
            Err(FormatError::Truncated {
                expected: 36,
                actual: 10
            })
        ));

        let valid = [SectionInput {
            kind: SectionKind::Metadata,
            item_count: 1,
            payload: b"ok",
        }];
        let mut encoded = encode_container(128, 0, &valid).unwrap();
        encoded[HEADER_SIZE + 8..HEADER_SIZE + 12].copy_from_slice(&999u32.to_le_bytes());
        resign_file_crc(&mut encoded);

        assert!(matches!(
            BundleContainer::parse(&encoded),
            Err(FormatError::SectionOutOfBounds {
                kind: SectionKind::Metadata,
                ..
            })
        ));
    }
}
