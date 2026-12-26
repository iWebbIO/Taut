use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::EscapeAction;
use taut_runtime::{parse_trace_ndjson, ExecutionTrace, TraceEventKind};

const TRACE_VIZ_USAGE: &str = "\
USAGE:
    taut trace-viz <TRACE.ndjson> [OPTIONS]

OPTIONS:
    --format <ascii|mermaid|html>   Visualization format (default: ascii)
    -o, --out <FILE>                Write rendered visualization to FILE (default: stdout)
    -h, --help                      Print help information";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VizFormat {
    Ascii,
    Mermaid,
    Html,
}

impl VizFormat {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Ascii => "ascii",
            Self::Mermaid => "mermaid",
            Self::Html => "html",
        }
    }
}

/// Executes `taut trace-viz <TRACE.ndjson> [OPTIONS]`.
pub fn cmd_trace_viz(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(TRACE_VIZ_USAGE.to_string());
    }

    let mut trace_path: Option<PathBuf> = None;
    let mut format = VizFormat::Ascii;
    let mut out_path: Option<PathBuf> = None;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--format" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --format".to_string())?;
                format = match val.to_ascii_lowercase().as_str() {
                    "ascii" | "text" => VizFormat::Ascii,
                    "mermaid" | "mmd" => VizFormat::Mermaid,
                    "html" => VizFormat::Html,
                    other => {
                        return Err(format!(
                            "invalid --format '{other}' (expected ascii, mermaid, or html)"
                        ));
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
                return Err(format!("unknown option '{flag}' for 'taut trace-viz'"));
            }
            positional => {
                if trace_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{positional}' for 'taut trace-viz'"
                    ));
                }
                trace_path = Some(PathBuf::from(positional));
            }
        }
        i += 1;
    }

    let tpath = trace_path
        .ok_or_else(|| "taut trace-viz requires a <TRACE.ndjson> file path".to_string())?;
    let raw = fs::read_to_string(&tpath)
        .map_err(|err| format!("failed to read trace '{}': {err}", tpath.display()))?;
    let trace = parse_trace_ndjson(&raw)
        .map_err(|err| format!("invalid trace '{}': {err}", tpath.display()))?;

    let rendered = match format {
        VizFormat::Ascii => render_ascii(&trace),
        VizFormat::Mermaid => render_mermaid(&trace),
        VizFormat::Html => render_html(&trace),
    };

    if let Some(out) = out_path {
        if let Some(parent) = out.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|err| {
                    format!(
                        "failed to create parent directory '{}': {err}",
                        parent.display()
                    )
                })?;
            }
        }
        fs::write(&out, format!("{rendered}\n"))
            .map_err(|err| format!("failed to write '{}': {err}", out.display()))?;
        Ok(format!(
            "taut trace-viz: wrote {} visualization ({} events, {} bytes) to {}",
            format.as_str(),
            trace.events.len(),
            rendered.len(),
            out.display()
        ))
    } else {
        Ok(rendered)
    }
}

fn bar(value: usize, max_value: usize, width: usize) -> String {
    if max_value == 0 || value == 0 {
        return String::new();
    }
    let filled = ((value * width) / max_value).max(1).min(width);
    "#".repeat(filled)
}

fn escape_action_label(action: EscapeAction) -> String {
    match action {
        EscapeAction::EscalateToLlm => "escalate_to_llm".to_string(),
        EscapeAction::Abort => "abort".to_string(),
        EscapeAction::FallbackNode(id) => format!("fallback_node#{id}"),
    }
}

