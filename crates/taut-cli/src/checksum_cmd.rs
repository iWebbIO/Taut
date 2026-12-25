use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{crc32, BundleContainer, SectionKind, TautBundle, IDLE_CONTEXT_TOKENS};

const CHECKSUM_USAGE: &str = "\
USAGE:
    taut checksum <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --verify <HEX>             Assert whole-file CRC32 or FNV-1a 64-bit digest matches HEX
    --json                     Emit deterministic JSON checksum report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct SectionChecksum {
    kind: &'static str,
    crc32_hex: String,
    length: u32,
}

#[derive(Debug, Clone)]
struct ChecksumReport {
    bundle_name: String,
    bundle_version: String,
    file_bytes: usize,
    file_crc32: String,
    fnv1a_64: String,
    sections: Vec<SectionChecksum>,
    verified: Option<bool>,
}

/// Executes `taut checksum <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_checksum(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(CHECKSUM_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut expected_hex: Option<String> = None;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--verify" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --verify".to_string())?;
                expected_hex = Some(normalize_hex(val));
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut checksum'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut checksum'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path =
        bundle_path.ok_or_else(|| "taut checksum requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let container = BundleContainer::parse(&raw)
        .map_err(|err| format!("invalid container '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let file_crc32 = format!("{:08x}", crc32(&raw));
    let fnv1a_64 = format!("{:016x}", fnv1a_64_hash(&raw));

    let sections = container
        .entries()
        .iter()
        .map(|entry| SectionChecksum {
            kind: section_label(entry.kind),
            crc32_hex: format!("{:08x}", entry.crc32),
            length: entry.length,
        })
        .collect();

    let verified = expected_hex
        .as_ref()
        .map(|exp| exp == &file_crc32 || exp == &fnv1a_64);

    let report = ChecksumReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        file_bytes: raw.len(),
        file_crc32: file_crc32.clone(),
        fnv1a_64: fnv1a_64.clone(),
        sections,
        verified,
    };

    if verified == Some(false) {
        let exp = expected_hex.as_deref().unwrap_or("");
        return Err(format!(
            "checksum mismatch: expected '{exp}', got crc32='{file_crc32}' fnv1a64='{fnv1a_64}'"
        ));
    }

    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn normalize_hex(s: &str) -> String {
    s.trim()
        .trim_start_matches("0x")
        .trim_start_matches("0X")
        .to_ascii_lowercase()
}

fn fnv1a_64_hash(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn section_label(kind: SectionKind) -> &'static str {
    match kind {
        SectionKind::Metadata => "metadata",
        SectionKind::Shards => "shards",
        SectionKind::Tools => "tools",
        SectionKind::Vectors => "vectors",
        SectionKind::Graph => "graph",
    }
}

fn render_text(r: &ChecksumReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "taut checksum: {} v{} | bytes={} | crc32={} | fnv1a64={} | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.file_bytes,
        r.file_crc32,
        r.fnv1a_64,
        IDLE_CONTEXT_TOKENS
    );
    for s in &r.sections {
        let _ = writeln!(
            out,
            "  - {:<14} crc32={} len={}",
            s.kind, s.crc32_hex, s.length
        );
    }
    out.trim_end().to_string()
}

fn render_json(r: &ChecksumReport) -> String {
    let mut out = String::new();
    let verified_json = match r.verified {
        Some(true) => "true",
        Some(false) => "false",
        None => "null",
    };
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"file_bytes\":{},\"file_crc32\":{},\"fnv1a_64\":{},\"verified\":{},\"idle_context_tokens\":{},\"sections\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.file_bytes,
        json_str(&r.file_crc32),
        json_str(&r.fnv1a_64),
        verified_json,
        IDLE_CONTEXT_TOKENS
    );
    for (idx, s) in r.sections.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"kind\":{},\"crc32\":{},\"length\":{}}}",
            json_str(s.kind),
            json_str(&s.crc32_hex),
            s.length
        );
    }
    out.push_str("]}");
    out
}

fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv1a_empty_is_offset_basis() {
        assert_eq!(fnv1a_64_hash(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(normalize_hex("0xABCD"), "abcd");
    }
}
