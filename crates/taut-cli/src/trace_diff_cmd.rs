use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_runtime::{parse_trace_ndjson, ExecutionTrace, TraceEventKind};

const TRACE_DIFF_USAGE: &str = "\
USAGE:
    taut trace-diff <BASE.ndjson> <CANDIDATE.ndjson> [OPTIONS]

OPTIONS:
    --max-prompt-delta <N>     Fail if candidate prompt tokens increase by more than N over base
    --fail-on-route-drift      Fail if routed target node sequence differs from base
    --fail-on-new-escape       Fail if candidate introduces new escape-hatch or policy-block events
    --json                     Emit deterministic JSON trace diff report
    -h, --help                 Print help information";

#[derive(Debug, Clone, Default)]
struct TraceDiffGates {
    max_prompt_delta: Option<isize>,
    fail_on_route_drift: bool,
    fail_on_new_escape: bool,
}

#[derive(Debug, Clone)]
struct TraceSummary {
    bundle_name: String,
    routed_targets: Vec<Option<u32>>,
    node_steps: usize,
    total_prompt_tokens: usize,
    net_pruning_saved: usize,
    escape_events: usize,
    policy_blocks: usize,
    completed: bool,
}

#[derive(Debug, Clone)]
struct TraceDiffReport {
    base: TraceSummary,
    cand: TraceSummary,
    delta_steps: isize,
    delta_prompt_tokens: isize,
    delta_pruning_saved: isize,
    route_drifted: bool,
    new_escapes: usize,
    new_policy_blocks: usize,
    passed: bool,
    failures: Vec<String>,
}

/// Executes `taut trace-diff <BASE.ndjson> <CANDIDATE.ndjson> [OPTIONS]`.
pub fn cmd_trace_diff(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(TRACE_DIFF_USAGE.to_string());
    }

    let mut positionals: Vec<PathBuf> = Vec::new();
    let mut gates = TraceDiffGates::default();
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--max-prompt-delta" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-prompt-delta".to_string())?;
                gates.max_prompt_delta = Some(
                    val.parse::<isize>()
                        .map_err(|_| format!("invalid --max-prompt-delta '{val}'"))?,
                );
            }
            "--fail-on-route-drift" => gates.fail_on_route_drift = true,
            "--fail-on-new-escape" => gates.fail_on_new_escape = true,
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut trace-diff'"));
            }
            pos => positionals.push(PathBuf::from(pos)),
        }
        i += 1;
    }

    if positionals.len() != 2 {
        return Err(
            "taut trace-diff requires <BASE.ndjson> and <CANDIDATE.ndjson> positional arguments"
                .to_string(),
        );
    }

    let base_raw = fs::read_to_string(&positionals[0])
        .map_err(|err| format!("failed to read '{}': {err}", positionals[0].display()))?;
    let cand_raw = fs::read_to_string(&positionals[1])
        .map_err(|err| format!("failed to read '{}': {err}", positionals[1].display()))?;

    let base_trace = parse_trace_ndjson(&base_raw)
        .map_err(|err| format!("invalid base trace '{}': {err}", positionals[0].display()))?;
    let cand_trace = parse_trace_ndjson(&cand_raw).map_err(|err| {
        format!(
            "invalid candidate trace '{}': {err}",
            positionals[1].display()
        )
    })?;

    let report = diff_traces(&base_trace, &cand_trace, &gates);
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

fn summarize(trace: &ExecutionTrace) -> TraceSummary {
    let mut routed_targets = Vec::new();
    let mut node_steps = 0usize;
    let mut escape_events = 0usize;
    let mut policy_blocks = 0usize;
    let mut completed = false;

    for ev in &trace.events {
        match &ev.kind {
            TraceEventKind::LocalRoute { target_node_id, .. } => {
                routed_targets.push(*target_node_id);
            }
            TraceEventKind::NodeExecuted { .. } => node_steps += 1,
            TraceEventKind::EscapeTriggered { .. } => escape_events += 1,
            TraceEventKind::ToolPolicyBlocked { .. } => policy_blocks += 1,
            TraceEventKind::TurnFinished { completed: c, .. } => completed = *c,
            _ => {}
        }
    }

    TraceSummary {
        bundle_name: trace.bundle_name.clone(),
        routed_targets,
        node_steps,
        total_prompt_tokens: trace.budget.total_prompt_tokens,
        net_pruning_saved: trace.budget.net_pruning_tokens_saved,
        escape_events,
        policy_blocks,
        completed,
    }
}

