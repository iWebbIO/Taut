use std::collections::BTreeSet;

use crate::{FormatError, SectionKind};

/// Bundle-level provenance and version metadata stored in Section 1 (`Metadata`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleMetadata {
    pub bundle_name: String,
    pub bundle_version: String,
    pub compiler_version: String,
    /// UNIX epoch timestamp in seconds (`0` indicates a deterministic/reproducible build).
    pub compiled_at_epoch_secs: u64,
    pub skill_names: Vec<String>,
}

impl BundleMetadata {
    /// Creates and validates bundle metadata.
    pub fn new(
        bundle_name: impl Into<String>,
        bundle_version: impl Into<String>,
        compiler_version: impl Into<String>,
        compiled_at_epoch_secs: u64,
        skill_names: Vec<String>,
    ) -> Result<Self, FormatError> {
        let meta = Self {
            bundle_name: bundle_name.into(),
            bundle_version: bundle_version.into(),
            compiler_version: compiler_version.into(),
            compiled_at_epoch_secs,
            skill_names,
        };
        meta.validate()?;
        Ok(meta)
    }

    /// Validates that all identifiers are non-empty, whitespace-free, and skill names are unique.
    pub fn validate(&self) -> Result<(), FormatError> {
        validate_ident("bundle_name", &self.bundle_name)?;
        validate_ident("bundle_version", &self.bundle_version)?;
        validate_ident("compiler_version", &self.compiler_version)?;

        let mut seen = BTreeSet::new();
        for skill in &self.skill_names {
            validate_ident("skill_names", skill)?;
            if !seen.insert(skill.as_str()) {
                return Err(FormatError::DuplicateSkillName(skill.clone()));
            }
        }
        Ok(())
    }

    /// Returns the number of merged source skills for section directory metadata.
    pub fn item_count(&self) -> Result<u32, FormatError> {
        u32::try_from(self.skill_names.len()).map_err(|_| FormatError::LengthOverflow)
    }

    /// Encodes `BundleMetadata` into its canonical little-endian binary payload.
    pub fn encode(&self) -> Result<Vec<u8>, FormatError> {
        self.validate()?;
        let skill_count =
            u16::try_from(self.skill_names.len()).map_err(|_| FormatError::LengthOverflow)?;
        let mut out = Vec::new();
        encode_str_u16(&mut out, &self.bundle_name)?;
        encode_str_u16(&mut out, &self.bundle_version)?;
        encode_str_u16(&mut out, &self.compiler_version)?;
        out.extend_from_slice(&self.compiled_at_epoch_secs.to_le_bytes());
        out.extend_from_slice(&skill_count.to_le_bytes());
        for skill in &self.skill_names {
            encode_str_u16(&mut out, skill)?;
        }
        Ok(out)
    }

    /// Decodes and validates `BundleMetadata` from a `Metadata` section payload.
    pub fn decode(bytes: &[u8]) -> Result<Self, FormatError> {
        let mut pos = 0usize;
        let bundle_name = read_str_u16(bytes, &mut pos)?;
        let bundle_version = read_str_u16(bytes, &mut pos)?;
        let compiler_version = read_str_u16(bytes, &mut pos)?;

        let ts_end = pos.checked_add(8).ok_or(FormatError::LengthOverflow)?;
        if ts_end > bytes.len() {
            return Err(FormatError::Truncated {
                expected: ts_end,
                actual: bytes.len(),
            });
        }
        let compiled_at_epoch_secs = u64::from_le_bytes([
            bytes[pos],
            bytes[pos + 1],
            bytes[pos + 2],
            bytes[pos + 3],
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]);
        pos = ts_end;

        let count_end = pos.checked_add(2).ok_or(FormatError::LengthOverflow)?;
        if count_end > bytes.len() {
            return Err(FormatError::Truncated {
                expected: count_end,
                actual: bytes.len(),
            });
        }
        let skill_count = usize::from(u16::from_le_bytes([bytes[pos], bytes[pos + 1]]));
        pos = count_end;

        let mut skill_names = Vec::with_capacity(skill_count.min(256));
        for _ in 0..skill_count {
            skill_names.push(read_str_u16(bytes, &mut pos)?);
        }

        if pos != bytes.len() {
            return Err(FormatError::TrailingBytes {
                section: SectionKind::Metadata,
                extra: bytes.len() - pos,
            });
        }

        Self::new(
            bundle_name,
            bundle_version,
            compiler_version,
            compiled_at_epoch_secs,
            skill_names,
        )
    }
}

fn validate_ident(field: &'static str, value: &str) -> Result<(), FormatError> {
    if value.is_empty() || value.chars().any(char::is_whitespace) {
        return Err(FormatError::InvalidMetadataField { field });
    }
    Ok(())
}

fn encode_str_u16(out: &mut Vec<u8>, s: &str) -> Result<(), FormatError> {
    let len = u16::try_from(s.len()).map_err(|_| FormatError::LengthOverflow)?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(s.as_bytes());
    Ok(())
}

fn read_str_u16(bytes: &[u8], pos: &mut usize) -> Result<String, FormatError> {
    let len_end = pos.checked_add(2).ok_or(FormatError::LengthOverflow)?;
    if len_end > bytes.len() {
        return Err(FormatError::Truncated {
            expected: len_end,
            actual: bytes.len(),
        });
    }
    let len = usize::from(u16::from_le_bytes([bytes[*pos], bytes[*pos + 1]]));
    *pos = len_end;

    let str_end = pos.checked_add(len).ok_or(FormatError::LengthOverflow)?;
    if str_end > bytes.len() {
        return Err(FormatError::Truncated {
            expected: str_end,
            actual: bytes.len(),
        });
    }
    let s = std::str::from_utf8(&bytes[*pos..str_end])
        .map_err(|_| FormatError::InvalidUtf8 {
            section: SectionKind::Metadata,
        })?
        .to_owned();
    *pos = str_end;
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_round_trip() {
        let meta = BundleMetadata::new(
            "core-ops",
            "1.0.0",
            "tautc/0.1.0",
            0,
            vec!["github.pr".to_owned(), "billing.refund".to_owned()],
        )
        .unwrap();
        let encoded = meta.encode().unwrap();
        let decoded = BundleMetadata::decode(&encoded).unwrap();
        assert_eq!(decoded, meta);
        assert_eq!(decoded.item_count().unwrap(), 2);
    }

    #[test]
    fn metadata_rejects_empty_whitespace_duplicate_and_trailing() {
        assert_eq!(
            BundleMetadata::new("bad name", "1.0.0", "tautc/0.1.0", 0, vec![]),
            Err(FormatError::InvalidMetadataField {
                field: "bundle_name"
            })
        );
        assert_eq!(
            BundleMetadata::new(
                "ops",
                "1.0.0",
                "tautc/0.1.0",
                0,
                vec!["dup".to_owned(), "dup".to_owned()]
            ),
            Err(FormatError::DuplicateSkillName("dup".to_owned()))
        );

        let mut encoded = BundleMetadata::new("ops", "1.0.0", "tautc/0.1.0", 42, vec![])
            .unwrap()
            .encode()
            .unwrap();
        encoded.push(0x99);
        assert_eq!(
            BundleMetadata::decode(&encoded),
            Err(FormatError::TrailingBytes {
                section: SectionKind::Metadata,
                extra: 1,
            })
        );
    }
}
