use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::TautBundle;
use taut_router::RouterConfig;
use taut_runtime::{
    estimate_tokens, idle_context_overhead, parse_side_effect_class, CoProcessor,
    CoProcessorResponse, ExecutionStatus, HarnessConfig, NodeRequest, RuntimeError,
    StateMachineExecutor, ToolPolicy,
};

use crate::runtime_cmd::{OfflineSimCoProcessor, OfflineSimEscapeHandler, OfflineSimToolExecutor};

const SIM_USAGE: &str = "\
USAGE:
    taut sim <BUNDLE.taut> --script <TURNS.jsonl> [OPTIONS]

OPTIONS:
    -s, --script <FILE>          Path to JSONL multi-turn session script (required)
    --max-retries <N>            Maximum bounded retries per node (default: 2)
    --max-steps <N>              Maximum executed graph steps per turn (default: 32)
    --ambiguity-margin <FLOAT>   Minimum top-1/top-2 routing margin in 0.0..=1.0 (default: 0.05)
    --deny-side-effect <CLASS>   Block tools with side-effect class at runtime (repeatable)
    --allow-tool <NAME>          Restrict runtime execution to explicit tool allowlist (repeatable)
    --max-escape-rate <FLOAT>    Fail if escape/escalation rate exceeds threshold in 0.0..=1.0
    --json                       Emit machine-readable JSON session simulation report
    -h, --help                   Print help information";

#[derive(Debug, Clone, PartialEq, Eq)]
struct ScriptTurn {
    line: usize,
    query: String,
    expect_status: Option<String>,
    expect_node: Option<u32>,
}

#[derive(Debug, Clone)]
struct TurnOutcome {
    turn_index: usize,
    status: String,
    routed_node: Option<u32>,
    steps: usize,
    prompt_tokens: usize,
    pruned_tokens: usize,
    escalation_tokens: usize,
    legacy_tokens: usize,
    taut_tokens: usize,
    registers_written: Vec<String>,
    isolated_on_entry: bool,
}

#[derive(Debug, Clone)]
struct SessionReport {
    bundle_name: String,
    bundle_version: String,
    total_turns: usize,
    completed_turns: usize,
    escalated_turns: usize,
    escaped_turns: usize,
    policy_blocked_turns: usize,
    escape_rate: f64,
    idle_context_tokens: usize,
    total_routing_llm_tokens: usize,
    total_prompt_tokens: usize,
    total_pruned_tokens: usize,
    total_escalation_tokens: usize,
    legacy_total_tokens: usize,
    taut_total_tokens: usize,
    tokens_saved: usize,
    reduction_pct: f64,
    register_isolation_verified: bool,
    turns: Vec<TurnOutcome>,
    violations: Vec<String>,
}

/// Co-processor wrapper that observes the initial register state on step 0 of each turn
/// to verify strict cross-turn register isolation.
struct IsolationSpyCoProcessor {
    inner: OfflineSimCoProcessor,
    step_seen: usize,
    initial_registers: BTreeSet<String>,
}

impl IsolationSpyCoProcessor {
    fn new() -> Self {
        Self {
            inner: OfflineSimCoProcessor,
            step_seen: 0,
            initial_registers: BTreeSet::new(),
        }
    }
}

impl CoProcessor for IsolationSpyCoProcessor {
    fn step(&mut self, request: &NodeRequest) -> Result<CoProcessorResponse, RuntimeError> {
        if self.step_seen == 0 {
            for key in request.registers.keys() {
                self.initial_registers.insert(key.clone());
            }
        }
        self.step_seen += 1;
        self.inner.step(request)
    }
}

