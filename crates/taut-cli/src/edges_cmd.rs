use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS};

const EDGES_USAGE: &str = "\
USAGE:
    taut edges <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --format <text|csv|json>   Output format (default: text)
    -h, --help                 Print help information";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Text,
    Csv,
    Json,
}

#[derive(Debug, Clone)]
struct EdgeRow {
    from_node: u32,
    edge_index: usize,
    target_kind: &'static str,
    target_node_id: Option<u32>,
    condition: String,
}

#[derive(Debug, Clone)]
struct EdgesReport {
    bundle_name: String,
    bundle_version: String,
    edges: Vec<EdgeRow>,
}

/// Executes `taut edges <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_edges(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(EDGES_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut format = OutputFormat::Text;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--format" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --format".to_string())?;
                format = match val.as_str() {
                    "text" => OutputFormat::Text,
                    "csv" => OutputFormat::Csv,
                    "json" => OutputFormat::Json,
                    other => {
                        return Err(format!(
                            "unsupported --format '{other}' (expected text, csv, or json)"
                        ));
                    }
                };
            }
            "--json" => format = OutputFormat::Json,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut edges'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut edges'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path = bundle_path.ok_or_else(|| "taut edges requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_edges_report(&bundle);
    Ok(match format {
        OutputFormat::Text => render_text(&report),
        OutputFormat::Csv => render_csv(&report),
        OutputFormat::Json => render_json(&report),
    })
}

fn build_edges_report(bundle: &TautBundle) -> EdgesReport {
    let mut nodes: Vec<_> = bundle.graph().nodes().iter().collect();
    nodes.sort_by_key(|n| n.node_id);

    let mut edges = Vec::new();
    for node in nodes {
        for (idx, tr) in node.transitions.iter().enumerate() {
            let (target_kind, target_node_id) = match tr.target {
                TransitionTarget::Node(id) => ("node", Some(id)),
                TransitionTarget::Terminal => ("terminal", None),
                TransitionTarget::EscapeHatch => ("escape_hatch", None),
            };
            edges.push(EdgeRow {
                from_node: node.node_id,
                edge_index: idx,
                target_kind,
                target_node_id,
                condition: format!("{:?}", tr.condition),
            });
        }
    }

    EdgesReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        edges,
    }
}

fn render_text(r: &EdgesReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "taut edges: {} v{} | edges={} | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.edges.len(),
        IDLE_CONTEXT_TOKENS
    );
    for e in &r.edges {
        let target = match e.target_node_id {
            Some(id) => format!("node:{id}"),
            None => e.target_kind.to_string(),
        };
        let _ = writeln!(
            out,
            "  - {} -> {} [idx={}] {}",
            e.from_node, target, e.edge_index, e.condition
        );
    }
    out.trim_end().to_string()
}

fn render_csv(r: &EdgesReport) -> String {
    let mut out = String::from("from_node,edge_index,target_kind,target_node_id,condition\n");
    for e in &r.edges {
        let target_id = e
            .target_node_id
            .map_or_else(String::new, |id| id.to_string());
        let escaped_cond = e.condition.replace('"', "\"\"");
        let _ = writeln!(
            out,
            "{},{},{},{},\"{}\"",
            e.from_node, e.edge_index, e.target_kind, target_id, escaped_cond
        );
    }
    out.trim_end().to_string()
}

fn render_json(r: &EdgesReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"edge_count\":{},\"idle_context_tokens\":{},\"edges\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.edges.len(),
        IDLE_CONTEXT_TOKENS
    );
    for (idx, e) in r.edges.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let target_json = match e.target_node_id {
            Some(id) => id.to_string(),
            None => "null".to_string(),
        };
        let _ = write!(
            out,
            "{{\"from_node\":{},\"edge_index\":{},\"target_kind\":{},\"target_node_id\":{},\"condition\":{}}}",
            e.from_node,
            e.edge_index,
            json_str(e.target_kind),
            target_json,
            json_str(&e.condition)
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
    fn edges_usage_mentions_format() {
        let out = cmd_edges(&["--help".to_string()]).expect("help");
        assert!(out.contains("--format"));
    }
}
