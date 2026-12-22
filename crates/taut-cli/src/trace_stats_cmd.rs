use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{SideEffectClass, TautBundle};
use taut_runtime::{parse_trace_ndjson, ExecutionTrace, TraceEventKind};

const TRACE_STATS_USAGE: &str = "\
USAGE:
    taut trace-stats <TRACE.ndjson>... [OPTIONS]

OPTIONS:
    --bundle <BUNDLE.taut>        Optional bundle to resolve tool names and side-effect classes
    --format <text|markdown|json> Output format (default: text)
    --json                        Shorthand for --format json
    -o, --out <FILE>              Write report to FILE instead of stdout
    -h, --help                    Print help information";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraceStatsFormat {
    Text,
    Markdown,
    Json,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BundleBreakdown {
    pub bundle_name: String,
    pub turns: usize,
    pub completed: usize,
    pub escalated: usize,
    pub total_prompt_tokens: usize,
    pub net_pruning_tokens_saved: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolUsageEntry {
    pub tool_id: u32,
    pub name: String,
    pub side_effect_class: String,
    pub dispatched: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub policy_blocked: usize,
    pub pruned_bytes: usize,
    pub net_tokens_saved: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TraceStatsReport {
    pub trace_count: usize,
    pub completed_turns: usize,
    pub escalated_turns: usize,
    pub failed_turns: usize,
    pub escape_rate: f64,
    pub idle_context_tokens: usize,
    pub routing_llm_tokens: usize,
    pub total_node_steps: usize,
    pub total_shard_tokens: usize,
    pub total_prompt_tokens: usize,
    pub total_escalation_tokens: usize,
    pub total_pruned_bytes: usize,
    pub total_pruned_tokens: usize,
    pub total_retained_register_tokens: usize,
    pub net_pruning_tokens_saved: usize,
    pub pruning_efficiency: f64,
    pub bundles: Vec<BundleBreakdown>,
    pub routed_targets: BTreeMap<u32, usize>,
    pub tool_usage: Vec<ToolUsageEntry>,
    pub side_effect_counts: BTreeMap<String, usize>,
}

/// Executes `taut trace-stats <TRACE.ndjson>... [OPTIONS]`.
pub fn cmd_trace_stats(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(TRACE_STATS_USAGE.to_string());
    }

    let mut trace_paths: Vec<PathBuf> = Vec::new();
    let mut bundle_path: Option<PathBuf> = None;
    let mut format = TraceStatsFormat::Text;
    let mut out_path: Option<PathBuf> = None;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--bundle" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --bundle".to_string())?;
                bundle_path = Some(PathBuf::from(val));
            }
            "--json" => format = TraceStatsFormat::Json,
            "--format" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --format".to_string())?;
                format = match val.to_ascii_lowercase().as_str() {
                    "text" => TraceStatsFormat::Text,
                    "markdown" | "md" => TraceStatsFormat::Markdown,
                    "json" => TraceStatsFormat::Json,
                    other => {
                        return Err(format!(
                            "unknown format '{other}' for 'taut trace-stats' (expected text, markdown, or json)"
                        ));
                    }
                };
            }
            "-o" | "--out" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --out".to_string())?;
                out_path = Some(PathBuf::from(val));
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut trace-stats'"));
            }
            positional => trace_paths.push(PathBuf::from(positional)),
        }
        idx += 1;
    }

    if trace_paths.is_empty() {
        return Err(
            "missing <TRACE.ndjson> argument(s). Run 'taut trace-stats --help'.".to_string(),
        );
    }

    let bundle = match bundle_path {
        Some(ref p) => {
            let bytes =
                fs::read(p).map_err(|e| format!("failed to read bundle '{}': {e}", p.display()))?;
            let decoded = TautBundle::decode(&bytes)
                .map_err(|e| format!("failed to decode bundle '{}': {e}", p.display()))?;
            Some(decoded)
        }
        None => None,
    };

    let mut traces: Vec<ExecutionTrace> = Vec::with_capacity(trace_paths.len());
    for path in &trace_paths {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("failed to read trace '{}': {e}", path.display()))?;
        let parsed = parse_trace_ndjson(&raw)
            .map_err(|e| format!("failed to parse trace '{}': {e}", path.display()))?;
        traces.push(parsed);
    }

    let report = aggregate_traces(&traces, bundle.as_ref());
    let rendered = match format {
        TraceStatsFormat::Text => render_text(&report),
        TraceStatsFormat::Markdown => render_markdown(&report),
        TraceStatsFormat::Json => render_json(&report),
    };

    if let Some(out) = out_path {
        if let Some(parent) = out.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| {
                    format!(
                        "failed to create output directory '{}': {e}",
                        parent.display()
                    )
                })?;
            }
        }
        fs::write(&out, &rendered)
            .map_err(|e| format!("failed to write report to '{}': {e}", out.display()))?;
        Ok(format!(
            "Wrote trace-stats report ({} traces, {} bytes) to {}",
            report.trace_count,
            rendered.len(),
            out.display()
        ))
    } else {
        Ok(rendered)
    }
}

