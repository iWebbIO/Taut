use std::collections::BTreeSet;

use crate::{FormatError, SectionKind};

const TOOL_RECORD_HEADER_SIZE: usize = 14;

/// Side-effect classification for a scoped tool in Section 3 (`Tools`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SideEffectClass {
    /// Pure read-only query with no state mutations.
    ReadOnly = 0,
    /// Write operation safe to retry without duplicate external effects.
    IdempotentWrite = 1,
    /// Mutates local or remote state; requires deterministic post-condition checks.
    StateMutating = 2,
    /// External irreversible action (e.g., send email, charge card, delete resource).
    ExternalIrreversible = 3,
}

impl SideEffectClass {
    /// Converts a raw `u8` tag into a typed [`SideEffectClass`].
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::ReadOnly),
            1 => Some(Self::IdempotentWrite),
            2 => Some(Self::StateMutating),
            3 => Some(Self::ExternalIrreversible),
            _ => None,
        }
    }
}

/// Compact scoped tool definition stored in Section 3 (`Tools`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolRecord {
    pub tool_id: u32,
    pub name: String,
    pub compact_schema: Vec<u8>,
    pub side_effect_class: SideEffectClass,
    pub flags: u16,
}

impl ToolRecord {
    /// Creates and validates a v1.0 tool record with zeroed reserved flags.
    pub fn new(
        tool_id: u32,
        name: impl Into<String>,
        compact_schema: impl Into<Vec<u8>>,
        side_effect_class: SideEffectClass,
    ) -> Result<Self, FormatError> {
        let record = Self {
            tool_id,
            name: name.into(),
            compact_schema: compact_schema.into(),
            side_effect_class,
            flags: 0,
        };
        record.validate()?;
        Ok(record)
    }

    /// Validates tool flags, identifier formatting, and non-empty compact schema.
    pub fn validate(&self) -> Result<(), FormatError> {
        if self.flags != 0 {
            return Err(FormatError::NonZeroToolFlags {
                tool_id: self.tool_id,
                flags: self.flags,
            });
        }
        if self.name.is_empty() || self.name.chars().any(char::is_whitespace) {
            return Err(FormatError::InvalidToolName {
                tool_id: self.tool_id,
            });
        }
        if self.compact_schema.is_empty() {
            return Err(FormatError::EmptyToolSchema {
                tool_id: self.tool_id,
            });
        }
        let _ = u16::try_from(self.name.len()).map_err(|_| FormatError::LengthOverflow)?;
        let _ =
            u32::try_from(self.compact_schema.len()).map_err(|_| FormatError::LengthOverflow)?;
        Ok(())
    }
}

/// Validated registry of scoped tools encoded in the `.taut` `Tools` section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolRegistry {
    tools: Vec<ToolRecord>,
}

impl ToolRegistry {
    /// Constructs a validated `ToolRegistry`, rejecting duplicate IDs or duplicate names.
    pub fn new(tools: Vec<ToolRecord>) -> Result<Self, FormatError> {
        let mut seen_ids = BTreeSet::new();
        let mut seen_names = BTreeSet::new();
        for tool in &tools {
            tool.validate()?;
            if !seen_ids.insert(tool.tool_id) {
                return Err(FormatError::DuplicateToolId(tool.tool_id));
            }
            if !seen_names.insert(tool.name.as_str()) {
                return Err(FormatError::DuplicateToolName(tool.name.clone()));
            }
        }
        Ok(Self { tools })
    }

    /// Returns all registered tools in registry order.
    pub fn tools(&self) -> &[ToolRecord] {
        &self.tools
    }

    /// Looks up a tool by its unique `tool_id`.
    pub fn get(&self, tool_id: u32) -> Option<&ToolRecord> {
        self.tools.iter().find(|t| t.tool_id == tool_id)
    }

    /// Looks up a tool by its unique canonical name.
    pub fn get_by_name(&self, name: &str) -> Option<&ToolRecord> {
        self.tools.iter().find(|t| t.name == name)
    }

    /// Returns the number of tools as `u32` for section directory metadata.
    pub fn item_count(&self) -> Result<u32, FormatError> {
        u32::try_from(self.tools.len()).map_err(|_| FormatError::LengthOverflow)
    }