fn render_ascii(trace: &ExecutionTrace) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "taut trace-viz: bundle={} | idle_tokens={} | routing_llm_tokens={} | prompt_tokens={} | pruned_saved={}",
        trace.bundle_name,
        trace.budget.idle_context_tokens,
        trace.budget.routing_llm_tokens,
        trace.budget.total_prompt_tokens,
        trace.budget.net_pruning_tokens_saved,
    );

    let max_tok = trace
        .events
        .iter()
        .map(|e| match &e.kind {
            TraceEventKind::NodeExecuted { prompt_tokens, .. } => *prompt_tokens,
            TraceEventKind::ToolDispatched { pruned_tokens, .. } => *pruned_tokens,
            TraceEventKind::EscapeTriggered {
                escalation_tokens, ..
            } => *escalation_tokens,
            _ => 0,
        })
        .max()
        .unwrap_or(1)
        .max(1);

    for ev in &trace.events {
        match &ev.kind {
            TraceEventKind::LocalRoute {
                matched,
                target_node_id,
                confidence,
                llm_tokens,
            } => {
                let target = target_node_id
                    .map(|id| format!("node#{id}"))
                    .unwrap_or_else(|| "escape_hatch".to_string());
                let conf = confidence
                    .map(|c| format!("{c:.3}"))
                    .unwrap_or_else(|| "-".to_string());
                let _ = writeln!(
                    out,
                    "  [{:02}] ROUTE   matched={} target={} conf={} llm_tokens={}",
                    ev.seq, matched, target, conf, llm_tokens
                );
            }
            TraceEventKind::NodeExecuted {
                step_index,
                node_id,
                attempt,
                shard_tokens,
                prompt_tokens,
                scoped_tool_count,
                confidence,
            } => {
                let b = bar(*prompt_tokens, max_tok, 24);
                let _ = writeln!(
                    out,
                    "  [{:02}] NODE    step={} node#{} attempt={} shard={}tok prompt={}tok tools={} conf={:.2} |{:<24}|",
                    ev.seq, step_index, node_id, attempt, shard_tokens, prompt_tokens, scoped_tool_count, confidence, b
                );
            }
            TraceEventKind::ToolDispatched {
                step_index,
                node_id,
                tool_id,
                succeeded,
                pruned_bytes,
                pruned_tokens,
                net_tokens_saved,
            } => {
                let b = bar(*pruned_tokens, max_tok, 24);
                let status = if *succeeded { "ok" } else { "err" };
                let _ = writeln!(
                    out,
                    "  [{:02}] TOOL    step={} node#{} tool#{} status={} pruned={}B/{}tok saved={}tok |{:<24}|",
                    ev.seq, step_index, node_id, tool_id, status, pruned_bytes, pruned_tokens, net_tokens_saved, b
                );
            }
            TraceEventKind::ToolPolicyBlocked {
                step_index,
                node_id,
                tool_id,
                tool_name,
                reason,
            } => {
                let _ = writeln!(
                    out,
                    "  [{:02}] BLOCKED step={} node#{} tool#{} ({}) reason={}",
                    ev.seq, step_index, node_id, tool_id, tool_name, reason
                );
            }
            TraceEventKind::FallbackTransition {
                from_node_id,
                to_node_id,
                reason,
            } => {
                let _ = writeln!(
                    out,
                    "  [{:02}] FALLBK  node#{} -> node#{} ({})",
                    ev.seq, from_node_id, to_node_id, reason
                );
            }
            TraceEventKind::EscapeTriggered {
                action,
                reason,
                escalated,
                escalation_tokens,
            } => {
                let _ = writeln!(
                    out,
                    "  [{:02}] ESCAPE  action={} escalated={} tokens={} ({})",
                    ev.seq,
                    escape_action_label(*action),
                    escalated,
                    escalation_tokens,
                    reason
                );
            }
            TraceEventKind::TurnFinished {
                final_node_id,
                completed,
                escalated,
            } => {
                let final_label = final_node_id
                    .map(|id| format!("node#{id}"))
                    .unwrap_or_else(|| "none".to_string());
                let _ = writeln!(
                    out,
                    "  [{:02}] FINISH  final={} completed={} escalated={}",
                    ev.seq, final_label, completed, escalated
                );
            }
        }
    }

    out.trim_end().to_string()
}