/// Aggregates parsed [`ExecutionTrace`] logs into a deterministic [`TraceStatsReport`].
pub fn aggregate_traces(
    traces: &[ExecutionTrace],
    bundle: Option<&TautBundle>,
) -> TraceStatsReport {
    let mut tool_meta: BTreeMap<u32, (String, &'static str)> = BTreeMap::new();
    if let Some(b) = bundle {
        for tool in b.tools().tools() {
            tool_meta.insert(
                tool.tool_id,
                (tool.name.clone(), side_effect_label(tool.side_effect_class)),
            );
        }
    }

    let mut completed_turns = 0usize;
    let mut escalated_turns = 0usize;
    let mut failed_turns = 0usize;
    let mut idle_context_tokens = 0usize;
    let mut routing_llm_tokens = 0usize;
    let mut total_node_steps = 0usize;
    let mut total_shard_tokens = 0usize;
    let mut total_prompt_tokens = 0usize;
    let mut total_escalation_tokens = 0usize;
    let mut total_pruned_bytes = 0usize;
    let mut total_pruned_tokens = 0usize;
    let mut total_retained_register_tokens = 0usize;
    let mut net_pruning_tokens_saved = 0usize;

    let mut bundle_map: BTreeMap<String, BundleBreakdown> = BTreeMap::new();
    let mut routed_targets: BTreeMap<u32, usize> = BTreeMap::new();
    let mut tool_map: BTreeMap<u32, ToolUsageEntry> = BTreeMap::new();
    let mut side_effect_counts: BTreeMap<String, usize> = BTreeMap::new();

    for trace in traces {
        idle_context_tokens += trace.budget.idle_context_tokens;
        routing_llm_tokens += trace.budget.routing_llm_tokens;
        total_shard_tokens += trace.budget.total_shard_tokens;
        total_prompt_tokens += trace.budget.total_prompt_tokens;
        total_escalation_tokens += trace.budget.escalation_llm_tokens;
        total_pruned_bytes += trace.budget.total_pruned_bytes;
        total_pruned_tokens += trace.budget.total_pruned_tokens;
        total_retained_register_tokens += trace.budget.total_retained_register_tokens;
        net_pruning_tokens_saved += trace.budget.net_pruning_tokens_saved;

        let mut turn_completed = false;
        let mut turn_escalated = false;

        for ev in &trace.events {
            match &ev.kind {
                TraceEventKind::LocalRoute {
                    matched: true,
                    target_node_id: Some(node_id),
                    ..
                } => {
                    *routed_targets.entry(*node_id).or_insert(0) += 1;
                }
                TraceEventKind::NodeExecuted { .. } => {
                    total_node_steps += 1;
                }
                TraceEventKind::ToolDispatched {
                    tool_id,
                    succeeded,
                    pruned_bytes,
                    net_tokens_saved,
                    ..
                } => {
                    let (name, se_class) = tool_meta
                        .get(tool_id)
                        .map(|(n, c)| (n.clone(), *c))
                        .unwrap_or_else(|| (format!("tool#{tool_id}"), "unknown"));
                    let entry = tool_map.entry(*tool_id).or_insert_with(|| ToolUsageEntry {
                        tool_id: *tool_id,
                        name,
                        side_effect_class: se_class.to_string(),
                        dispatched: 0,
                        succeeded: 0,
                        failed: 0,
                        policy_blocked: 0,
                        pruned_bytes: 0,
                        net_tokens_saved: 0,
                    });
                    entry.dispatched += 1;
                    if *succeeded {
                        entry.succeeded += 1;
                    } else {
                        entry.failed += 1;
                    }
                    entry.pruned_bytes += *pruned_bytes;
                    entry.net_tokens_saved += *net_tokens_saved;
                    *side_effect_counts.entry(se_class.to_string()).or_insert(0) += 1;
                }
                TraceEventKind::ToolPolicyBlocked {
                    tool_id, tool_name, ..
                } => {
                    let (resolved_name, se_class) = tool_meta
                        .get(tool_id)
                        .map(|(n, c)| (n.clone(), *c))
                        .unwrap_or_else(|| (tool_name.clone(), "unknown"));
                    let entry = tool_map.entry(*tool_id).or_insert_with(|| ToolUsageEntry {
                        tool_id: *tool_id,
                        name: resolved_name,
                        side_effect_class: se_class.to_string(),
                        dispatched: 0,
                        succeeded: 0,
                        failed: 0,
                        policy_blocked: 0,
                        pruned_bytes: 0,
                        net_tokens_saved: 0,
                    });
                    entry.policy_blocked += 1;
                }
                TraceEventKind::TurnFinished {
                    completed,
                    escalated,
                    ..
                } => {
                    turn_completed = *completed;
                    turn_escalated = *escalated;
                }
                _ => {}
            }
        }

        if turn_completed {
            completed_turns += 1;
        } else if turn_escalated {
            escalated_turns += 1;
        } else {
            failed_turns += 1;
        }

        let b_entry = bundle_map
            .entry(trace.bundle_name.clone())
            .or_insert_with(|| BundleBreakdown {
                bundle_name: trace.bundle_name.clone(),
                ..BundleBreakdown::default()
            });
        b_entry.turns += 1;
        if turn_completed {
            b_entry.completed += 1;
        }
        if turn_escalated {
            b_entry.escalated += 1;
        }
        b_entry.total_prompt_tokens += trace.budget.total_prompt_tokens;
        b_entry.net_pruning_tokens_saved += trace.budget.net_pruning_tokens_saved;
    }

    let trace_count = traces.len();
    let escape_rate = if trace_count == 0 {
        0.0
    } else {
        (escalated_turns as f64) / (trace_count as f64)
    };
    let pruning_efficiency = if total_pruned_tokens == 0 {
        0.0
    } else {
        (net_pruning_tokens_saved as f64) / (total_pruned_tokens as f64)
    };

    TraceStatsReport {
        trace_count,
        completed_turns,
        escalated_turns,
        failed_turns,
        escape_rate,
        idle_context_tokens,
        routing_llm_tokens,
        total_node_steps,
        total_shard_tokens,
        total_prompt_tokens,
        total_escalation_tokens,
        total_pruned_bytes,
        total_pruned_tokens,
        total_retained_register_tokens,
        net_pruning_tokens_saved,
        pruning_efficiency,
        bundles: bundle_map.into_values().collect(),
        routed_targets,
        tool_usage: tool_map.into_values().collect(),
        side_effect_counts,
    }
}

fn side_effect_label(class: SideEffectClass) -> &'static str {
    match class {
        SideEffectClass::ReadOnly => "read_only",
        SideEffectClass::IdempotentWrite => "idempotent_write",
        SideEffectClass::StateMutating => "state_mutating",
        SideEffectClass::ExternalIrreversible => "external_irreversible",
    }
}

