use crate::{FormatError, SectionKind};

const VECTOR_SECTION_HEADER_SIZE: usize = 6;
const VECTOR_ENTRY_HEADER_SIZE: usize = 20;

/// Sentinel wire value indicating a root-level routing vector (not scoped to a parent node).
pub const ROOT_SCOPE_NODE_ID: u32 = u32::MAX;

/// A single symmetric `int8` quantized routing vector entry in Section 4 (`Vectors`).
#[derive(Debug, Clone, PartialEq)]
pub struct VectorEntry {
    pub target_node_id: u32,
    /// Optional parent node ID for hierarchical sub-rule routing (`None` = root router).
    pub scope_node_id: Option<u32>,
    pub scale: f32,
    pub min_confidence: f32,
    pub priority: u16,
    pub flags: u16,
    pub values: Vec<i8>,
}

impl VectorEntry {
    /// Creates and validates a root-level quantized routing vector entry.
    pub fn new(
        target_node_id: u32,
        scale: f32,
        min_confidence: f32,
        priority: u16,
        values: Vec<i8>,
    ) -> Result<Self, FormatError> {
        let entry = Self {
            target_node_id,
            scope_node_id: None,
            scale,
            min_confidence,
            priority,
            flags: 0,
            values,
        };
        entry.validate_fields()?;
        Ok(entry)
    }

    /// Creates and validates a node-scoped sub-rule quantized routing vector entry.
    pub fn scoped(
        scope_node_id: u32,
        target_node_id: u32,
        scale: f32,
        min_confidence: f32,
        priority: u16,
        values: Vec<i8>,
    ) -> Result<Self, FormatError> {
        let entry = Self {
            target_node_id,
            scope_node_id: Some(scope_node_id),
            scale,
            min_confidence,
            priority,
            flags: 0,
            values,
        };
        entry.validate_fields()?;
        Ok(entry)
    }

    fn validate_fields(&self) -> Result<(), FormatError> {
        if self.flags != 0 {
            return Err(FormatError::NonZeroVectorFlags {
                target_node_id: self.target_node_id,
                flags: self.flags,
            });
        }
        if !self.scale.is_finite() || self.scale <= 0.0 {
            return Err(FormatError::InvalidVectorScale {
                target_node_id: self.target_node_id,
            });
        }
        if !self.min_confidence.is_finite() || !(0.0..=1.0).contains(&self.min_confidence) {
            return Err(FormatError::InvalidConfidenceThreshold {
                context: "VectorEntry::min_confidence",
            });
        }
        if self.scope_node_id == Some(ROOT_SCOPE_NODE_ID) {
            return Err(FormatError::LengthOverflow);
        }
        Ok(())
    }

    /// Validates this entry against the parent index's `vector_dim`.
    pub fn validate(&self, expected_dim: u16) -> Result<(), FormatError> {
        self.validate_fields()?;
        if self.values.len() != usize::from(expected_dim) {
            return Err(FormatError::VectorDimensionMismatch {
                expected: expected_dim,
                actual: self.values.len(),
            });
        }
        Ok(())
    }
}

/// Validated `int8` quantized routing vector index stored in Section 4 (`Vectors`).
#[derive(Debug, Clone, PartialEq)]
pub struct VectorIndex {
    vector_dim: u16,
    entries: Vec<VectorEntry>,
}

impl VectorIndex {
    /// Constructs a validated `VectorIndex`, checking non-zero dimension and every entry.
    pub fn new(vector_dim: u16, entries: Vec<VectorEntry>) -> Result<Self, FormatError> {
        if vector_dim == 0 {
            return Err(FormatError::ZeroVectorDimension);
        }
        for entry in &entries {
            entry.validate(vector_dim)?;
        }
        Ok(Self {
            vector_dim,
            entries,
        })
    }

    /// Returns the fixed vector dimension for all entries in this index.
    pub const fn vector_dim(&self) -> u16 {
        self.vector_dim
    }

