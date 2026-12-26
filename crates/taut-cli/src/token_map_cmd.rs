use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};

const TOKEN_MAP_USAGE: &str = "\
USAGE:
    taut token-map <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --max-turn-tokens <N>      Fail if any node exceeds N active turn tokens (shard + tool schemas)
    --json                     Emit deterministic JSON per-node token budget map
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct NodeTokenRow {
    node_id: u32,
    shard_id: u32,
    shard_tokens: u32,
    tool_count: usize,
    tool_schema_tokens: u32,
    total_turn_tokens: u32,
    exceeds_cap: bool,
}

#[derive(Debug, Clone)]
struct TokenMapReport {
    bundle_name: String,
    bundle_version: String,
    node_count: usize,
    worst_case_turn_tokens: u32,
    worst_case_node_id: Option<u32>,
    max_turn_tokens_cap: Option<u32>,
    violations: usize,
    passed: bool,
    nodes: Vec<NodeTokenRow>,
}

/// Executes `taut token-map <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_token_map(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(TOKEN_MAP_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut max_turn_tokens: Option<u32> = None;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--max-turn-tokens" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-turn-tokens".to_string())?;
                let parsed = val
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --max-turn-tokens '{val}'"))?;
                max_turn_tokens = Some(parsed);
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut token-map'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut token-map'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path =
        bundle_path.ok_or_else(|| "taut token-map requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_token_map(&bundle, max_turn_tokens);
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

fn estimate_bytes_as_tokens(bytes: usize) -> u32 {
    bytes.div_ceil(4) as u32
}

fn build_token_map(bundle: &TautBundle, cap: Option<u32>) -> TokenMapReport {
    let shard_tokens_by_id: BTreeMap<u32, u32> = bundle
        .shards()
        .shards()
        .iter()
        .map(|s| (s.shard_id, u32::from(s.token_count)))
        .collect();

    let tool_tokens_by_id: BTreeMap<u32, u32> = bundle
        .tools()
        .tools()
        .iter()
        .map(|t| {
            let bytes = t.name.len() + t.compact_schema.len();
            (t.tool_id, estimate_bytes_as_tokens(bytes))
        })
        .collect();

    let mut nodes = Vec::new();
    let mut worst_case_turn_tokens = 0u32;
    let mut worst_case_node_id: Option<u32> = None;
    let mut violations = 0usize;

    for node in bundle.graph().nodes() {
        let shard_tokens = *shard_tokens_by_id.get(&node.shard_id).unwrap_or(&0);
        let mut tool_schema_tokens = 0u32;
        for tid in &node.tool_ids {
            tool_schema_tokens =
                tool_schema_tokens.saturating_add(*tool_tokens_by_id.get(tid).unwrap_or(&0));
        }
        let total_turn_tokens = shard_tokens.saturating_add(tool_schema_tokens);
        let exceeds_cap = cap.is_some_and(|limit| total_turn_tokens > limit);
        if exceeds_cap {
            violations += 1;
        }
        if total_turn_tokens >= worst_case_turn_tokens {
            worst_case_turn_tokens = total_turn_tokens;
            worst_case_node_id = Some(node.node_id);
        }
        nodes.push(NodeTokenRow {
            node_id: node.node_id,
            shard_id: node.shard_id,
            shard_tokens,
            tool_count: node.tool_ids.len(),
            tool_schema_tokens,
            total_turn_tokens,
            exceeds_cap,
        });
    }

    TokenMapReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        node_count: nodes.len(),
        worst_case_turn_tokens,
        worst_case_node_id,
        max_turn_tokens_cap: cap,
        violations,
        passed: violations == 0,
        nodes,
    }
}

fn render_text(r: &TokenMapReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let cap_str = r
        .max_turn_tokens_cap
        .map(|c| c.to_string())
        .unwrap_or_else(|| "none".to_string());
    let _ = writeln!(
        out,
        "taut token-map: {} v{} | nodes={} | idle_tokens={} | worst_turn_tokens={} | cap={} | violations={} | verdict={}",
        r.bundle_name,
        r.bundle_version,
        r.node_count,
        IDLE_CONTEXT_TOKENS,
        r.worst_case_turn_tokens,
        cap_str,
        r.violations,
        verdict
    );
    for n in &r.nodes {
        let mark = if n.exceeds_cap { "OVER" } else { "OK" };
        let _ = writeln!(
            out,
            "  [{mark}] node_{} (shard_{}): shard={} tok + tools({})={} tok = {} tok/turn",
            n.node_id,
            n.shard_id,
            n.shard_tokens,
            n.tool_count,
            n.tool_schema_tokens,
            n.total_turn_tokens
        );
    }
    out.trim_end().to_string()
}

fn render_json(r: &TokenMapReport) -> String {
    let mut out = String::new();
    let worst_node = r
        .worst_case_node_id
        .map(|id| id.to_string())
        .unwrap_or_else(|| "null".to_string());
    let cap_json = r
        .max_turn_tokens_cap
        .map(|c| c.to_string())
        .unwrap_or_else(|| "null".to_string());
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"node_count\":{},\"idle_context_tokens\":{},\"worst_case_turn_tokens\":{},\"worst_case_node_id\":{},\"max_turn_tokens_cap\":{},\"violations\":{},\"passed\":{},\"nodes\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.node_count,
        IDLE_CONTEXT_TOKENS,
        r.worst_case_turn_tokens,
        worst_node,
        cap_json,
        r.violations,
        r.passed,
    );
    for (idx, n) in r.nodes.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"node_id\":{},\"shard_id\":{},\"shard_tokens\":{},\"tool_count\":{},\"tool_schema_tokens\":{},\"total_turn_tokens\":{},\"exceeds_cap\":{}}}",
            n.node_id,
            n.shard_id,
            n.shard_tokens,
            n.tool_count,
            n.tool_schema_tokens,
            n.total_turn_tokens,
            n.exceeds_cap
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
    fn estimate_bytes_as_tokens_rounds_up() {
        assert_eq!(estimate_bytes_as_tokens(0), 0);
        assert_eq!(estimate_bytes_as_tokens(1), 1);
        assert_eq!(estimate_bytes_as_tokens(4), 1);
        assert_eq!(estimate_bytes_as_tokens(5), 2);
    }
}
