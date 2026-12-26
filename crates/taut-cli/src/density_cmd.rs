use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS};

const DENSITY_USAGE: &str = "\
USAGE:
    taut density <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --json                     Emit deterministic JSON graph density & sparsity report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct DensityReport {
    bundle_name: String,
    bundle_version: String,
    total_nodes: usize,
    node_edges: usize,
    terminal_edges: usize,
    escape_edges: usize,
    total_edges: usize,
    density_ratio: f64,
    avg_branching_factor: f64,
    isolated_node_count: usize,
}

/// Executes `taut density <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_density(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(DENSITY_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut density'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut density'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
    }

    let path =
        bundle_path.ok_or_else(|| "taut density requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_density_report(&bundle);
    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn build_density_report(bundle: &TautBundle) -> DensityReport {
    let nodes = bundle.graph().nodes();
    let mut in_deg: BTreeMap<u32, usize> = nodes.iter().map(|n| (n.node_id, 0usize)).collect();
    let mut out_deg: BTreeMap<u32, usize> = BTreeMap::new();

    let mut node_edges = 0usize;
    let mut terminal_edges = 0usize;
    let mut escape_edges = 0usize;

    for node in nodes {
        out_deg.insert(node.node_id, node.transitions.len());
        for tr in &node.transitions {
            match tr.target {
                TransitionTarget::Node(target_id) => {
                    node_edges += 1;
                    if let Some(cnt) = in_deg.get_mut(&target_id) {
                        *cnt += 1;
                    }
                }
                TransitionTarget::Terminal => terminal_edges += 1,
                TransitionTarget::EscapeHatch => escape_edges += 1,
            }
        }
    }

    let total_nodes = nodes.len();
    let total_edges = node_edges + terminal_edges + escape_edges;
    let density_ratio = if total_nodes > 1 {
        let denom = (total_nodes * (total_nodes - 1)) as f64;
        node_edges as f64 / denom
    } else {
        0.0
    };
    let avg_branching_factor = if total_nodes > 0 {
        total_edges as f64 / total_nodes as f64
    } else {
        0.0
    };
    let isolated_node_count = nodes
        .iter()
        .filter(|n| {
            in_deg.get(&n.node_id).copied().unwrap_or(0) == 0
                && out_deg.get(&n.node_id).copied().unwrap_or(0) == 0
        })
        .count();

    DensityReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_nodes,
        node_edges,
        terminal_edges,
        escape_edges,
        total_edges,
        density_ratio,
        avg_branching_factor,
        isolated_node_count,
    }
}

fn render_text(r: &DensityReport) -> String {
    format!(
        "taut density: {} v{} | nodes={} | node_edges={} | terminal_edges={} | escape_edges={} | total_edges={} | density={:.4} | avg_branching={:.4} | isolated={} | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.total_nodes,
        r.node_edges,
        r.terminal_edges,
        r.escape_edges,
        r.total_edges,
        r.density_ratio,
        r.avg_branching_factor,
        r.isolated_node_count,
        IDLE_CONTEXT_TOKENS
    )
}

fn render_json(r: &DensityReport) -> String {
    format!(
        "{{\"bundle_name\":{},\"bundle_version\":{},\"total_nodes\":{},\"node_edges\":{},\"terminal_edges\":{},\"escape_edges\":{},\"total_edges\":{},\"density_ratio\":{:.6},\"avg_branching_factor\":{:.6},\"isolated_node_count\":{},\"idle_context_tokens\":{}}}",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.total_nodes,
        r.node_edges,
        r.terminal_edges,
        r.escape_edges,
        r.total_edges,
        r.density_ratio,
        r.avg_branching_factor,
        r.isolated_node_count,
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
    fn density_usage_shows_help() {
        let out = cmd_density(&["--help".to_string()]).expect("help");
        assert!(out.contains("taut density"));
    }
}
