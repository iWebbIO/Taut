use std::collections::BTreeSet;

use crate::{FormatError, SectionKind, MAX_SHARD_TOKENS, MIN_SHARD_TOKENS};

/// Flag bit marking a minimal guard shard permitted below `MIN_SHARD_TOKENS` (`1..=80` tokens).
pub const SHARD_FLAG_MINIMAL_GUARD: u16 = 0x0001;

const ALLOWED_SHARD_FLAGS_MASK: u16 = SHARD_FLAG_MINIMAL_GUARD;
const SHARD_RECORD_HEADER_SIZE: usize = 12;

/// A single JIT micro-prompt shard stored in Section 2 (`Shards`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShardRecord {
    pub shard_id: u32,
    pub token_count: u16,
    pub flags: u16,
    pub prompt: String,
}

impl ShardRecord {
    /// Creates and validates a standard micro-prompt shard (`30..=80` tokens).
    pub fn standard(
        shard_id: u32,
        token_count: u16,
        prompt: impl Into<String>,
    ) -> Result<Self, FormatError> {
        let record = Self {
            shard_id,
            token_count,
            flags: 0,
            prompt: prompt.into(),
        };
        record.validate()?;
        Ok(record)
    }

    /// Creates and validates a minimal guard shard (`1..=80` tokens).
    pub fn minimal_guard(
        shard_id: u32,
        token_count: u16,
        prompt: impl Into<String>,
    ) -> Result<Self, FormatError> {
        let record = Self {
            shard_id,
            token_count,
            flags: SHARD_FLAG_MINIMAL_GUARD,
            prompt: prompt.into(),
        };
        record.validate()?;
        Ok(record)
    }

    /// Returns `true` if this shard is marked as a minimal guard shard.
    pub const fn is_minimal_guard(&self) -> bool {
        (self.flags & SHARD_FLAG_MINIMAL_GUARD) != 0
    }

    /// Validates shard flags, token budget, and non-empty prompt invariants.
    pub fn validate(&self) -> Result<(), FormatError> {
        if (self.flags & !ALLOWED_SHARD_FLAGS_MASK) != 0 {
            return Err(FormatError::InvalidShardFlags {
                shard_id: self.shard_id,
                flags: self.flags,
            });
        }
        if self.prompt.trim().is_empty() {
            return Err(FormatError::EmptyShardPrompt {
                shard_id: self.shard_id,
            });
        }
        let min_tokens = if self.is_minimal_guard() {
            1
        } else {
            MIN_SHARD_TOKENS
        };
        if self.token_count < min_tokens || self.token_count > MAX_SHARD_TOKENS {
            return Err(FormatError::ShardTokenBudgetOutOfRange {
                shard_id: self.shard_id,
                token_count: self.token_count,
                min: min_tokens,
                max: MAX_SHARD_TOKENS,
            });
        }
        Ok(())
    }
}

/// Validated collection of micro-prompt shards encoded in the `.taut` `Shards` section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShardTable {
    shards: Vec<ShardRecord>,
}

impl ShardTable {
    /// Constructs a validated `ShardTable`, rejecting invalid budgets or duplicate IDs.
    pub fn new(shards: Vec<ShardRecord>) -> Result<Self, FormatError> {
        let mut seen_ids = BTreeSet::new();
        for shard in &shards {
            shard.validate()?;
            if !seen_ids.insert(shard.shard_id) {
                return Err(FormatError::DuplicateShardId(shard.shard_id));
            }
        }
        Ok(Self { shards })
    }

    /// Returns all shards in table order.
    pub fn shards(&self) -> &[ShardRecord] {
        &self.shards
    }

    /// Looks up a shard by its unique `shard_id`.
    pub fn get(&self, shard_id: u32) -> Option<&ShardRecord> {
        self.shards.iter().find(|s| s.shard_id == shard_id)
    }

    /// Returns the number of shards as `u32` for section directory metadata.
    pub fn item_count(&self) -> Result<u32, FormatError> {
        u32::try_from(self.shards.len()).map_err(|_| FormatError::LengthOverflow)
    }

    /// Encodes the shard table into its canonical little-endian binary representation.
    pub fn encode(&self) -> Result<Vec<u8>, FormatError> {
        let count = self.item_count()?;
        let mut total_bytes = 4usize;
        for shard in &self.shards {
            shard.validate()?;
            let prompt_len = shard.prompt.len();
            let _ = u32::try_from(prompt_len).map_err(|_| FormatError::LengthOverflow)?;
            total_bytes = total_bytes
                .checked_add(SHARD_RECORD_HEADER_SIZE)
                .and_then(|n| n.checked_add(prompt_len))
                .ok_or(FormatError::LengthOverflow)?;
        }

        let mut out = Vec::with_capacity(total_bytes);
        out.extend_from_slice(&count.to_le_bytes());
        for shard in &self.shards {
            let prompt_bytes = shard.prompt.as_bytes();
            let prompt_len =
                u32::try_from(prompt_bytes.len()).map_err(|_| FormatError::LengthOverflow)?;
            out.extend_from_slice(&shard.shard_id.to_le_bytes());
            out.extend_from_slice(&shard.token_count.to_le_bytes());
            out.extend_from_slice(&shard.flags.to_le_bytes());
            out.extend_from_slice(&prompt_len.to_le_bytes());
            out.extend_from_slice(prompt_bytes);
        }
        Ok(out)
    }