/// Executes `taut sim <BUNDLE.taut> --script <TURNS.jsonl> [OPTIONS]`.
pub fn cmd_sim(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(SIM_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut script_path: Option<PathBuf> = None;
    let mut cfg = HarnessConfig::default();
    let mut ambiguity_margin: Option<f32> = None;
    let mut tool_policy = ToolPolicy::default();
    let mut max_escape_rate: Option<f64> = None;
    let mut json_mode = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-s" | "--script" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --script".to_string())?;
                script_path = Some(PathBuf::from(val));
            }
            "--max-retries" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-retries".to_string())?;
                cfg.max_node_retries = val
                    .parse::<u8>()
                    .map_err(|_| format!("invalid --max-retries '{val}'"))?;
            }
            "--max-steps" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-steps".to_string())?;
                cfg.max_steps = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --max-steps '{val}'"))?;
            }
            "--ambiguity-margin" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --ambiguity-margin".to_string())?;
                ambiguity_margin = Some(parse_unit_f32("--ambiguity-margin", val)?);
            }
            "--deny-side-effect" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --deny-side-effect".to_string())?;
                let class = parse_side_effect_class(val)?;
                tool_policy.deny_side_effect(class);
            }
            "--allow-tool" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --allow-tool".to_string())?;
                if val.trim().is_empty() {
                    return Err("--allow-tool must not be empty".to_string());
                }
                tool_policy.allow_tool(val.clone());
            }
            "--max-escape-rate" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-escape-rate".to_string())?;
                max_escape_rate = Some(parse_unit_f64("--max-escape-rate", val)?);
            }
            "--json" => {
                json_mode = true;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut sim'"));
            }
            path => {
                if bundle_path.is_some() {
                    return Err(format!("unexpected extra argument '{path}' for 'taut sim'"));
                }
                bundle_path = Some(PathBuf::from(path));
            }
        }
        i += 1;
    }

    let bpath =
        bundle_path.ok_or_else(|| "taut sim requires a <BUNDLE.taut> file path".to_string())?;
    let spath =
        script_path.ok_or_else(|| "taut sim requires -s/--script <TURNS.jsonl>".to_string())?;

    let raw_bundle = fs::read(&bpath)
        .map_err(|err| format!("failed to read bundle '{}': {err}", bpath.display()))?;
    let bundle = TautBundle::decode(&raw_bundle)
        .map_err(|err| format!("invalid bundle '{}': {err}", bpath.display()))?;

    let raw_script = fs::read_to_string(&spath)
        .map_err(|err| format!("failed to read script '{}': {err}", spath.display()))?;
    let script_turns = parse_script_jsonl(&raw_script)?;

    let router_cfg = match ambiguity_margin {
        Some(margin) => RouterConfig::new(margin).map_err(|err| err.to_string())?,
        None => RouterConfig::default(),
    };
    let executor = StateMachineExecutor::with_router_config(&bundle, cfg, router_cfg)
        .map_err(|err| format!("failed to initialize runtime executor: {err}"))?
        .with_tool_policy(tool_policy);

    let report = run_session(&bundle, &executor, &script_turns, max_escape_rate)?;
    let rendered = if json_mode {
        render_json(&report)
    } else {
        render_human(&report)
    };

    if report.violations.is_empty() {
        Ok(rendered)
    } else {
        Err(format!(
            "{rendered}\n\nsimulation gate failed ({} violation(s))",
            report.violations.len()
        ))
    }
}