    /// Returns all quantized routing vector entries.
    pub fn entries(&self) -> &[VectorEntry] {
        &self.entries
    }

    /// Returns the number of vector entries as `u32` for section directory metadata.
    pub fn item_count(&self) -> Result<u32, FormatError> {
        u32::try_from(self.entries.len()).map_err(|_| FormatError::LengthOverflow)
    }

    /// Encodes the vector index into its canonical little-endian binary representation.
    pub fn encode(&self) -> Result<Vec<u8>, FormatError> {
        if self.vector_dim == 0 {
            return Err(FormatError::ZeroVectorDimension);
        }
        let count = self.item_count()?;
        let dim = usize::from(self.vector_dim);
        let stride = VECTOR_ENTRY_HEADER_SIZE
            .checked_add(dim)
            .ok_or(FormatError::LengthOverflow)?;
        let total_bytes = self
            .entries
            .len()
            .checked_mul(stride)
            .and_then(|n| n.checked_add(VECTOR_SECTION_HEADER_SIZE))
            .ok_or(FormatError::LengthOverflow)?;

        let mut out = Vec::with_capacity(total_bytes);
        out.extend_from_slice(&self.vector_dim.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());

        for entry in &self.entries {
            entry.validate(self.vector_dim)?;
            let scope_wire = entry.scope_node_id.unwrap_or(ROOT_SCOPE_NODE_ID);
            out.extend_from_slice(&entry.target_node_id.to_le_bytes());
            out.extend_from_slice(&scope_wire.to_le_bytes());
            out.extend_from_slice(&entry.scale.to_le_bytes());
            out.extend_from_slice(&entry.min_confidence.to_le_bytes());
            out.extend_from_slice(&entry.priority.to_le_bytes());
            out.extend_from_slice(&entry.flags.to_le_bytes());
            for &v in &entry.values {
                out.push(v as u8);
            }
        }
        Ok(out)
    }

