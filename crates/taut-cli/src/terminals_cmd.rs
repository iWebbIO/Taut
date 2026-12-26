use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{EscapeAction, TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS};

const TERMINALS_USAGE: &str = "\
USAGE:
    taut terminals <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --json                     Emit deterministic JSON terminal & escape sink report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct SinkRow {
    node_id: u32,
    terminal_edges: usize,
    escape_edges: usize,
    escape_action: String,
}

#[derive(Debug, Clone)]
struct TerminalsReport {
    bundle_name: String,
    bundle_version: String,
    total_nodes: usize,
    terminal_node_count: usize,
    escape_node_count: usize,
    has_terminal_exit: bool,
    sinks: Vec<SinkRow>,
}

/// Executes `taut terminals <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_terminals(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(TERMINALS_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut terminals'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut terminals'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
    }

    let path =
        bundle_path.ok_or_else(|| "taut terminals requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_terminals_report(&bundle);
    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn escape_label(action: EscapeAction) -> String {
    match action {
        EscapeAction::EscalateToLlm => "escalate_to_llm".to_string(),
        EscapeAction::Abort => "abort".to_string(),
        EscapeAction::FallbackNode(id) => format!("fallback_node:{id}"),
    }
}

fn build_terminals_report(bundle: &TautBundle) -> TerminalsReport {
    let nodes = bundle.graph().nodes();
    let mut sinks = Vec::new();
    let mut terminal_node_count = 0usize;
    let mut escape_node_count = 0usize;

    for node in nodes {
        let terminal_edges = node
            .transitions
            .iter()
            .filter(|tr| tr.target == TransitionTarget::Terminal)
            .count();
        let escape_edges = node
            .transitions
            .iter()
            .filter(|tr| tr.target == TransitionTarget::EscapeHatch)
            .count();
        if terminal_edges > 0 {
            terminal_node_count += 1;
        }
        if escape_edges > 0 {
            escape_node_count += 1;
        }
        if terminal_edges > 0 || escape_edges > 0 {
            sinks.push(SinkRow {
                node_id: node.node_id,
                terminal_edges,
                escape_edges,
                escape_action: escape_label(node.escape_policy.action),
            });
        }
    }
    sinks.sort_by_key(|s| s.node_id);

    TerminalsReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_nodes: nodes.len(),
        terminal_node_count,
        escape_node_count,
        has_terminal_exit: terminal_node_count > 0,
        sinks,
    }
}

fn render_text(r: &TerminalsReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "taut terminals: {} v{} | total_nodes={} | terminal_nodes={} | escape_nodes={} | has_terminal_exit={} | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.total_nodes,
        r.terminal_node_count,
        r.escape_node_count,
        r.has_terminal_exit,
        IDLE_CONTEXT_TOKENS
    );
    for s in &r.sinks {
        let _ = writeln!(
            out,
            "  - node={} | terminal_edges={} | escape_edges={} | escape_action={}",
            s.node_id, s.terminal_edges, s.escape_edges, s.escape_action
        );
    }
    out.trim_end().to_string()
}

fn render_json(r: &TerminalsReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"total_nodes\":{},\"terminal_node_count\":{},\"escape_node_count\":{},\"has_terminal_exit\":{},\"idle_context_tokens\":{},\"sinks\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.total_nodes,
        r.terminal_node_count,
        r.escape_node_count,
        r.has_terminal_exit,
        IDLE_CONTEXT_TOKENS
    );
    for (idx, s) in r.sinks.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"node_id\":{},\"terminal_edges\":{},\"escape_edges\":{},\"escape_action\":{}}}",
            s.node_id,
            s.terminal_edges,
            s.escape_edges,
            json_str(&s.escape_action)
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
    fn escape_label_formats_abort() {
        assert_eq!(escape_label(EscapeAction::Abort), "abort");
    }
}