fn render_text(report: &TraceStatsReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Trace Stats: {} trace(s) ({} completed, {} escalated, {} failed, escape_rate {:.1}%)",
        report.trace_count,
        report.completed_turns,
        report.escalated_turns,
        report.failed_turns,
        report.escape_rate * 100.0
    );
    let _ = writeln!(
        out,
        "  overhead: {} idle tokens, {} routing tokens, {} node steps",
        report.idle_context_tokens, report.routing_llm_tokens, report.total_node_steps
    );
    let _ = writeln!(
        out,
        "  tokens  : {} shard, {} prompt, {} escalation",
        report.total_shard_tokens, report.total_prompt_tokens, report.total_escalation_tokens
    );
    let _ = writeln!(
        out,
        "  pruning : {} bytes ({} tokens) pruned, {} retained, {} net saved ({:.1}% efficiency)",
        report.total_pruned_bytes,
        report.total_pruned_tokens,
        report.total_retained_register_tokens,
        report.net_pruning_tokens_saved,
        report.pruning_efficiency * 100.0
    );

    if !report.bundles.is_empty() {
        let _ = writeln!(out, "Bundles:");
        for b in &report.bundles {
            let _ = writeln!(
                out,
                "  - {}: {} turn(s) ({} completed, {} escalated, {} prompt tokens, {} net saved)",
                b.bundle_name,
                b.turns,
                b.completed,
                b.escalated,
                b.total_prompt_tokens,
                b.net_pruning_tokens_saved
            );
        }
    }

    if !report.tool_usage.is_empty() {
        let _ = writeln!(out, "Tools:");
        for t in &report.tool_usage {
            let _ = writeln!(
                out,
                "  - {} [{}]: {} dispatched ({} ok, {} fail), {} policy-blocked, {} net tokens saved",
                t.name,
                t.side_effect_class,
                t.dispatched,
                t.succeeded,
                t.failed,
                t.policy_blocked,
                t.net_tokens_saved
            );
        }
    }

    out.trim_end().to_string()
}

