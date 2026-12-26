use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS};

const SINKS_USAGE: &str = "\
USAGE:
    taut sinks <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --fail-on-dead-end         Exit non-zero if any unguarded dead-end node is found
    --json                     Emit deterministic JSON sink & dead-end audit report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct SinksReport {
    bundle_name: String,
    bundle_version: String,
    total_nodes: usize,
    terminal_sinks: Vec<u32>,
    escape_only_sinks: Vec<u32>,
    dead_ends: Vec<u32>,
}

/// Executes `taut sinks <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_sinks(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(SINKS_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut fail_on_dead_end = false;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--fail-on-dead-end" => fail_on_dead_end = true,
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut sinks'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut sinks'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
    }

    let path = bundle_path.ok_or_else(|| "taut sinks requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_sinks_report(&bundle);
    let rendered = if json {
        render_json(&report)
    } else {
        render_text(&report)
    };

    if fail_on_dead_end && !report.dead_ends.is_empty() {
        return Err(format!(
            "{rendered}\ndead-end gate failed: {} unguarded dead-end node(s) detected",
            report.dead_ends.len()
        ));
    }

    Ok(rendered)
}

fn build_sinks_report(bundle: &TautBundle) -> SinksReport {
    let mut nodes: Vec<_> = bundle.graph().nodes().iter().collect();
    nodes.sort_by_key(|n| n.node_id);

    let mut terminal_sinks = Vec::new();
    let mut escape_only_sinks = Vec::new();
    let mut dead_ends = Vec::new();

    for node in &nodes {
        let mut has_node_edge = false;
        let mut has_terminal = false;
        let mut has_escape = false;

        for tr in &node.transitions {
            match tr.target {
                TransitionTarget::Node(_) => has_node_edge = true,
                TransitionTarget::Terminal => has_terminal = true,
                TransitionTarget::EscapeHatch => has_escape = true,
            }
        }

        if !has_node_edge {
            if has_terminal {
                terminal_sinks.push(node.node_id);
            } else if has_escape {
                escape_only_sinks.push(node.node_id);
            } else {
                dead_ends.push(node.node_id);
            }
        }
    }

    SinksReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_nodes: nodes.len(),
        terminal_sinks,
        escape_only_sinks,
        dead_ends,
    }
}

fn render_text(r: &SinksReport) -> String {
    let fmt_ids = |ids: &[u32]| {
        ids.iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "taut sinks: {} v{} | nodes={} | terminal_sinks({})=[{}] | escape_only_sinks({})=[{}] | dead_ends({})=[{}] | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.total_nodes,
        r.terminal_sinks.len(),
        fmt_ids(&r.terminal_sinks),
        r.escape_only_sinks.len(),
        fmt_ids(&r.escape_only_sinks),
        r.dead_ends.len(),
        fmt_ids(&r.dead_ends),
        IDLE_CONTEXT_TOKENS
    )
}

fn render_json(r: &SinksReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"total_nodes\":{},\"terminal_sink_count\":{},\"escape_only_sink_count\":{},\"dead_end_count\":{},\"idle_context_tokens\":{},\"terminal_sinks\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.total_nodes,
        r.terminal_sinks.len(),
        r.escape_only_sinks.len(),
        r.dead_ends.len(),
        IDLE_CONTEXT_TOKENS
    );
    write_u32_array(&mut out, &r.terminal_sinks);
    out.push_str("],\"escape_only_sinks\":[");
    write_u32_array(&mut out, &r.escape_only_sinks);
    out.push_str("],\"dead_ends\":[");
    write_u32_array(&mut out, &r.dead_ends);
    out.push_str("]}");
    out
}

fn write_u32_array(out: &mut String, items: &[u32]) {
    for (idx, id) in items.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{id}");
    }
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
    fn sinks_usage_mentions_fail_on_dead_end() {
        let out = cmd_sinks(&["--help".to_string()]).expect("help");
        assert!(out.contains("--fail-on-dead-end"));
    }
}
