use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_runtime::{parse_trace_ndjson, ExecutionTrace, TraceEventKind};

const TRACE_ASSERT_USAGE: &str = "\
USAGE:
    taut trace-assert <TRACE.ndjson> [OPTIONS]

OPTIONS:
    --max-prompt-tokens <N>       Fail if total prompt tokens exceed N
    --max-steps <N>               Fail if executed node steps exceed N
    --max-escalation-tokens <N>   Fail if escalation LLM tokens exceed N
    --min-pruning-saved <N>       Fail if net pruning tokens saved is below N
    --forbid-escape               Fail if any EscapeTriggered event occurred
    --forbid-policy-block         Fail if any ToolPolicyBlocked event occurred
    --require-completed           Fail unless TurnFinished reports completed=true
    --json                        Emit deterministic JSON assertion report
    -h, --help                    Print help information";

#[derive(Debug, Clone, Default)]
struct TraceAssertions {
    max_prompt_tokens: Option<usize>,
    max_steps: Option<usize>,
    max_escalation_tokens: Option<usize>,
    min_pruning_saved: Option<usize>,
    forbid_escape: bool,
    forbid_policy_block: bool,
    require_completed: bool,
}

#[derive(Debug, Clone)]
struct TraceAssertReport {
    bundle_name: String,
    idle_context_tokens: usize,
    routing_llm_tokens: usize,
    total_prompt_tokens: usize,
    escalation_llm_tokens: usize,
    net_pruning_tokens_saved: usize,
    node_steps: usize,
    escape_events: usize,
    policy_blocks: usize,
    completed: bool,
    escalated: bool,
    passed: bool,
    violations: Vec<String>,
}

/// Executes `taut trace-assert <TRACE.ndjson> [OPTIONS]`.
pub fn cmd_trace_assert(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(TRACE_ASSERT_USAGE.to_string());
    }

    let mut trace_path: Option<PathBuf> = None;
    let mut cfg = TraceAssertions::default();
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--max-prompt-tokens" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-prompt-tokens".to_string())?;
                cfg.max_prompt_tokens = Some(
                    val.parse::<usize>()
                        .map_err(|_| format!("invalid --max-prompt-tokens '{val}'"))?,
                );
            }
            "--max-steps" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-steps".to_string())?;
                cfg.max_steps = Some(
                    val.parse::<usize>()
                        .map_err(|_| format!("invalid --max-steps '{val}'"))?,
                );
            }
            "--max-escalation-tokens" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-escalation-tokens".to_string())?;
                cfg.max_escalation_tokens = Some(
                    val.parse::<usize>()
                        .map_err(|_| format!("invalid --max-escalation-tokens '{val}'"))?,
                );
            }
            "--min-pruning-saved" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --min-pruning-saved".to_string())?;
                cfg.min_pruning_saved = Some(
                    val.parse::<usize>()
                        .map_err(|_| format!("invalid --min-pruning-saved '{val}'"))?,
                );
            }
            "--forbid-escape" => cfg.forbid_escape = true,
            "--forbid-policy-block" => cfg.forbid_policy_block = true,
            "--require-completed" => cfg.require_completed = true,
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut trace-assert'"));
            }
            positional => {
                if trace_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{positional}' for 'taut trace-assert'"
                    ));
                }
                trace_path = Some(PathBuf::from(positional));
            }
        }
        i += 1;
    }

    let tpath = trace_path
        .ok_or_else(|| "taut trace-assert requires a <TRACE.ndjson> file path".to_string())?;
    let raw = fs::read_to_string(&tpath)
        .map_err(|err| format!("failed to read trace '{}': {err}", tpath.display()))?;
    let trace = parse_trace_ndjson(&raw)
        .map_err(|err| format!("invalid trace '{}': {err}", tpath.display()))?;

    let report = evaluate_trace(&trace, &cfg);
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