    /// Decodes and validates a `VectorIndex` from a `Vectors` section payload.
    pub fn decode(bytes: &[u8]) -> Result<Self, FormatError> {
        if bytes.len() < VECTOR_SECTION_HEADER_SIZE {
            return Err(FormatError::Truncated {
                expected: VECTOR_SECTION_HEADER_SIZE,
                actual: bytes.len(),
            });
        }
        let vector_dim = u16::from_le_bytes([bytes[0], bytes[1]]);
        if vector_dim == 0 {
            return Err(FormatError::ZeroVectorDimension);
        }
        let count = u32::from_le_bytes([bytes[2], bytes[3], bytes[4], bytes[5]]) as usize;
        let dim = usize::from(vector_dim);
        let stride = VECTOR_ENTRY_HEADER_SIZE
            .checked_add(dim)
            .ok_or(FormatError::LengthOverflow)?;
        let expected_len = count
            .checked_mul(stride)
            .and_then(|n| n.checked_add(VECTOR_SECTION_HEADER_SIZE))
            .ok_or(FormatError::LengthOverflow)?;

        if bytes.len() < expected_len {
            return Err(FormatError::Truncated {
                expected: expected_len,
                actual: bytes.len(),
            });
        }
        if bytes.len() > expected_len {
            return Err(FormatError::TrailingBytes {
                section: SectionKind::Vectors,
                extra: bytes.len() - expected_len,
            });
        }

        let mut entries = Vec::with_capacity(count);
        let mut cursor = VECTOR_SECTION_HEADER_SIZE;
        for _ in 0..count {
            let target_node_id = u32::from_le_bytes([
                bytes[cursor],
                bytes[cursor + 1],
                bytes[cursor + 2],
                bytes[cursor + 3],
            ]);
            let scope_wire = u32::from_le_bytes([
                bytes[cursor + 4],
                bytes[cursor + 5],
                bytes[cursor + 6],
                bytes[cursor + 7],
            ]);
            let scope_node_id = if scope_wire == ROOT_SCOPE_NODE_ID {
                None
            } else {
                Some(scope_wire)
            };
            let scale = f32::from_le_bytes([
                bytes[cursor + 8],
                bytes[cursor + 9],
                bytes[cursor + 10],
                bytes[cursor + 11],
            ]);
            let min_confidence = f32::from_le_bytes([
                bytes[cursor + 12],
                bytes[cursor + 13],
                bytes[cursor + 14],
                bytes[cursor + 15],
            ]);
            let priority = u16::from_le_bytes([bytes[cursor + 16], bytes[cursor + 17]]);
            let flags = u16::from_le_bytes([bytes[cursor + 18], bytes[cursor + 19]]);
            cursor += VECTOR_ENTRY_HEADER_SIZE;

            let values: Vec<i8> = bytes[cursor..cursor + dim]
                .iter()
                .map(|&b| b as i8)
                .collect();
            cursor += dim;

            entries.push(VectorEntry {
                target_node_id,
                scope_node_id,
                scale,
                min_confidence,
                priority,
                flags,
                values,
            });
        }

        Self::new(vector_dim, entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vector_index_round_trip_root_and_scoped() {
        let idx = VectorIndex::new(
            4,
            vec![
                VectorEntry::new(10, 0.0078, 0.75, 100, vec![127, -64, 0, 32]).unwrap(),
                VectorEntry::scoped(10, 11, 0.0156, 0.85, 50, vec![-128, 12, 99, -1]).unwrap(),
            ],
        )
        .unwrap();

        let encoded = idx.encode().unwrap();
        let decoded = VectorIndex::decode(&encoded).unwrap();
        assert_eq!(decoded, idx);
        assert_eq!(decoded.vector_dim(), 4);
        assert_eq!(decoded.item_count().unwrap(), 2);
        assert_eq!(decoded.entries()[0].scope_node_id, None);
        assert_eq!(decoded.entries()[1].scope_node_id, Some(10));
    }

    #[test]
    fn vector_index_rejects_invalid_dim_scale_confidence_and_trailing() {
        assert_eq!(
            VectorIndex::new(0, vec![]),
            Err(FormatError::ZeroVectorDimension)
        );

        let bad_scale = VectorEntry::new(1, 0.0, 0.5, 1, vec![1, 2]);
        assert_eq!(
            bad_scale,
            Err(FormatError::InvalidVectorScale { target_node_id: 1 })
        );

        let bad_nan = VectorEntry::new(2, f32::NAN, 0.5, 1, vec![1, 2]);
        assert_eq!(
            bad_nan,
            Err(FormatError::InvalidVectorScale { target_node_id: 2 })
        );

        let bad_conf = VectorEntry::new(3, 1.0, 1.05, 1, vec![1, 2]);
        assert_eq!(
            bad_conf,
            Err(FormatError::InvalidConfidenceThreshold {
                context: "VectorEntry::min_confidence",
            })
        );

        let entry = VectorEntry::new(4, 1.0, 0.8, 1, vec![1, 2, 3]).unwrap();
        assert_eq!(
            VectorIndex::new(4, vec![entry]),
            Err(FormatError::VectorDimensionMismatch {
                expected: 4,
                actual: 3,
            })
        );

        let valid = VectorIndex::new(
            2,
            vec![VectorEntry::new(1, 0.5, 0.6, 10, vec![10, -10]).unwrap()],
        )
        .unwrap();
        let mut encoded = valid.encode().unwrap();

        let mut bad_flags = encoded.clone();
        bad_flags[24..26].copy_from_slice(&1u16.to_le_bytes());
        assert_eq!(
            VectorIndex::decode(&bad_flags),
            Err(FormatError::NonZeroVectorFlags {
                target_node_id: 1,
                flags: 1,
            })
        );

        encoded.push(0x00);
        assert_eq!(
            VectorIndex::decode(&encoded),
            Err(FormatError::TrailingBytes {
                section: SectionKind::Vectors,
                extra: 1,
            })
        );
    }
}
