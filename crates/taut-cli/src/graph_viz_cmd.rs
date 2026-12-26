use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, TransitionCondition, TransitionTarget};

const GRAPH_VIZ_USAGE: &str = "\
USAGE:
    taut graph-viz <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --format <mermaid|dot>     Output diagram format (default: mermaid)
    -o, --out <FILE>           Write rendered graph topology to file instead of stdout
    -h, --help                 Print help information";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VizFormat {
    Mermaid,
    Dot,
}

/// Executes `taut graph-viz <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_graph_viz(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(GRAPH_VIZ_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut format = VizFormat::Mermaid;
    let mut out_path: Option<PathBuf> = None;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--format" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --format".to_string())?;
                format = match val.as_str() {
                    "mermaid" => VizFormat::Mermaid,
                    "dot" => VizFormat::Dot,
                    other => {
                        return Err(format!(
                            "invalid --format '{other}' (expected 'mermaid' or 'dot')"
                        ))
                    }
                };
            }
            "-o" | "--out" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for -o/--out".to_string())?;
                out_path = Some(PathBuf::from(val));
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut graph-viz'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut graph-viz'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path =
        bundle_path.ok_or_else(|| "taut graph-viz requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let rendered = match format {
        VizFormat::Mermaid => render_mermaid(&bundle),
        VizFormat::Dot => render_dot(&bundle),
    };

    if let Some(op) = out_path {
        fs::write(&op, &rendered)
            .map_err(|err| format!("failed to write '{}': {err}", op.display()))?;
        Ok(format!(
            "wrote {} topology for '{}' to '{}'",
            match format {
                VizFormat::Mermaid => "mermaid",
                VizFormat::Dot => "dot",
            },
            bundle.metadata().bundle_name,
            op.display()
        ))
    } else {
        Ok(rendered)
    }
}

fn cond_label(cond: &TransitionCondition) -> String {
    match cond {
        TransitionCondition::ToolSuccess => "ok".to_string(),
        TransitionCondition::ToolFailure => "err".to_string(),
        TransitionCondition::MatchOutput(s) => format!("match:{s}"),
        TransitionCondition::ConfidenceBelow(c) => format!("conf<{c:.2}"),
        TransitionCondition::Always => "always".to_string(),
    }
}

fn sanitize_label(s: &str) -> String {
    s.replace('"', "'").replace('\n', " ")
}

fn render_mermaid(bundle: &TautBundle) -> String {
    let summary = bundle.summary();
    let shard_tokens: BTreeMap<u32, u16> = bundle
        .shards()
        .shards()
        .iter()
        .map(|s| (s.shard_id, s.token_count))
        .collect();
    let tool_names: BTreeMap<u32, &str> = bundle
        .tools()
        .tools()
        .iter()
        .map(|t| (t.tool_id, t.name.as_str()))
        .collect();

    let mut out = String::new();
    let _ = writeln!(out, "flowchart TD");
    let _ = writeln!(
        out,
        "    %% bundle: {} v{} (entry=node_{})",
        bundle.metadata().bundle_name,
        bundle.metadata().bundle_version,
        summary.entry_node_id
    );
    let _ = writeln!(out, "    START((entry)) --> N{}", summary.entry_node_id);

    let mut has_terminal = false;
    let mut has_escape = false;

    for node in bundle.graph().nodes() {
        let toks = shard_tokens.get(&node.shard_id).copied().unwrap_or(0);
        let tools: Vec<&str> = node
            .tool_ids
            .iter()
            .filter_map(|id| tool_names.get(id).copied())
            .collect();
        let tools_str = if tools.is_empty() {
            "no-tools".to_string()
        } else {
            tools.join(",")
        };
        let label = sanitize_label(&format!(
            "node_{} | shard#{} ({} tok) | tools:{}",
            node.node_id, node.shard_id, toks, tools_str
        ));
        let _ = writeln!(out, "    N{}[\"{}\"]", node.node_id, label);

        for tr in &node.transitions {
            let lbl = sanitize_label(&cond_label(&tr.condition));
            match tr.target {
                TransitionTarget::Node(dst) => {
                    let _ = writeln!(out, "    N{} -->|\"{}\"| N{}", node.node_id, lbl, dst);
                }
                TransitionTarget::Terminal => {
                    has_terminal = true;
                    let _ = writeln!(out, "    N{} -->|\"{}\"| TERM((done))", node.node_id, lbl);
                }
                TransitionTarget::EscapeHatch => {
                    has_escape = true;
                    let _ = writeln!(out, "    N{} -.->|\"{}\"| ESC{{escape}}", node.node_id, lbl);
                }
            }
        }
    }

    if !has_terminal {
        let _ = writeln!(out, "    %% no explicit terminal edges");
    }
    if !has_escape {
        let _ = writeln!(out, "    %% no explicit escape edges");
    }
    out.trim_end().to_string()
}

fn render_dot(bundle: &TautBundle) -> String {
    let summary = bundle.summary();
    let shard_tokens: BTreeMap<u32, u16> = bundle
        .shards()
        .shards()
        .iter()
        .map(|s| (s.shard_id, s.token_count))
        .collect();
    let tool_names: BTreeMap<u32, &str> = bundle
        .tools()
        .tools()
        .iter()
        .map(|t| (t.tool_id, t.name.as_str()))
        .collect();

    let mut out = String::new();
    let _ = writeln!(out, "digraph taut_graph {{");
    let _ = writeln!(out, "  rankdir=TB;");
    let _ = writeln!(
        out,
        "  label=\"{} v{}\";",
        sanitize_label(&bundle.metadata().bundle_name),
        sanitize_label(&bundle.metadata().bundle_version)
    );
    let _ = writeln!(out, "  START [shape=circle, label=\"entry\"];");
    let _ = writeln!(out, "  START -> N{};", summary.entry_node_id);

    for node in bundle.graph().nodes() {
        let toks = shard_tokens.get(&node.shard_id).copied().unwrap_or(0);
        let tools: Vec<&str> = node
            .tool_ids
            .iter()
            .filter_map(|id| tool_names.get(id).copied())
            .collect();
        let tools_str = if tools.is_empty() {
            "none".to_string()
        } else {
            tools.join(", ")
        };
        let label = sanitize_label(&format!(
            "node_{}\\nshard#{} ({} tok)\\ntools: {}",
            node.node_id, node.shard_id, toks, tools_str
        ));
        let _ = writeln!(out, "  N{} [shape=box, label=\"{}\"];", node.node_id, label);

        for tr in &node.transitions {
            let lbl = sanitize_label(&cond_label(&tr.condition));
            match tr.target {
                TransitionTarget::Node(dst) => {
                    let _ = writeln!(out, "  N{} -> N{} [label=\"{}\"];", node.node_id, dst, lbl);
                }
                TransitionTarget::Terminal => {
                    let _ = writeln!(out, "  TERM [shape=doublecircle, label=\"done\"];");
                    let _ = writeln!(out, "  N{} -> TERM [label=\"{}\"];", node.node_id, lbl);
                }
                TransitionTarget::EscapeHatch => {
                    let _ = writeln!(out, "  ESC [shape=diamond, label=\"escape\"];");
                    let _ = writeln!(
                        out,
                        "  N{} -> ESC [style=dashed, label=\"{}\"];",
                        node.node_id, lbl
                    );
                }
            }
        }
    }

    let _ = writeln!(out, "}}");
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cond_label_formats_variants() {
        assert_eq!(cond_label(&TransitionCondition::ToolSuccess), "ok");
        assert_eq!(cond_label(&TransitionCondition::Always), "always");
    }
}
