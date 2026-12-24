use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};

const SHARD_DEDUP_USAGE: &str = "\
USAGE:
    taut shard-dedup <BUNDLE.taut>... [OPTIONS]

OPTIONS:
    --min-bytes <N>            Minimum shard payload bytes to include (default: 1)
    --json                     Emit deterministic JSON deduplication report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct DuplicateGroup {
    hash_hex: String,
    bytes: usize,
    occurrences: usize,
    savings_bytes: usize,
    locations: Vec<String>,
}

#[derive(Debug, Clone)]
struct ShardDedupReport {
    bundle_count: usize,
    total_shards: usize,
    unique_shards: usize,
    duplicate_groups: usize,
    total_prompt_bytes: usize,
    dedup_savings_bytes: usize,
    savings_pct: f64,
    groups: Vec<DuplicateGroup>,
}

/// Executes `taut shard-dedup <BUNDLE.taut>... [OPTIONS]`.
pub fn cmd_shard_dedup(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(SHARD_DEDUP_USAGE.to_string());
    }

    let mut bundle_paths: Vec<PathBuf> = Vec::new();
    let mut min_bytes: usize = 1;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--min-bytes" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --min-bytes".to_string())?;
                min_bytes = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --min-bytes '{val}'"))?;
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut shard-dedup'"));
            }
            pos => bundle_paths.push(PathBuf::from(pos)),
        }
        i += 1;
    }

    if bundle_paths.is_empty() {
        return Err("taut shard-dedup requires at least one <BUNDLE.taut> path".to_string());
    }

    // Group by (hash, exact payload) to avoid hash collision ambiguity
    let mut grouped: BTreeMap<(u64, String), Vec<String>> = BTreeMap::new();
    let mut total_shards = 0usize;
    let mut total_prompt_bytes = 0usize;

    for path in &bundle_paths {
        let raw =
            fs::read(path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
        let bundle = TautBundle::decode(&raw)
            .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;
        let label = format!(
            "{}@{}",
            bundle.metadata().bundle_name,
            bundle.metadata().bundle_version
        );
        for s in bundle.shards().shards() {
            if s.prompt.len() < min_bytes {
                continue;
            }
            total_shards += 1;
            total_prompt_bytes += s.prompt.len();
            let h = fnv1a_64(s.prompt.as_bytes());
            grouped
                .entry((h, s.prompt.clone()))
                .or_default()
                .push(format!("{label}:shard_{}", s.shard_id));
        }
    }

    let unique_shards = grouped.len();
    let mut groups = Vec::new();
    let mut dedup_savings_bytes = 0usize;

    for ((h, payload), locations) in grouped {
        if locations.len() > 1 {
            let bytes = payload.len();
            let savings_bytes = bytes * (locations.len() - 1);
            dedup_savings_bytes += savings_bytes;
            groups.push(DuplicateGroup {
                hash_hex: format!("{h:016x}"),
                bytes,
                occurrences: locations.len(),
                savings_bytes,
                locations,
            });
        }
    }

    let savings_pct = if total_prompt_bytes == 0 {
        0.0
    } else {
        (dedup_savings_bytes as f64 / total_prompt_bytes as f64) * 100.0
    };

    let report = ShardDedupReport {
        bundle_count: bundle_paths.len(),
        total_shards,
        unique_shards,
        duplicate_groups: groups.len(),
        total_prompt_bytes,
        dedup_savings_bytes,
        savings_pct,
        groups,
    };

    if json {
        Ok(render_json(&report))
    } else {
        Ok(render_text(&report))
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

fn render_text(r: &ShardDedupReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "taut shard-dedup: bundles={} | shards={} (unique={}) | dup_groups={} | prompt_bytes={} | savings={} B ({:.1}%)",
        r.bundle_count,
        r.total_shards,
        r.unique_shards,
        r.duplicate_groups,
        r.total_prompt_bytes,
        r.dedup_savings_bytes,
        r.savings_pct
    );
    if r.groups.is_empty() {
        out.push_str("  no duplicate prompt shard payloads detected");
    } else {
        for g in &r.groups {
            let _ = writeln!(
                out,
                "  [{}] {}x ({} B each, saves {} B): {}",
                g.hash_hex,
                g.occurrences,
                g.bytes,
                g.savings_bytes,
                g.locations.join(", ")
            );
        }
    }
    out.trim_end().to_string()
}

fn render_json(r: &ShardDedupReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_count\":{},\"total_shards\":{},\"unique_shards\":{},\"duplicate_groups\":{},\"total_prompt_bytes\":{},\"dedup_savings_bytes\":{},\"savings_pct\":{:.2},\"idle_context_tokens\":{},\"groups\":[",
        r.bundle_count,
        r.total_shards,
        r.unique_shards,
        r.duplicate_groups,
        r.total_prompt_bytes,
        r.dedup_savings_bytes,
        r.savings_pct,
        IDLE_CONTEXT_TOKENS,
    );
    for (idx, g) in r.groups.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"hash\":{},\"bytes\":{},\"occurrences\":{},\"savings_bytes\":{},\"locations\":[",
            json_str(&g.hash_hex),
            g.bytes,
            g.occurrences,
            g.savings_bytes,
        );
        for (lidx, loc) in g.locations.iter().enumerate() {
            if lidx > 0 {
                out.push(',');
            }
            out.push_str(&json_str(loc));
        }
        out.push_str("]}");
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
    fn fnv1a_64_is_deterministic() {
        assert_eq!(fnv1a_64(b"taut-shard"), fnv1a_64(b"taut-shard"));
        assert_ne!(fnv1a_64(b"taut-shard-a"), fnv1a_64(b"taut-shard-b"));
    }
}
