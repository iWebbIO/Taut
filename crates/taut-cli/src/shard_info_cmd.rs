use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};

const SHARD_INFO_USAGE: &str = "\
USAGE:
    taut shard-info <BUNDLE.taut> --shard <ID> [OPTIONS]

OPTIONS:
    --shard <ID>               Prompt shard ID to inspect
    --json                     Emit deterministic JSON single-shard report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct ShardInfoReport {
    bundle_name: String,
    bundle_version: String,
    shard_id: u32,
    token_count: u16,
    utf8_bytes: usize,
    flags: u16,
    prompt: String,
    referencing_nodes: Vec<u32>,
}

/// Executes `taut shard-info <BUNDLE.taut> --shard <ID> [OPTIONS]`.
pub fn cmd_shard_info(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(SHARD_INFO_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut shard_id: Option<u32> = None;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--shard" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --shard".to_string())?;
                let parsed = val
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --shard '{val}'"))?;
                shard_id = Some(parsed);
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut shard-info'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut shard-info'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path =
        bundle_path.ok_or_else(|| "taut shard-info requires a <BUNDLE.taut> path".to_string())?;
    let target_id = shard_id.ok_or_else(|| "taut shard-info requires --shard <ID>".to_string())?;

    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_shard_info(&bundle, target_id)?;
    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn build_shard_info(bundle: &TautBundle, target_id: u32) -> Result<ShardInfoReport, String> {
    let shard = bundle
        .shards()
        .shards()
        .iter()
        .find(|s| s.shard_id == target_id)
        .ok_or_else(|| format!("shard {target_id} not found in bundle"))?;

    let mut referencing_nodes: Vec<u32> = bundle
        .graph()
        .nodes()
        .iter()
        .filter(|n| n.shard_id == shard.shard_id)
        .map(|n| n.node_id)
        .collect();
    referencing_nodes.sort_unstable();
    referencing_nodes.dedup();

    Ok(ShardInfoReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        shard_id: shard.shard_id,
        token_count: shard.token_count,
        utf8_bytes: shard.prompt.len(),
        flags: shard.flags,
        prompt: shard.prompt.clone(),
        referencing_nodes,
    })
}

fn render_text(r: &ShardInfoReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "taut shard-info: {} v{} | shard={} | tokens={} | bytes={} | flags={} | nodes={:?} | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.shard_id,
        r.token_count,
        r.utf8_bytes,
        r.flags,
        r.referencing_nodes,
        IDLE_CONTEXT_TOKENS
    );
    let _ = writeln!(out, "  prompt: {}", r.prompt);
    out.trim_end().to_string()
}

fn render_json(r: &ShardInfoReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"shard_id\":{},\"token_count\":{},\"utf8_bytes\":{},\"flags\":{},\"prompt\":{},\"idle_context_tokens\":{},\"referencing_nodes\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.shard_id,
        r.token_count,
        r.utf8_bytes,
        r.flags,
        json_str(&r.prompt),
        IDLE_CONTEXT_TOKENS
    );
    for (idx, nid) in r.referencing_nodes.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{nid}");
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
    fn json_str_escapes_newlines() {
        assert_eq!(json_str("a\nb"), "\"a\\nb\"");
    }
}