    /// Decodes and validates a `ShardTable` from a `Shards` section payload.
    pub fn decode(bytes: &[u8]) -> Result<Self, FormatError> {
        if bytes.len() < 4 {
            return Err(FormatError::Truncated {
                expected: 4,
                actual: bytes.len(),
            });
        }
        let count = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
        let mut cursor = 4usize;
        let mut shards = Vec::with_capacity(count.min(1024));

        for _ in 0..count {
            let header_end = cursor
                .checked_add(SHARD_RECORD_HEADER_SIZE)
                .ok_or(FormatError::LengthOverflow)?;
            if header_end > bytes.len() {
                return Err(FormatError::Truncated {
                    expected: header_end,
                    actual: bytes.len(),
                });
            }

            let shard_id = u32::from_le_bytes([
                bytes[cursor],
                bytes[cursor + 1],
                bytes[cursor + 2],
                bytes[cursor + 3],
            ]);
            let token_count = u16::from_le_bytes([bytes[cursor + 4], bytes[cursor + 5]]);
            let flags = u16::from_le_bytes([bytes[cursor + 6], bytes[cursor + 7]]);
            let prompt_len = u32::from_le_bytes([
                bytes[cursor + 8],
                bytes[cursor + 9],
                bytes[cursor + 10],
                bytes[cursor + 11],
            ]) as usize;
            cursor = header_end;

            let prompt_end = cursor
                .checked_add(prompt_len)
                .ok_or(FormatError::LengthOverflow)?;
            if prompt_end > bytes.len() {
                return Err(FormatError::Truncated {
                    expected: prompt_end,
                    actual: bytes.len(),
                });
            }

            let prompt = std::str::from_utf8(&bytes[cursor..prompt_end])
                .map_err(|_| FormatError::InvalidUtf8 {
                    section: SectionKind::Shards,
                })?
                .to_owned();
            cursor = prompt_end;

            shards.push(ShardRecord {
                shard_id,
                token_count,
                flags,
                prompt,
            });
        }

        if cursor != bytes.len() {
            return Err(FormatError::TrailingBytes {
                section: SectionKind::Shards,
                extra: bytes.len() - cursor,
            });
        }

        Self::new(shards)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shard_table_round_trip_standard_and_minimal_guard() {
        let table = ShardTable::new(vec![
            ShardRecord::standard(
                10,
                42,
                "Extract order_id from user message and invoke lookup_order.",
            )
            .unwrap(),
            ShardRecord::minimal_guard(11, 12, "Confirm cancellation before proceeding.").unwrap(),
        ])
        .unwrap();

        let encoded = table.encode().unwrap();
        let decoded = ShardTable::decode(&encoded).unwrap();
        assert_eq!(decoded, table);
        assert_eq!(decoded.item_count().unwrap(), 2);
        assert!(!decoded.get(10).unwrap().is_minimal_guard());
        assert!(decoded.get(11).unwrap().is_minimal_guard());
        assert!(decoded.get(99).is_none());
    }

    #[test]
    fn shard_budget_and_flag_validation_enforced() {
        assert_eq!(
            ShardRecord::standard(1, 29, "Too short for standard shard."),
            Err(FormatError::ShardTokenBudgetOutOfRange {
                shard_id: 1,
                token_count: 29,
                min: MIN_SHARD_TOKENS,
                max: MAX_SHARD_TOKENS,
            })
        );
        assert_eq!(
            ShardRecord::standard(2, 81, "Too long for standard shard."),
            Err(FormatError::ShardTokenBudgetOutOfRange {
                shard_id: 2,
                token_count: 81,
                min: MIN_SHARD_TOKENS,
                max: MAX_SHARD_TOKENS,
            })
        );
        assert_eq!(
            ShardRecord::minimal_guard(3, 0, "Zero tokens not allowed."),
            Err(FormatError::ShardTokenBudgetOutOfRange {
                shard_id: 3,
                token_count: 0,
                min: 1,
                max: MAX_SHARD_TOKENS,
            })
        );
        assert_eq!(
            ShardRecord::standard(4, 40, "   "),
            Err(FormatError::EmptyShardPrompt { shard_id: 4 })
        );
    }

    #[test]
    fn shard_table_rejects_duplicate_ids_trailing_bytes_and_bad_utf8() {
        let dup = vec![
            ShardRecord::standard(7, 35, "First shard prompt.").unwrap(),
            ShardRecord::standard(7, 45, "Second shard prompt.").unwrap(),
        ];
        assert_eq!(ShardTable::new(dup), Err(FormatError::DuplicateShardId(7)));

        let table =
            ShardTable::new(vec![ShardRecord::standard(1, 30, "Valid shard.").unwrap()]).unwrap();
        let mut encoded = table.encode().unwrap();

        // Trailing bytes rejected.
        let mut with_extra = encoded.clone();
        with_extra.push(0xAA);
        assert_eq!(
            ShardTable::decode(&with_extra),
            Err(FormatError::TrailingBytes {
                section: SectionKind::Shards,
                extra: 1,
            })
        );

        // Unsupported flag bit rejected on decode.
        let mut bad_flags = encoded.clone();
        bad_flags[10..12].copy_from_slice(&0x0002u16.to_le_bytes());
        assert_eq!(
            ShardTable::decode(&bad_flags),
            Err(FormatError::InvalidShardFlags {
                shard_id: 1,
                flags: 0x0002,
            })
        );

        // Invalid UTF-8 rejected on decode.
        encoded[16] = 0xFF;
        assert_eq!(
            ShardTable::decode(&encoded),
            Err(FormatError::InvalidUtf8 {
                section: SectionKind::Shards,
            })
        );
    }
}
