use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};

const REPRO_CHECK_USAGE: &str = "\
USAGE:
    taut repro-check <BUNDLE_A.taut> <BUNDLE_B.taut> [OPTIONS]

OPTIONS:
    --json                     Emit deterministic JSON reproducibility report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct SectionMatch {
    name: &'static str,
    identical: bool,
    detail: String,
}

#[derive(Debug, Clone)]
struct ReproReport {
    bundle_a_bytes: usize,
    bundle_b_bytes: usize,
    bundle_a_hash: String,
    bundle_b_hash: String,
    byte_identical: bool,
    first_diff_offset: Option<usize>,
    sections: Vec<SectionMatch>,
    passed: bool,
}

/// Executes `taut repro-check <BUNDLE_A.taut> <BUNDLE_B.taut> [OPTIONS]`.
pub fn cmd_repro_check(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(REPRO_CHECK_USAGE.to_string());
    }

    let mut paths: Vec<PathBuf> = Vec::new();
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut repro-check'"));
            }
            pos => paths.push(PathBuf::from(pos)),
        }
    }

    if paths.len() != 2 {
        return Err(
            "taut repro-check requires exactly two bundle paths: <BUNDLE_A.taut> <BUNDLE_B.taut>"
                .to_string(),
        );
    }

    let raw_a = fs::read(&paths[0])
        .map_err(|err| format!("failed to read '{}': {err}", paths[0].display()))?;
    let raw_b = fs::read(&paths[1])
        .map_err(|err| format!("failed to read '{}': {err}", paths[1].display()))?;

    let bundle_a = TautBundle::decode(&raw_a)
        .map_err(|err| format!("invalid bundle '{}': {err}", paths[0].display()))?;
    let bundle_b = TautBundle::decode(&raw_b)
        .map_err(|err| format!("invalid bundle '{}': {err}", paths[1].display()))?;

    let report = compare_reproducibility(&raw_a, &raw_b, &bundle_a, &bundle_b);
    let rendered = if json {
        render_json(&report)
    } else {
        render_text(&report)
    };

    if report.passed {
        Ok(rendered)
    } else {
        Err(rendered)
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn first_diff_offset(a: &[u8], b: &[u8]) -> Option<usize> {
    let common = a.len().min(b.len());
    for idx in 0..common {
        if a[idx] != b[idx] {
            return Some(idx);
        }
    }
    if a.len() != b.len() {
        Some(common)
    } else {
        None
    }
}

fn compare_reproducibility(
    raw_a: &[u8],
    raw_b: &[u8],
    a: &TautBundle,
    b: &TautBundle,
) -> ReproReport {
    let hash_a = format!("{:016x}", fnv1a_64(raw_a));
    let hash_b = format!("{:016x}", fnv1a_64(raw_b));
    let diff_offset = first_diff_offset(raw_a, raw_b);
    let byte_identical = diff_offset.is_none();

    let meta_eq = a.metadata() == b.metadata();
    let shards_eq = a.shards().shards() == b.shards().shards();
    let tools_eq = a.tools().tools() == b.tools().tools();
    let graph_eq = a.graph().nodes() == b.graph().nodes();
    let vectors_eq = a.vectors().entries() == b.vectors().entries();

    let sections = vec![
        SectionMatch {
            name: "metadata",
            identical: meta_eq,
            detail: format!(
                "{}@{} vs {}@{}",
                a.metadata().bundle_name,
                a.metadata().bundle_version,
                b.metadata().bundle_name,
                b.metadata().bundle_version
            ),
        },
        SectionMatch {
            name: "shards",
            identical: shards_eq,
            detail: format!(
                "{} vs {} shards",
                a.shards().shards().len(),
                b.shards().shards().len()
            ),
        },
        SectionMatch {
            name: "tools",
            identical: tools_eq,
            detail: format!(
                "{} vs {} tools",
                a.tools().tools().len(),
                b.tools().tools().len()
            ),
        },
        SectionMatch {
            name: "graph",
            identical: graph_eq,
            detail: format!(
                "{} vs {} nodes",
                a.graph().nodes().len(),
                b.graph().nodes().len()
            ),
        },
        SectionMatch {
            name: "vectors",
            identical: vectors_eq,
            detail: format!(
                "{} vs {} vectors",
                a.vectors().entries().len(),
                b.vectors().entries().len()
            ),
        },
    ];

    let passed = byte_identical && sections.iter().all(|s| s.identical);
    ReproReport {
        bundle_a_bytes: raw_a.len(),
        bundle_b_bytes: raw_b.len(),
        bundle_a_hash: hash_a,
        bundle_b_hash: hash_b,
        byte_identical,
        first_diff_offset: diff_offset,
        sections,
        passed,
    }
}

fn render_text(r: &ReproReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed {
        "REPRODUCIBLE"
    } else {
        "DIVERGENT"
    };
    let _ = writeln!(
        out,
        "taut repro-check: bytes={} vs {} | hash={} vs {} | verdict={}",
        r.bundle_a_bytes, r.bundle_b_bytes, r.bundle_a_hash, r.bundle_b_hash, verdict
    );
    if let Some(off) = r.first_diff_offset {
        let _ = writeln!(out, "  first_diff_offset: byte {off}");
    }
    for s in &r.sections {
        let tag = if s.identical { "MATCH" } else { "DIFF" };
        let _ = writeln!(out, "  [{tag}] {}: {}", s.name, s.detail);
    }
    out.trim_end().to_string()
}

fn render_json(r: &ReproReport) -> String {
    let mut out = String::new();
    let diff_json = r
        .first_diff_offset
        .map(|o| o.to_string())
        .unwrap_or_else(|| "null".to_string());
    let _ = write!(
        out,
        "{{\"bundle_a_bytes\":{},\"bundle_b_bytes\":{},\"bundle_a_hash\":{},\"bundle_b_hash\":{},\"byte_identical\":{},\"first_diff_offset\":{},\"idle_context_tokens\":{},\"passed\":{},\"sections\":[",
        r.bundle_a_bytes,
        r.bundle_b_bytes,
        json_str(&r.bundle_a_hash),
        json_str(&r.bundle_b_hash),
        r.byte_identical,
        diff_json,
        IDLE_CONTEXT_TOKENS,
        r.passed
    );
    for (idx, s) in r.sections.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"name\":{},\"identical\":{},\"detail\":{}}}",
            json_str(s.name),
            s.identical,
            json_str(&s.detail)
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
    fn first_diff_offset_detects_matching_and_diverging_slices() {
        assert_eq!(first_diff_offset(b"taut", b"taut"), None);
        assert_eq!(first_diff_offset(b"taut", b"taXt"), Some(2));
        assert_eq!(first_diff_offset(b"taut", b"taut!"), Some(4));
    }
}