fn render_markdown(report: &TraceStatsReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Taut Execution Trace Summary\n");
    let _ = writeln!(out, "| Metric | Value |");
    let _ = writeln!(out, "| --- | ---: |");
    let _ = writeln!(out, "| Traces Aggregated | {} |", report.trace_count);
    let _ = writeln!(out, "| Completed Turns | {} |", report.completed_turns);
    let _ = writeln!(out, "| Escalated Turns | {} |", report.escalated_turns);
    let _ = writeln!(out, "| Escape Rate | {:.1}% |", report.escape_rate * 100.0);
    let _ = writeln!(
        out,
        "| Idle Context Tokens | {} |",
        report.idle_context_tokens
    );
    let _ = writeln!(
        out,
        "| Local Routing LLM Tokens | {} |",
        report.routing_llm_tokens
    );
    let _ = writeln!(
        out,
        "| Total Prompt Tokens | {} |",
        report.total_prompt_tokens
    );
    let _ = writeln!(
        out,
        "| Net Pruning Tokens Saved | {} ({:.1}%) |",
        report.net_pruning_tokens_saved,
        report.pruning_efficiency * 100.0
    );

    if !report.tool_usage.is_empty() {
        let _ = writeln!(out, "\n## Tool Usage & Side-Effect Frequency\n");
        let _ = writeln!(
            out,
            "| Tool | Side-Effect Class | Dispatched | Succeeded | Policy-Blocked | Net Tokens Saved |"
        );
        let _ = writeln!(out, "| --- | --- | ---: | ---: | ---: | ---: |");
        for t in &report.tool_usage {
            let _ = writeln!(
                out,
                "| `{}` | `{}` | {} | {} | {} | {} |",
                t.name,
                t.side_effect_class,
                t.dispatched,
                t.succeeded,
                t.policy_blocked,
                t.net_tokens_saved
            );
        }
    }

    out.trim_end().to_string()
}