fn run_session(
    bundle: &TautBundle,
    executor: &StateMachineExecutor<'_>,
    script_turns: &[ScriptTurn],
    max_escape_rate: Option<f64>,
) -> Result<SessionReport, String> {
    let legacy_idle = compute_legacy_idle_tokens(bundle);

    let mut completed_turns = 0usize;
    let mut escalated_turns = 0usize;
    let mut escaped_turns = 0usize;
    let mut policy_blocked_turns = 0usize;
    let mut total_routing_llm_tokens = 0usize;
    let mut total_prompt_tokens = 0usize;
    let mut total_pruned_tokens = 0usize;
    let mut total_escalation_tokens = 0usize;
    let mut legacy_total_tokens = 0usize;
    let mut taut_total_tokens = 0usize;
    let mut prior_written_registers: BTreeSet<String> = BTreeSet::new();
    let mut register_isolation_verified = true;
    let mut turns = Vec::with_capacity(script_turns.len());
    let mut violations = Vec::new();

    for (idx, turn) in script_turns.iter().enumerate() {
        let mut coprocessor = IsolationSpyCoProcessor::new();
        let mut tool_executor = OfflineSimToolExecutor::from_bundle(bundle);
        let mut escape_handler = OfflineSimEscapeHandler;

        let outcome = match executor.run_turn_with_escape(
            &turn.query,
            &mut coprocessor,
            &mut tool_executor,
            &mut escape_handler,
        ) {
            Ok(exec) => {
                let status_str = match &exec.status {
                    ExecutionStatus::Completed { .. } => {
                        completed_turns += 1;
                        "completed"
                    }
                    ExecutionStatus::Escalated { .. } => {
                        escalated_turns += 1;
                        "escalated"
                    }
                    ExecutionStatus::Escaped { .. } => {
                        escaped_turns += 1;
                        "escaped"
                    }
                };

                let routed_node = exec.steps.first().map(|s| s.node_id);
                let steps = exec.steps.len();
                let prompt_tokens = exec.trace.budget.total_prompt_tokens;
                let pruned_tokens = exec.trace.budget.total_pruned_tokens;
                let escalation_tokens = exec.trace.budget.escalation_llm_tokens;
                let routing_tokens = exec.trace.budget.routing_llm_tokens;
                let legacy_tokens = legacy_idle * steps.max(1) + pruned_tokens;
                let taut_tokens = prompt_tokens + escalation_tokens;

                total_routing_llm_tokens += routing_tokens;
                total_prompt_tokens += prompt_tokens;
                total_pruned_tokens += pruned_tokens;
                total_escalation_tokens += escalation_tokens;
                legacy_total_tokens += legacy_tokens;
                taut_total_tokens += taut_tokens;

                let mut regs: Vec<String> =
                    exec.registers.iter().map(|(k, _)| k.to_string()).collect();
                regs.sort();

                let isolated_on_entry = coprocessor.initial_registers.is_empty()
                    && coprocessor
                        .initial_registers
                        .is_disjoint(&prior_written_registers);
                if !isolated_on_entry {
                    register_isolation_verified = false;
                    violations.push(format!(
                        "turn {} (line {}): register isolation violated; leaked initial registers {:?}",
                        idx + 1,
                        turn.line,
                        coprocessor.initial_registers
                    ));
                }

                for key in &regs {
                    prior_written_registers.insert(key.clone());
                }

                TurnOutcome {
                    turn_index: idx + 1,
                    status: status_str.to_string(),
                    routed_node,
                    steps,
                    prompt_tokens,
                    pruned_tokens,
                    escalation_tokens,
                    legacy_tokens,
                    taut_tokens,
                    registers_written: regs,
                    isolated_on_entry,
                }
            }
            Err(RuntimeError::ToolPolicyViolation { node_id, trace, .. }) => {
                policy_blocked_turns += 1;
                let prompt_tokens = trace.budget.total_prompt_tokens;
                let pruned_tokens = trace.budget.total_pruned_tokens;
                let escalation_tokens = trace.budget.escalation_llm_tokens;
                let routing_tokens = trace.budget.routing_llm_tokens;
                let legacy_tokens = legacy_idle + pruned_tokens;
                let taut_tokens = prompt_tokens + escalation_tokens;

                total_routing_llm_tokens += routing_tokens;
                total_prompt_tokens += prompt_tokens;
                total_pruned_tokens += pruned_tokens;
                total_escalation_tokens += escalation_tokens;
                legacy_total_tokens += legacy_tokens;
                taut_total_tokens += taut_tokens;

                let isolated_on_entry = coprocessor.initial_registers.is_empty();
                if !isolated_on_entry {
                    register_isolation_verified = false;
                    violations.push(format!(
                        "turn {} (line {}): register isolation violated before policy block",
                        idx + 1,
                        turn.line
                    ));
                }

                TurnOutcome {
                    turn_index: idx + 1,
                    status: "policy_blocked".to_string(),
                    routed_node: Some(node_id),
                    steps: coprocessor.step_seen,
                    prompt_tokens,
                    pruned_tokens,
                    escalation_tokens,
                    legacy_tokens,
                    taut_tokens,
                    registers_written: Vec::new(),
                    isolated_on_entry,
                }
            }
            Err(other) => {
                return Err(format!(
                    "turn {} (line {}) failed with runtime error: {other}",
                    idx + 1,
                    turn.line
                ));
            }
        };

        if let Some(ref expected) = turn.expect_status {
            if outcome.status != *expected {
                violations.push(format!(
                    "turn {} (line {}): expected status '{}', got '{}'",
                    idx + 1,
                    turn.line,
                    expected,
                    outcome.status
                ));
            }
        }
        if let Some(expected_node) = turn.expect_node {
            if outcome.routed_node != Some(expected_node) {
                violations.push(format!(
                    "turn {} (line {}): expected routed node #{}, got {:?}",
                    idx + 1,
                    turn.line,
                    expected_node,
                    outcome.routed_node
                ));
            }
        }

        turns.push(outcome);
    }

    let total_turns = turns.len();
    let escape_rate = if total_turns == 0 {
        0.0
    } else {
        (escalated_turns + escaped_turns) as f64 / total_turns as f64
    };

    if let Some(limit) = max_escape_rate {
        if escape_rate > limit {
            violations.push(format!(
                "escape rate {:.3} exceeds --max-escape-rate {:.3}",
                escape_rate, limit
            ));
        }
    }

    let tokens_saved = legacy_total_tokens.saturating_sub(taut_total_tokens);
    let reduction_pct = if legacy_total_tokens == 0 {
        0.0
    } else {
        (tokens_saved as f64 / legacy_total_tokens as f64) * 100.0
    };

    Ok(SessionReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_turns,
        completed_turns,
        escalated_turns,
        escaped_turns,
        policy_blocked_turns,
        escape_rate,
        idle_context_tokens: idle_context_overhead(),
        total_routing_llm_tokens,
        total_prompt_tokens,
        total_pruned_tokens,
        total_escalation_tokens,
        legacy_total_tokens,
        taut_total_tokens,
        tokens_saved,
        reduction_pct,
        register_isolation_verified,
        turns,
        violations,
    })
}