fn diff_traces(
    base_trace: &ExecutionTrace,
    cand_trace: &ExecutionTrace,
    gates: &TraceDiffGates,
) -> TraceDiffReport {
    let base = summarize(base_trace);
    let cand = summarize(cand_trace);

    let delta_steps = cand.node_steps as isize - base.node_steps as isize;
    let delta_prompt_tokens = cand.total_prompt_tokens as isize - base.total_prompt_tokens as isize;
    let delta_pruning_saved = cand.net_pruning_saved as isize - base.net_pruning_saved as isize;
    let route_drifted = base.routed_targets != cand.routed_targets;
    let new_escapes = cand.escape_events.saturating_sub(base.escape_events);
    let new_policy_blocks = cand.policy_blocks.saturating_sub(base.policy_blocks);

    let mut failures = Vec::new();
    if let Some(lim) = gates.max_prompt_delta {
        if delta_prompt_tokens > lim {
            failures.push(format!(
                "prompt token regression {:+} exceeds --max-prompt-delta {lim}",
                delta_prompt_tokens
            ));
        }
    }
    if gates.fail_on_route_drift && route_drifted {
        failures.push(format!(
            "routing target drifted: base={:?} vs candidate={:?}",
            base.routed_targets, cand.routed_targets
        ));
    }
    if gates.fail_on_new_escape && (new_escapes > 0 || new_policy_blocks > 0) {
        failures.push(format!(
            "candidate introduced {new_escapes} new escape(s) and {new_policy_blocks} new policy block(s)"
        ));
    }

    let passed = failures.is_empty();
    TraceDiffReport {
        base,
        cand,
        delta_steps,
        delta_prompt_tokens,
        delta_pruning_saved,
        route_drifted,
        new_escapes,
        new_policy_blocks,
        passed,
        failures,
    }
}

fn render_text(r: &TraceDiffReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "taut trace-diff: {} -> {} | verdict={verdict}",
        r.base.bundle_name, r.cand.bundle_name
    );
    let _ = writeln!(
        out,
        "  steps: {} -> {} ({:+}) | prompt_tokens: {} -> {} ({:+}) | pruning_saved: {} -> {} ({:+})",
        r.base.node_steps,
        r.cand.node_steps,
        r.delta_steps,
        r.base.total_prompt_tokens,
        r.cand.total_prompt_tokens,
        r.delta_prompt_tokens,
        r.base.net_pruning_saved,
        r.cand.net_pruning_saved,
        r.delta_pruning_saved,
    );
    let _ = writeln!(
        out,
        "  route_drifted={} | new_escapes={} | new_policy_blocks={} | completed: {} -> {}",
        r.route_drifted, r.new_escapes, r.new_policy_blocks, r.base.completed, r.cand.completed
    );
    for f in &r.failures {
        let _ = writeln!(out, "  FAIL: {f}");
    }
    out.trim_end().to_string()
}

fn render_json(r: &TraceDiffReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"base_bundle\":{},\"candidate_bundle\":{},\"base_steps\":{},\"candidate_steps\":{},\"delta_steps\":{},\"base_prompt_tokens\":{},\"candidate_prompt_tokens\":{},\"delta_prompt_tokens\":{},\"base_pruning_saved\":{},\"candidate_pruning_saved\":{},\"delta_pruning_saved\":{},\"route_drifted\":{},\"new_escapes\":{},\"new_policy_blocks\":{},\"base_completed\":{},\"candidate_completed\":{},\"passed\":{},\"failures\":[",
        json_str(&r.base.bundle_name),
        json_str(&r.cand.bundle_name),
        r.base.node_steps,
        r.cand.node_steps,
        r.delta_steps,
        r.base.total_prompt_tokens,
        r.cand.total_prompt_tokens,
        r.delta_prompt_tokens,
        r.base.net_pruning_saved,
        r.cand.net_pruning_saved,
        r.delta_pruning_saved,
        r.route_drifted,
        r.new_escapes,
        r.new_policy_blocks,
        r.base.completed,
        r.cand.completed,
        r.passed,
    );
    for (idx, f) in r.failures.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&json_str(f));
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
    use taut_runtime::{TokenBudgetSummary, TraceEvent};

    fn make_trace(target: Option<u32>, prompt_tokens: usize) -> ExecutionTrace {
        ExecutionTrace {
            bundle_name: "demo".to_string(),
            events: vec![
                TraceEvent {
                    seq: 0,
                    kind: TraceEventKind::LocalRoute {
                        matched: target.is_some(),
                        target_node_id: target,
                        confidence: Some(0.95),
                        llm_tokens: 0,
                    },
                },
                TraceEvent {
                    seq: 1,
                    kind: TraceEventKind::TurnFinished {
                        final_node_id: target,
                        completed: true,
                        escalated: false,
                    },
                },
            ],
            budget: TokenBudgetSummary {
                idle_context_tokens: 0,
                routing_llm_tokens: 0,
                total_shard_tokens: prompt_tokens,
                total_prompt_tokens: prompt_tokens,
                escalation_llm_tokens: 0,
                total_pruned_bytes: 0,
                total_pruned_tokens: 0,
                total_retained_register_tokens: 0,
                net_pruning_tokens_saved: 0,
            },
        }
    }

    #[test]
    fn diff_detects_route_drift_and_prompt_regression() {
        let base = make_trace(Some(0), 50);
        let cand = make_trace(Some(1), 90);
        let gates = TraceDiffGates {
            max_prompt_delta: Some(20),
            fail_on_route_drift: true,
            fail_on_new_escape: false,
        };
        let r = diff_traces(&base, &cand, &gates);
        assert!(!r.passed);
        assert!(r.route_drifted);
        assert_eq!(r.delta_prompt_tokens, 40);
        assert_eq!(r.failures.len(), 2);
    }
}