fn render_json(report: &TraceStatsReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{{");
    let _ = writeln!(out, "  \"trace_count\": {},", report.trace_count);
    let _ = writeln!(out, "  \"completed_turns\": {},", report.completed_turns);
    let _ = writeln!(out, "  \"escalated_turns\": {},", report.escalated_turns);
    let _ = writeln!(out, "  \"failed_turns\": {},", report.failed_turns);
    let _ = writeln!(out, "  \"escape_rate\": {:.6},", report.escape_rate);
    let _ = writeln!(
        out,
        "  \"idle_context_tokens\": {},",
        report.idle_context_tokens
    );
    let _ = writeln!(
        out,
        "  \"routing_llm_tokens\": {},",
        report.routing_llm_tokens
    );
    let _ = writeln!(out, "  \"total_node_steps\": {},", report.total_node_steps);
    let _ = writeln!(
        out,
        "  \"total_shard_tokens\": {},",
        report.total_shard_tokens
    );
    let _ = writeln!(
        out,
        "  \"total_prompt_tokens\": {},",
        report.total_prompt_tokens
    );
    let _ = writeln!(
        out,
        "  \"total_escalation_tokens\": {},",
        report.total_escalation_tokens
    );
    let _ = writeln!(
        out,
        "  \"total_pruned_bytes\": {},",
        report.total_pruned_bytes
    );
    let _ = writeln!(
        out,
        "  \"total_pruned_tokens\": {},",
        report.total_pruned_tokens
    );
    let _ = writeln!(
        out,
        "  \"total_retained_register_tokens\": {},",
        report.total_retained_register_tokens
    );
    let _ = writeln!(
        out,
        "  \"net_pruning_tokens_saved\": {},",
        report.net_pruning_tokens_saved
    );
    let _ = writeln!(
        out,
        "  \"pruning_efficiency\": {:.6},",
        report.pruning_efficiency
    );

    let _ = writeln!(out, "  \"bundles\": [");
    for (idx, b) in report.bundles.iter().enumerate() {
        let trailing = if idx + 1 < report.bundles.len() {
            ","
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "    {{\"bundle_name\": \"{}\", \"turns\": {}, \"completed\": {}, \"escalated\": {}, \"total_prompt_tokens\": {}, \"net_pruning_tokens_saved\": {}}}{trailing}",
            json_escape(&b.bundle_name),
            b.turns,
            b.completed,
            b.escalated,
            b.total_prompt_tokens,
            b.net_pruning_tokens_saved
        );
    }
    let _ = writeln!(out, "  ],");

    let _ = writeln!(out, "  \"side_effect_counts\": {{");
    for (idx, (k, v)) in report.side_effect_counts.iter().enumerate() {
        let trailing = if idx + 1 < report.side_effect_counts.len() {
            ","
        } else {
            ""
        };
        let _ = writeln!(out, "    \"{}\": {v}{trailing}", json_escape(k));
    }
    let _ = writeln!(out, "  }},");

    let _ = writeln!(out, "  \"tool_usage\": [");
    for (idx, t) in report.tool_usage.iter().enumerate() {
        let trailing = if idx + 1 < report.tool_usage.len() {
            ","
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "    {{\"tool_id\": {}, \"name\": \"{}\", \"side_effect_class\": \"{}\", \"dispatched\": {}, \"succeeded\": {}, \"failed\": {}, \"policy_blocked\": {}, \"pruned_bytes\": {}, \"net_tokens_saved\": {}}}{trailing}",
            t.tool_id,
            json_escape(&t.name),
            json_escape(&t.side_effect_class),
            t.dispatched,
            t.succeeded,
            t.failed,
            t.policy_blocked,
            t.pruned_bytes,
            t.net_tokens_saved
        );
    }
    let _ = writeln!(out, "  ]");
    let _ = write!(out, "}}");
    out
}

fn json_escape(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(escaped, "\\u{:04x}", c as u32);
            }
            c => escaped.push(c),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_stats_help_prints_usage() {
        let out = cmd_trace_stats(&["--help".to_string()]).expect("help should succeed");
        assert!(out.contains("taut trace-stats"));
        assert!(out.contains("--bundle"));
        assert!(out.contains("--format"));
    }

    #[test]
    fn trace_stats_rejects_unknown_format() {
        let err = cmd_trace_stats(&[
            "trace.ndjson".to_string(),
            "--format".to_string(),
            "csv".to_string(),
        ])
        .expect_err("unknown format must fail");
        assert!(err.contains("unknown format 'csv'"));
    }

    #[test]
    fn aggregate_traces_handles_empty_slice() {
        let report = aggregate_traces(&[], None);
        assert_eq!(report.trace_count, 0);
        assert_eq!(report.escape_rate, 0.0);
        assert_eq!(report.pruning_efficiency, 0.0);
    }
}
