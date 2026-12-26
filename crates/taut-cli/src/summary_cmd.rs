use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS};

const SUMMARY_USAGE: &str = "\
USAGE:
    taut summary <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --json                     Emit deterministic JSON executive bundle summary
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct BundleSummary {
    bundle_name: String,
    bundle_version: String,
    file_bytes: usize,
    nodes: usize,
    tools: usize,
    shards: usize,
    vectors: usize,
    entrypoints: usize,
    terminal_exits: usize,
    escape_exits: usize,
}

/// Executes `taut summary <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_summary(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(SUMMARY_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut summary'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut summary'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
    }

    let path =
        bundle_path.ok_or_else(|| "taut summary requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let summary = build_summary(&bundle, raw.len());
    Ok(if json {
        render_json(&summary)
    } else {
        render_text(&summary)
    })
}

fn build_summary(bundle: &TautBundle, file_bytes: usize) -> BundleSummary {
    let entry_set: BTreeSet<u32> = bundle
        .vectors()
        .entries()
        .iter()
        .map(|v| v.target_node_id)
        .collect();

    let mut terminal_exits = 0usize;
    let mut escape_exits = 0usize;
    for node in bundle.graph().nodes() {
        for tr in &node.transitions {
            match tr.target {
                TransitionTarget::Terminal => terminal_exits += 1,
                TransitionTarget::EscapeHatch => escape_exits += 1,
                TransitionTarget::Node(_) => {}
            }
        }
    }

    BundleSummary {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        file_bytes,
        nodes: bundle.graph().nodes().len(),
        tools: bundle.tools().tools().len(),
        shards: bundle.shards().shards().len(),
        vectors: bundle.vectors().entries().len(),
        entrypoints: entry_set.len(),
        terminal_exits,
        escape_exits,
    }
}

fn render_text(s: &BundleSummary) -> String {
    format!(
        "taut summary: {} v{} | bytes={} | nodes={} | tools={} | shards={} | vectors={} | entrypoints={} | terminal_exits={} | escape_exits={} | idle_tokens={}",
        s.bundle_name,
        s.bundle_version,
        s.file_bytes,
        s.nodes,
        s.tools,
        s.shards,
        s.vectors,
        s.entrypoints,
        s.terminal_exits,
        s.escape_exits,
        IDLE_CONTEXT_TOKENS
    )
}

fn render_json(s: &BundleSummary) -> String {
    format!(
        "{{\"bundle_name\":{},\"bundle_version\":{},\"file_bytes\":{},\"nodes\":{},\"tools\":{},\"shards\":{},\"vectors\":{},\"entrypoints\":{},\"terminal_exits\":{},\"escape_exits\":{},\"idle_context_tokens\":{}}}",
        json_str(&s.bundle_name),
        json_str(&s.bundle_version),
        s.file_bytes,
        s.nodes,
        s.tools,
        s.shards,
        s.vectors,
        s.entrypoints,
        s.terminal_exits,
        s.escape_exits,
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
    fn summary_usage_shows_help() {
        let out = cmd_summary(&["--help".to_string()]).expect("help");
        assert!(out.contains("taut summary"));
    }
}
