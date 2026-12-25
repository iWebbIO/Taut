use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};

const STATS_USAGE: &str = "\
USAGE:
    taut stats <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --json                     Emit deterministic JSON bundle telemetry summary
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct BundleStats {
    bundle_name: String,
    bundle_version: String,
    bundle_bytes: usize,
    skill_count: usize,
    node_count: usize,
    edge_count: usize,
    shard_count: usize,
    tool_count: usize,
    vector_count: usize,
    total_shard_tokens: u64,
    max_shard_tokens: u16,
    avg_tools_per_node: f64,
}

/// Executes `taut stats <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_stats(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(STATS_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut stats'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut stats'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
    }

    let path = bundle_path.ok_or_else(|| "taut stats requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let stats = compute_stats(&bundle, raw.len());
    Ok(if json {
        render_json(&stats)
    } else {
        render_text(&stats)
    })
}

fn compute_stats(bundle: &TautBundle, bundle_bytes: usize) -> BundleStats {
    let nodes = bundle.graph().nodes();
    let edge_count: usize = nodes.iter().map(|n| n.transitions.len()).sum();
    let attached_tools: usize = nodes.iter().map(|n| n.tool_ids.len()).sum();
    let avg_tools_per_node = if nodes.is_empty() {
        0.0
    } else {
        (attached_tools as f64) / (nodes.len() as f64)
    };

    let mut total_shard_tokens = 0u64;
    let mut max_shard_tokens = 0u16;
    for s in bundle.shards().shards() {
        total_shard_tokens += u64::from(s.token_count);
        if s.token_count > max_shard_tokens {
            max_shard_tokens = s.token_count;
        }
    }

    BundleStats {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        bundle_bytes,
        skill_count: bundle.metadata().skill_names.len(),
        node_count: nodes.len(),
        edge_count,
        shard_count: bundle.shards().shards().len(),
        tool_count: bundle.tools().tools().len(),
        vector_count: bundle.vectors().entries().len(),
        total_shard_tokens,
        max_shard_tokens,
        avg_tools_per_node,
    }
}

fn render_text(s: &BundleStats) -> String {
    format!(
        "taut stats: {} v{} | bytes={} | skills={} | nodes={} | edges={} | shards={} | tools={} (avg={:.2}/node) | vectors={} | tokens={} (max={}) | idle_tokens={}",
        s.bundle_name,
        s.bundle_version,
        s.bundle_bytes,
        s.skill_count,
        s.node_count,
        s.edge_count,
        s.shard_count,
        s.tool_count,
        s.avg_tools_per_node,
        s.vector_count,
        s.total_shard_tokens,
        s.max_shard_tokens,
        IDLE_CONTEXT_TOKENS
    )
}

fn render_json(s: &BundleStats) -> String {
    format!(
        "{{\"bundle_name\":{},\"bundle_version\":{},\"bundle_bytes\":{},\"skill_count\":{},\"node_count\":{},\"edge_count\":{},\"shard_count\":{},\"tool_count\":{},\"vector_count\":{},\"total_shard_tokens\":{},\"max_shard_tokens\":{},\"avg_tools_per_node\":{:.4},\"idle_context_tokens\":{}}}",
        json_str(&s.bundle_name),
        json_str(&s.bundle_version),
        s.bundle_bytes,
        s.skill_count,
        s.node_count,
        s.edge_count,
        s.shard_count,
        s.tool_count,
        s.vector_count,
        s.total_shard_tokens,
        s.max_shard_tokens,
        s.avg_tools_per_node,
        IDLE_CONTEXT_TOKENS
    )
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
    fn json_str_escapes_quotes() {
        assert_eq!(json_str("a\"b"), "\"a\\\"b\"");
    }
}