fn compute_legacy_idle_tokens(bundle: &TautBundle) -> usize {
    let all_shard_tokens: usize = bundle
        .shards()
        .shards()
        .iter()
        .map(|s| usize::from(s.token_count))
        .sum();
    let all_tool_tokens: usize = bundle
        .tools()
        .tools()
        .iter()
        .map(|t| {
            estimate_tokens(&t.name) + estimate_tokens(&String::from_utf8_lossy(&t.compact_schema))
        })
        .sum();
    let skill_prose_overhead = bundle.metadata().skill_names.len() * 140;
    let mcp_wrapper_overhead = bundle.tools().tools().len() * 85;
    all_shard_tokens + all_tool_tokens + skill_prose_overhead + mcp_wrapper_overhead
}

fn parse_script_jsonl(content: &str) -> Result<Vec<ScriptTurn>, String> {
    let mut turns = Vec::new();
    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
            continue;
        }
        if !trimmed.starts_with('{') || !trimmed.ends_with('}') {
            return Err(format!(
                "script line {line_no}: expected JSON object per line"
            ));
        }
        let query = extract_json_string(trimmed, "query")
            .ok_or_else(|| format!("script line {line_no}: missing string field 'query'"))?;
        if query.trim().is_empty() {
            return Err(format!("script line {line_no}: 'query' must not be empty"));
        }
        let expect_status = extract_json_string(trimmed, "expect_status");
        if let Some(ref st) = expect_status {
            match st.as_str() {
                "completed" | "escalated" | "escaped" | "policy_blocked" => {}
                other => {
                    return Err(format!(
                        "script line {line_no}: invalid expect_status '{other}' (expected completed, escalated, escaped, or policy_blocked)"
                    ));
                }
            }
        }
        let expect_node = extract_json_u32(trimmed, "expect_node")?;

        turns.push(ScriptTurn {
            line: line_no,
            query,
            expect_status,
            expect_node,
        });
    }

    if turns.is_empty() {
        return Err("script contains no turns".to_string());
    }
    Ok(turns)
}