    /// Encodes the tool registry into its canonical little-endian binary representation.
    pub fn encode(&self) -> Result<Vec<u8>, FormatError> {
        let count = self.item_count()?;
        let mut total_bytes = 4usize;
        for tool in &self.tools {
            tool.validate()?;
            total_bytes = total_bytes
                .checked_add(TOOL_RECORD_HEADER_SIZE)
                .and_then(|n| n.checked_add(tool.name.len()))
                .and_then(|n| n.checked_add(tool.compact_schema.len()))
                .ok_or(FormatError::LengthOverflow)?;
        }

        let mut out = Vec::with_capacity(total_bytes);
        out.extend_from_slice(&count.to_le_bytes());
        for tool in &self.tools {
            let name_bytes = tool.name.as_bytes();
            let name_len =
                u16::try_from(name_bytes.len()).map_err(|_| FormatError::LengthOverflow)?;
            let schema_len = u32::try_from(tool.compact_schema.len())
                .map_err(|_| FormatError::LengthOverflow)?;

            out.extend_from_slice(&tool.tool_id.to_le_bytes());
            out.push(tool.side_effect_class as u8);
            out.push(0u8); // reserved byte
            out.extend_from_slice(&tool.flags.to_le_bytes());
            out.extend_from_slice(&name_len.to_le_bytes());
            out.extend_from_slice(&schema_len.to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(&tool.compact_schema);
        }
        Ok(out)
    }

    /// Decodes and validates a `ToolRegistry` from a `Tools` section payload.
    pub fn decode(bytes: &[u8]) -> Result<Self, FormatError> {
        if bytes.len() < 4 {
            return Err(FormatError::Truncated {
                expected: 4,
                actual: bytes.len(),
            });
        }
        let count = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
        let mut cursor = 4usize;
        let mut tools = Vec::with_capacity(count.min(1024));

        for _ in 0..count {
            let header_end = cursor
                .checked_add(TOOL_RECORD_HEADER_SIZE)
                .ok_or(FormatError::LengthOverflow)?;
            if header_end > bytes.len() {
                return Err(FormatError::Truncated {
                    expected: header_end,
                    actual: bytes.len(),
                });
            }

            let tool_id = u32::from_le_bytes([
                bytes[cursor],
                bytes[cursor + 1],
                bytes[cursor + 2],
                bytes[cursor + 3],
            ]);
            let raw_class = bytes[cursor + 4];
            let side_effect_class =
                SideEffectClass::from_u8(raw_class).ok_or(FormatError::UnknownSideEffectClass {
                    tool_id,
                    raw: raw_class,
                })?;
            if bytes[cursor + 5] != 0 {
                return Err(FormatError::NonZeroReservedBytes);
            }
            let flags = u16::from_le_bytes([bytes[cursor + 6], bytes[cursor + 7]]);
            let name_len = u16::from_le_bytes([bytes[cursor + 8], bytes[cursor + 9]]) as usize;
            let schema_len = u32::from_le_bytes([
                bytes[cursor + 10],
                bytes[cursor + 11],
                bytes[cursor + 12],
                bytes[cursor + 13],
            ]) as usize;
            cursor = header_end;

            let name_end = cursor
                .checked_add(name_len)
                .ok_or(FormatError::LengthOverflow)?;
            if name_end > bytes.len() {
                return Err(FormatError::Truncated {
                    expected: name_end,
                    actual: bytes.len(),
                });
            }
            let name = std::str::from_utf8(&bytes[cursor..name_end])
                .map_err(|_| FormatError::InvalidUtf8 {
                    section: SectionKind::Tools,
                })?
                .to_owned();
            cursor = name_end;

            let schema_end = cursor
                .checked_add(schema_len)
                .ok_or(FormatError::LengthOverflow)?;
            if schema_end > bytes.len() {
                return Err(FormatError::Truncated {
                    expected: schema_end,
                    actual: bytes.len(),
                });
            }
            let compact_schema = bytes[cursor..schema_end].to_vec();
            cursor = schema_end;

            tools.push(ToolRecord {
                tool_id,
                name,
                compact_schema,
                side_effect_class,
                flags,
            });
        }

        if cursor != bytes.len() {
            return Err(FormatError::TrailingBytes {
                section: SectionKind::Tools,
                extra: bytes.len() - cursor,
            });
        }

        Self::new(tools)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_registry_round_trip_and_lookups() {
        let registry = ToolRegistry::new(vec![
            ToolRecord::new(
                1,
                "lookup_order",
                br#"{"order_id":"string"}"#.to_vec(),
                SideEffectClass::ReadOnly,
            )
            .unwrap(),
            ToolRecord::new(
                2,
                "issue_refund",
                br#"{"order_id":"string","cents":"u32"}"#.to_vec(),
                SideEffectClass::ExternalIrreversible,
            )
            .unwrap(),
        ])
        .unwrap();

        let encoded = registry.encode().unwrap();
        let decoded = ToolRegistry::decode(&encoded).unwrap();
        assert_eq!(decoded, registry);
        assert_eq!(decoded.item_count().unwrap(), 2);
        assert_eq!(
            decoded.get(1).unwrap().side_effect_class,
            SideEffectClass::ReadOnly
        );
        assert_eq!(decoded.get_by_name("issue_refund").unwrap().tool_id, 2);
        assert!(decoded.get_by_name("missing").is_none());
    }

    #[test]
    fn tool_record_validation_rejects_bad_name_schema_and_duplicates() {
        assert_eq!(
            ToolRecord::new(1, "", b"{}".to_vec(), SideEffectClass::ReadOnly),
            Err(FormatError::InvalidToolName { tool_id: 1 })
        );
        assert_eq!(
            ToolRecord::new(2, "bad name", b"{}".to_vec(), SideEffectClass::ReadOnly),
            Err(FormatError::InvalidToolName { tool_id: 2 })
        );
        assert_eq!(
            ToolRecord::new(3, "valid_name", Vec::new(), SideEffectClass::ReadOnly),
            Err(FormatError::EmptyToolSchema { tool_id: 3 })
        );

        let dup_id = vec![
            ToolRecord::new(5, "tool_a", b"{}".to_vec(), SideEffectClass::ReadOnly).unwrap(),
            ToolRecord::new(
                5,
                "tool_b",
                b"{}".to_vec(),
                SideEffectClass::IdempotentWrite,
            )
            .unwrap(),
        ];
        assert_eq!(
            ToolRegistry::new(dup_id),
            Err(FormatError::DuplicateToolId(5))
        );

        let dup_name = vec![
            ToolRecord::new(5, "same_tool", b"{}".to_vec(), SideEffectClass::ReadOnly).unwrap(),
            ToolRecord::new(
                6,
                "same_tool",
                b"{}".to_vec(),
                SideEffectClass::StateMutating,
            )
            .unwrap(),
        ];
        assert_eq!(
            ToolRegistry::new(dup_name),
            Err(FormatError::DuplicateToolName("same_tool".to_owned()))
        );
    }

    #[test]
    fn tool_registry_decode_rejects_bad_class_reserved_flags_and_trailing() {
        let registry = ToolRegistry::new(vec![ToolRecord::new(
            1,
            "ping",
            b"{}".to_vec(),
            SideEffectClass::ReadOnly,
        )
        .unwrap()])
        .unwrap();
        let encoded = registry.encode().unwrap();

        let mut bad_class = encoded.clone();
        bad_class[8] = 9;
        assert_eq!(
            ToolRegistry::decode(&bad_class),
            Err(FormatError::UnknownSideEffectClass { tool_id: 1, raw: 9 })
        );

        let mut bad_reserved = encoded.clone();
        bad_reserved[9] = 1;
        assert_eq!(
            ToolRegistry::decode(&bad_reserved),
            Err(FormatError::NonZeroReservedBytes)
        );

        let mut bad_flags = encoded.clone();
        bad_flags[10..12].copy_from_slice(&1u16.to_le_bytes());
        assert_eq!(
            ToolRegistry::decode(&bad_flags),
            Err(FormatError::NonZeroToolFlags {
                tool_id: 1,
                flags: 1,
            })
        );

        let mut trailing = encoded;
        trailing.push(0x00);
        assert_eq!(
            ToolRegistry::decode(&trailing),
            Err(FormatError::TrailingBytes {
                section: SectionKind::Tools,
                extra: 1,
            })
        );
    }
}