fn render_mermaid(trace: &ExecutionTrace) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "sequenceDiagram");
    let _ = writeln!(out, "    participant User");
    let _ = writeln!(out, "    participant Router");
    let _ = writeln!(out, "    participant Harness");
    let _ = writeln!(out, "    participant Tools");
    let _ = writeln!(
        out,
        "    Note over Router,Harness: bundle={} (idle={}tok, routing={}tok, saved={}tok)",
        trace.bundle_name,
        trace.budget.idle_context_tokens,
        trace.budget.routing_llm_tokens,
        trace.budget.net_pruning_tokens_saved
    );

    for ev in &trace.events {
        match &ev.kind {
            TraceEventKind::LocalRoute {
                matched,
                target_node_id,
                llm_tokens,
                ..
            } => {
                let target = target_node_id
                    .map(|id| format!("node#{id}"))
                    .unwrap_or_else(|| "escape_hatch".to_string());
                let _ = writeln!(
                    out,
                    "    User->>Router: route (matched={matched}, target={target}, {llm_tokens}tok)"
                );
            }
            TraceEventKind::NodeExecuted {
                node_id,
                shard_tokens,
                prompt_tokens,
                scoped_tool_count,
                ..
            } => {
                let _ = writeln!(
                    out,
                    "    Router->>Harness: exec node#{node_id} (shard={shard_tokens}tok, prompt={prompt_tokens}tok, tools={scoped_tool_count})"
                );
            }
            TraceEventKind::ToolDispatched {
                node_id,
                tool_id,
                succeeded,
                net_tokens_saved,
                ..
            } => {
                let _ = writeln!(
                    out,
                    "    Harness->>Tools: tool#{tool_id} from node#{node_id} (ok={succeeded})"
                );
                let _ = writeln!(
                    out,
                    "    Tools-->>Harness: pruned (saved {net_tokens_saved}tok)"
                );
            }
            TraceEventKind::ToolPolicyBlocked {
                node_id,
                tool_name,
                reason,
                ..
            } => {
                let _ = writeln!(
                    out,
                    "    Harness--xTools: blocked {tool_name} at node#{node_id} ({reason})"
                );
            }
            TraceEventKind::FallbackTransition {
                from_node_id,
                to_node_id,
                reason,
            } => {
                let _ = writeln!(
                    out,
                    "    Harness->>Harness: fallback node#{from_node_id} -> node#{to_node_id} ({reason})"
                );
            }
            TraceEventKind::EscapeTriggered {
                action,
                escalation_tokens,
                ..
            } => {
                let _ = writeln!(
                    out,
                    "    Harness->>User: escape {} ({escalation_tokens}tok)",
                    escape_action_label(*action)
                );
            }
            TraceEventKind::TurnFinished {
                completed,
                escalated,
                ..
            } => {
                let _ = writeln!(
                    out,
                    "    Harness-->>User: finished (completed={completed}, escalated={escalated})"
                );
            }
        }
    }

    out.trim_end().to_string()
}

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn render_html(trace: &ExecutionTrace) -> String {
    let mut out = String::new();
    let title = html_escape(&trace.bundle_name);
    let _ = writeln!(out, "<!DOCTYPE html>");
    let _ = writeln!(out, "<html lang=\"en\"><head><meta charset=\"utf-8\">");
    let _ = writeln!(out, "<title>Taut Trace Visualizer - {title}</title>");
    let _ = writeln!(
        out,
        "<style>body{{font-family:system-ui,sans-serif;max-width:900px;margin:2rem auto;padding:0 1rem;color:#111}}table{{width:100%;border-collapse:collapse;margin-top:1rem}}th,td{{border:1px solid #ddd;padding:.45rem .6rem;text-align:left;font-size:.9rem}}th{{background:#f5f6f8}}.kpis{{display:grid;grid-template-columns:repeat(4,1fr);gap:.75rem}}.kpi{{background:#f5f6f8;border-radius:6px;padding:.75rem}}.bar{{height:10px;background:#2563eb;border-radius:3px}}</style>"
    );
    let _ = writeln!(out, "</head><body>");
    let _ = writeln!(out, "<h1>Taut Execution Trace: {title}</h1>");
    let _ = writeln!(out, "<div class=\"kpis\">");
    let _ = writeln!(
        out,
        "<div class=\"kpi\"><strong>Idle Context</strong><br>{} tokens</div>",
        trace.budget.idle_context_tokens
    );
    let _ = writeln!(
        out,
        "<div class=\"kpi\"><strong>Local Routing</strong><br>{} tokens</div>",
        trace.budget.routing_llm_tokens
    );
    let _ = writeln!(
        out,
        "<div class=\"kpi\"><strong>Total Prompt</strong><br>{} tokens</div>",
        trace.budget.total_prompt_tokens
    );
    let _ = writeln!(
        out,
        "<div class=\"kpi\"><strong>Pruning Saved</strong><br>{} tokens</div>",
        trace.budget.net_pruning_tokens_saved
    );
    let _ = writeln!(out, "</div>");
    let _ = writeln!(
        out,
        "<table><thead><tr><th>Seq</th><th>Event</th><th>Details</th><th>Tokens</th></tr></thead><tbody>"
    );

    let max_tok = trace
        .events
        .iter()
        .map(|e| match &e.kind {
            TraceEventKind::NodeExecuted { prompt_tokens, .. } => *prompt_tokens,
            TraceEventKind::ToolDispatched { pruned_tokens, .. } => *pruned_tokens,
            TraceEventKind::EscapeTriggered {
                escalation_tokens, ..
            } => *escalation_tokens,
            _ => 0,
        })
        .max()
        .unwrap_or(1)
        .max(1);

    for ev in &trace.events {
        let (kind, detail, tok) = match &ev.kind {
            TraceEventKind::LocalRoute {
                matched,
                target_node_id,
                llm_tokens,
                ..
            } => (
                "LocalRoute",
                format!(
                    "matched={matched}, target={}",
                    target_node_id
                        .map(|id| format!("node#{id}"))
                        .unwrap_or_else(|| "escape_hatch".to_string())
                ),
                *llm_tokens,
            ),
            TraceEventKind::NodeExecuted {
                node_id,
                shard_tokens,
                prompt_tokens,
                scoped_tool_count,
                ..
            } => (
                "NodeExecuted",
                format!(
                    "node#{node_id}, shard={shard_tokens}tok, tools={scoped_tool_count}"
                ),
                *prompt_tokens,
            ),
            TraceEventKind::ToolDispatched {
                node_id,
                tool_id,
                succeeded,
                pruned_bytes,
                pruned_tokens,
                net_tokens_saved,
                ..
            } => (
                "ToolDispatched",
                format!(
                    "node#{node_id} tool#{tool_id} ok={succeeded} pruned={pruned_bytes}B saved={net_tokens_saved}tok"
                ),
                *pruned_tokens,
            ),
            TraceEventKind::ToolPolicyBlocked {
                node_id,
                tool_name,
                reason,
                ..
            } => (
                "ToolPolicyBlocked",
                format!("node#{node_id} tool={tool_name} ({reason})"),
                0,
            ),
            TraceEventKind::FallbackTransition {
                from_node_id,
                to_node_id,
                reason,
            } => (
                "FallbackTransition",
                format!("node#{from_node_id} -> node#{to_node_id} ({reason})"),
                0,
            ),
            TraceEventKind::EscapeTriggered {
                action,
                reason,
                escalation_tokens,
                ..
            } => (
                "EscapeTriggered",
                format!("{} ({reason})", escape_action_label(*action)),
                *escalation_tokens,
            ),
            TraceEventKind::TurnFinished {
                completed,
                escalated,
                ..
            } => (
                "TurnFinished",
                format!("completed={completed}, escalated={escalated}"),
                0,
            ),
        };
        let pct = (tok * 100) / max_tok;
        let _ = writeln!(
            out,
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}tok<div class=\"bar\" style=\"width:{}%\"></div></td></tr>",
            ev.seq,
            kind,
            html_escape(&detail),
            tok,
            pct
        );
    }

    let _ = writeln!(out, "</tbody></table></body></html>");
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_escape_sanitizes_angle_brackets_and_quotes() {
        assert_eq!(html_escape("<script>\"&"), "&lt;script&gt;&quot;&amp;");
    }

    #[test]
    fn ascii_bar_scales_within_bounds() {
        assert_eq!(bar(0, 100, 20), "");
        assert_eq!(bar(50, 100, 20).len(), 10);
        assert_eq!(bar(100, 100, 20).len(), 20);
    }
}