fn extract_json_string(obj: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let key_pos = obj.find(&needle)?;
    let after_key = &obj[key_pos + needle.len()..];
    let colon_pos = after_key.find(':')?;
    let rest = after_key[colon_pos + 1..].trim_start();
    if !rest.starts_with('"') {
        return None;
    }
    let mut out = String::new();
    let mut chars = rest[1..].chars();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => return Some(out),
            '\\' => {
                let esc = chars.next()?;
                match esc {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    other => out.push(other),
                }
            }
            c => out.push(c),
        }
    }
    None
}

fn extract_json_u32(obj: &str, key: &str) -> Result<Option<u32>, String> {
    let needle = format!("\"{key}\"");
    let Some(key_pos) = obj.find(&needle) else {
        return Ok(None);
    };
    let after_key = &obj[key_pos + needle.len()..];
    let Some(colon_pos) = after_key.find(':') else {
        return Ok(None);
    };
    let rest = after_key[colon_pos + 1..].trim_start();
    if rest.starts_with("null") {
        return Ok(None);
    }
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return Err(format!("invalid integer value for '{key}' in script"));
    }
    let parsed = digits
        .parse::<u32>()
        .map_err(|_| format!("out-of-range u32 value '{digits}' for '{key}'"))?;
    Ok(Some(parsed))
}

fn render_human(report: &SessionReport) -> String {
    let mut out = String::new();
    let status = if report.violations.is_empty() {
        "PASS"
    } else {
        "FAIL"
    };
    let _ = writeln!(
        out,
        "TAUT MULTI-TURN SIMULATION: {status} ({} v{})",
        report.bundle_name, report.bundle_version
    );
    let _ = writeln!(
        out,
        "Turns: {} total (completed={}, escalated={}, escaped={}, policy_blocked={}) | Escape rate: {:.1}%",
        report.total_turns,
        report.completed_turns,
        report.escalated_turns,
        report.escaped_turns,
        report.policy_blocked_turns,
        report.escape_rate * 100.0
    );
    let _ = writeln!(
        out,
        "Isolation: {} | Idle context: {} tokens | Local routing: {} LLM tokens",
        if report.register_isolation_verified {
            "VERIFIED (0 cross-turn register leaks)"
        } else {
            "VIOLATED"
        },
        report.idle_context_tokens,
        report.total_routing_llm_tokens
    );
    let _ = writeln!(
        out,
        "Aggregate tokens: Legacy {} vs Taut {} (saved {} tokens, {:.1}% reduction | pruned {} raw tool tokens)",
        report.legacy_total_tokens,
        report.taut_total_tokens,
        report.tokens_saved,
        report.reduction_pct,
        report.total_pruned_tokens
    );
    for t in &report.turns {
        let node_label = t
            .routed_node
            .map(|id| format!("node#{id}"))
            .unwrap_or_else(|| "none".to_string());
        let _ = writeln!(
            out,
            "  Turn {}: status={} route={} steps={} prompt={} pruned={} isolated={}",
            t.turn_index,
            t.status,
            node_label,
            t.steps,
            t.prompt_tokens,
            t.pruned_tokens,
            t.isolated_on_entry
        );
    }
    if !report.violations.is_empty() {
        let _ = writeln!(out, "Violations:");
        for v in &report.violations {
            let _ = writeln!(out, "  - {v}");
        }
    }
    out.trim_end().to_string()
}