fn evaluate_trace(trace: &ExecutionTrace, cfg: &TraceAssertions) -> TraceAssertReport {
    let mut node_steps = 0usize;
    let mut escape_events = 0usize;
    let mut policy_blocks = 0usize;
    let mut completed = false;
    let mut escalated = false;

    for ev in &trace.events {
        match &ev.kind {
            TraceEventKind::NodeExecuted { .. } => node_steps += 1,
            TraceEventKind::EscapeTriggered { .. } => escape_events += 1,
            TraceEventKind::ToolPolicyBlocked { .. } => policy_blocks += 1,
            TraceEventKind::TurnFinished {
                completed: c,
                escalated: e,
                ..
            } => {
                completed = *c;
                escalated = *e;
            }
            _ => {}
        }
    }

    let mut violations: Vec<String> = Vec::new();

    if trace.budget.idle_context_tokens != 0 {
        violations.push(format!(
            "idle_context_tokens={} violates zero-idle-overhead invariant",
            trace.budget.idle_context_tokens
        ));
    }
    if trace.budget.routing_llm_tokens != 0 {
        violations.push(format!(
            "routing_llm_tokens={} violates zero-token local routing invariant",
            trace.budget.routing_llm_tokens
        ));
    }
    if let Some(lim) = cfg.max_prompt_tokens {
        if trace.budget.total_prompt_tokens > lim {
            violations.push(format!(
                "total_prompt_tokens={} exceeds --max-prompt-tokens {lim}",
                trace.budget.total_prompt_tokens
            ));
        }
    }
    if let Some(lim) = cfg.max_steps {
        if node_steps > lim {
            violations.push(format!("node_steps={node_steps} exceeds --max-steps {lim}"));
        }
    }
    if let Some(lim) = cfg.max_escalation_tokens {
        if trace.budget.escalation_llm_tokens > lim {
            violations.push(format!(
                "escalation_llm_tokens={} exceeds --max-escalation-tokens {lim}",
                trace.budget.escalation_llm_tokens
            ));
        }
    }
    if let Some(min_saved) = cfg.min_pruning_saved {
        if trace.budget.net_pruning_tokens_saved < min_saved {
            violations.push(format!(
                "net_pruning_tokens_saved={} is below --min-pruning-saved {min_saved}",
                trace.budget.net_pruning_tokens_saved
            ));
        }
    }
    if cfg.forbid_escape && (escape_events > 0 || escalated) {
        violations.push(format!(
            "escape hatch triggered (escape_events={escape_events}, escalated={escalated}) under --forbid-escape"
        ));
    }
    if cfg.forbid_policy_block && policy_blocks > 0 {
        violations.push(format!(
            "tool policy blocked {policy_blocks} call(s) under --forbid-policy-block"
        ));
    }
    if cfg.require_completed && !completed {
        violations
            .push("turn did not finish with completed=true under --require-completed".to_string());
    }

    let passed = violations.is_empty();
    TraceAssertReport {
        bundle_name: trace.bundle_name.clone(),
        idle_context_tokens: trace.budget.idle_context_tokens,
        routing_llm_tokens: trace.budget.routing_llm_tokens,
        total_prompt_tokens: trace.budget.total_prompt_tokens,
        escalation_llm_tokens: trace.budget.escalation_llm_tokens,
        net_pruning_tokens_saved: trace.budget.net_pruning_tokens_saved,
        node_steps,
        escape_events,
        policy_blocks,
        completed,
        escalated,
        passed,
        violations,
    }
}

fn render_text(r: &TraceAssertReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "taut trace-assert: bundle={} | steps={} | prompt={}tok | saved={}tok | completed={} | verdict={}",
        r.bundle_name,
        r.node_steps,
        r.total_prompt_tokens,
        r.net_pruning_tokens_saved,
        r.completed,
        verdict
    );
    if r.violations.is_empty() {
        out.push_str("  all trace invariants and SLA assertions passed");
    } else {
        for v in &r.violations {
            let _ = writeln!(out, "  - {v}");
        }
    }
    out.trim_end().to_string()
}

fn render_json(r: &TraceAssertReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"idle_context_tokens\":{},\"routing_llm_tokens\":{},\"total_prompt_tokens\":{},\"escalation_llm_tokens\":{},\"net_pruning_tokens_saved\":{},\"node_steps\":{},\"escape_events\":{},\"policy_blocks\":{},\"completed\":{},\"escalated\":{},\"passed\":{},\"violations\":[",
        json_str(&r.bundle_name),
        r.idle_context_tokens,
        r.routing_llm_tokens,
        r.total_prompt_tokens,
        r.escalation_llm_tokens,
        r.net_pruning_tokens_saved,
        r.node_steps,
        r.escape_events,
        r.policy_blocks,
        r.completed,
        r.escalated,
        r.passed,
    );
    for (idx, v) in r.violations.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&json_str(v));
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
    use taut_runtime::TokenBudgetSummary;

    #[test]
    fn zero_overhead_invariants_are_always_checked() {
        let trace = ExecutionTrace {
            bundle_name: "test".to_string(),
            events: Vec::new(),
            budget: TokenBudgetSummary {
                idle_context_tokens: 12,
                routing_llm_tokens: 0,
                total_shard_tokens: 0,
                total_prompt_tokens: 0,
                escalation_llm_tokens: 0,
                total_pruned_bytes: 0,
                total_pruned_tokens: 0,
                total_retained_register_tokens: 0,
                net_pruning_tokens_saved: 0,
            },
        };
        let report = evaluate_trace(&trace, &TraceAssertions::default());
        assert!(!report.passed);
        assert!(report.violations[0].contains("zero-idle-overhead"));
    }
}