fn render_json(report: &SessionReport) -> String {
    let mut turns_json = String::new();
    for (idx, t) in report.turns.iter().enumerate() {
        if idx > 0 {
            turns_json.push(',');
        }
        let node_json = t
            .routed_node
            .map(|n| n.to_string())
            .unwrap_or_else(|| "null".to_string());
        let regs_json: Vec<String> = t
            .registers_written
            .iter()
            .map(|r| format!("\"{}\"", escape_json(r)))
            .collect();
        let _ = write!(
            turns_json,
            "{{\"turn\":{},\"status\":\"{}\",\"routed_node\":{},\"steps\":{},\
             \"prompt_tokens\":{},\"pruned_tokens\":{},\"escalation_tokens\":{},\
             \"legacy_tokens\":{},\"taut_tokens\":{},\"isolated_on_entry\":{},\
             \"registers_written\":[{}]}}",
            t.turn_index,
            escape_json(&t.status),
            node_json,
            t.steps,
            t.prompt_tokens,
            t.pruned_tokens,
            t.escalation_tokens,
            t.legacy_tokens,
            t.taut_tokens,
            t.isolated_on_entry,
            regs_json.join(",")
        );
    }

    let violations_json: Vec<String> = report
        .violations
        .iter()
        .map(|v| format!("\"{}\"", escape_json(v)))
        .collect();

    format!(
        "{{\"passed\":{},\"bundle_name\":\"{}\",\"bundle_version\":\"{}\",\
         \"total_turns\":{},\"completed_turns\":{},\"escalated_turns\":{},\"escaped_turns\":{},\
         \"policy_blocked_turns\":{},\"escape_rate\":{:.6},\"idle_context_tokens\":{},\
         \"total_routing_llm_tokens\":{},\"total_prompt_tokens\":{},\"total_pruned_tokens\":{},\
         \"total_escalation_tokens\":{},\"legacy_total_tokens\":{},\"taut_total_tokens\":{},\
         \"tokens_saved\":{},\"reduction_pct\":{:.2},\"register_isolation_verified\":{},\
         \"turns\":[{}],\"violations\":[{}]}}",
        report.violations.is_empty(),
        escape_json(&report.bundle_name),
        escape_json(&report.bundle_version),
        report.total_turns,
        report.completed_turns,
        report.escalated_turns,
        report.escaped_turns,
        report.policy_blocked_turns,
        report.escape_rate,
        report.idle_context_tokens,
        report.total_routing_llm_tokens,
        report.total_prompt_tokens,
        report.total_pruned_tokens,
        report.total_escalation_tokens,
        report.legacy_total_tokens,
        report.taut_total_tokens,
        report.tokens_saved,
        report.reduction_pct,
        report.register_isolation_verified,
        turns_json,
        violations_json.join(",")
    )
}

fn parse_unit_f32(flag: &str, raw: &str) -> Result<f32, String> {
    let val: f32 = raw
        .parse()
        .map_err(|_| format!("invalid {flag} '{raw}': expected float in 0.0..=1.0"))?;
    if !val.is_finite() || !(0.0..=1.0).contains(&val) {
        return Err(format!(
            "invalid {flag} '{raw}': must be finite and within 0.0..=1.0"
        ));
    }
    Ok(val)
}

fn parse_unit_f64(flag: &str, raw: &str) -> Result<f64, String> {
    let val: f64 = raw
        .parse()
        .map_err(|_| format!("invalid {flag} '{raw}': expected float in 0.0..=1.0"))?;
    if !val.is_finite() || !(0.0..=1.0).contains(&val) {
        return Err(format!(
            "invalid {flag} '{raw}': must be finite and within 0.0..=1.0"
        ));
    }
    Ok(val)
}

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_jsonl_script_with_optional_expectations_and_comments() {
        let script = r#"
# Session script
{"query": "refund customer billing invoice", "expect_status": "completed", "expect_node": 1}
{"query": "what is the weather on mars", "expect_status": "escalated"}
"#;
        let turns = parse_script_jsonl(script).expect("parse script");
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].query, "refund customer billing invoice");
        assert_eq!(turns[0].expect_status.as_deref(), Some("completed"));
        assert_eq!(turns[0].expect_node, Some(1));
        assert_eq!(turns[1].expect_status.as_deref(), Some("escalated"));
        assert_eq!(turns[1].expect_node, None);
    }

    #[test]
    fn rejects_empty_or_invalid_script_entries() {
        assert!(parse_script_jsonl("   \n# only comment\n").is_err());
        assert!(parse_script_jsonl(r#"{"query": ""}"#).is_err());
        assert!(parse_script_jsonl(r#"{"query": "hi", "expect_status": "bogus"}"#).is_err());
    }
}
