use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::TautBundle;
use taut_router::RouterConfig;
use taut_runtime::{
    idle_context_overhead, parse_side_effect_class, ExecutionStatus, HarnessConfig, RuntimeError,
    StateMachineExecutor, ToolPolicy, TraceEventKind,
};

use crate::runtime_cmd::{OfflineSimCoProcessor, OfflineSimEscapeHandler, OfflineSimToolExecutor};

const TEST_USAGE: &str = "\
USAGE:
    taut test <BUNDLE.taut> --suite <CASES.jsonl> [OPTIONS]

OPTIONS:
    -s, --suite <FILE>           Path to JSONL declarative smoke-test suite (required)
    --deny-side-effect <CLASS>   Block tools with side-effect class at runtime (repeatable)
    --allow-tool <NAME>          Restrict runtime execution to explicit tool allowlist (repeatable)
    --ambiguity-margin <FLOAT>   Minimum top-1/top-2 routing margin in 0.0..=1.0 (default: 0.05)
    --max-retries <N>            Maximum bounded retries per node (default: 2)
    --max-steps <N>              Maximum executed graph steps per case (default: 32)
    --fail-fast                  Stop executing remaining cases after the first failure
    --json                       Emit machine-readable JSON test suite report
    -h, --help                   Print help information";

#[derive(Debug, Clone, PartialEq, Eq)]
struct SmokeTestCase {
    line: usize,
    name: String,
    query: String,
    expect_status: Option<String>,
    expect_node: Option<u32>,
    expect_final_node: Option<u32>,
    expect_path: Option<Vec<u32>>,
    expect_registers: Vec<String>,
    expect_register_contains: BTreeMap<String, String>,
    expect_tools: Vec<String>,
    forbid_tools: Vec<String>,
    expect_blocked_tool: Option<String>,
    max_steps: Option<usize>,
    max_prompt_tokens: Option<usize>,
}

#[derive(Debug, Clone)]
struct CaseOutcome {
    index: usize,
    line: usize,
    name: String,
    passed: bool,
    status: String,
    entry_node: Option<u32>,
    final_node: Option<u32>,
    visited_nodes: Vec<u32>,
    dispatched_tools: Vec<String>,
    blocked_tools: Vec<String>,
    registers_written: Vec<String>,
    steps: usize,
    prompt_tokens: usize,
    pruned_tokens: usize,
    routing_llm_tokens: usize,
    failures: Vec<String>,
}

#[derive(Debug, Clone)]
struct SuiteReport {
    bundle_name: String,
    bundle_version: String,
    total_cases: usize,
    executed_cases: usize,
    passed_cases: usize,
    failed_cases: usize,
    skipped_cases: usize,
    idle_context_tokens: usize,
    total_routing_llm_tokens: usize,
    total_prompt_tokens: usize,
    total_pruned_tokens: usize,
    cases: Vec<CaseOutcome>,
}

/// Executes `taut test <BUNDLE.taut> --suite <CASES.jsonl> [OPTIONS]`.
pub fn cmd_test(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(TEST_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut suite_path: Option<PathBuf> = None;
    let mut cfg = HarnessConfig::default();
    let mut ambiguity_margin: Option<f32> = None;
    let mut tool_policy = ToolPolicy::default();
    let mut fail_fast = false;
    let mut json_mode = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "-s" | "--suite" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --suite".to_string())?;
                suite_path = Some(PathBuf::from(val));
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
            "--ambiguity-margin" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --ambiguity-margin".to_string())?;
                ambiguity_margin = Some(parse_unit_f32("--ambiguity-margin", val)?);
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
            "--fail-fast" => {
                fail_fast = true;
            }
            "--json" => {
                json_mode = true;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut test'"));
            }
            path => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{path}' for 'taut test'"
                    ));
                }
                bundle_path = Some(PathBuf::from(path));
            }
        }
        i += 1;
    }

    let bpath =
        bundle_path.ok_or_else(|| "taut test requires a <BUNDLE.taut> file path".to_string())?;
    let spath =
        suite_path.ok_or_else(|| "taut test requires -s/--suite <CASES.jsonl>".to_string())?;

    let raw_bundle = fs::read(&bpath)
        .map_err(|err| format!("failed to read bundle '{}': {err}", bpath.display()))?;
    let bundle = TautBundle::decode(&raw_bundle)
        .map_err(|err| format!("invalid bundle '{}': {err}", bpath.display()))?;

    let raw_suite = fs::read_to_string(&spath)
        .map_err(|err| format!("failed to read suite '{}': {err}", spath.display()))?;
    let cases = parse_suite_jsonl(&raw_suite)?;

    let router_cfg = match ambiguity_margin {
        Some(margin) => RouterConfig::new(margin).map_err(|err| err.to_string())?,
        None => RouterConfig::default(),
    };
    let executor = StateMachineExecutor::with_router_config(&bundle, cfg, router_cfg)
        .map_err(|err| format!("failed to initialize runtime executor: {err}"))?
        .with_tool_policy(tool_policy);

    let report = run_suite(&bundle, &executor, &cases, fail_fast)?;
    let rendered = if json_mode {
        render_json(&report)
    } else {
        render_human(&report)
    };

    if report.failed_cases == 0 {
        Ok(rendered)
    } else {
        Err(format!(
            "{rendered}\n\nsmoke-test suite failed ({}/{} case(s) failed)",
            report.failed_cases, report.total_cases
        ))
    }
}

fn run_suite(
    bundle: &TautBundle,
    executor: &StateMachineExecutor<'_>,
    cases: &[SmokeTestCase],
    fail_fast: bool,
) -> Result<SuiteReport, String> {
    let tool_names_by_id: BTreeMap<u32, String> = bundle
        .tools()
        .tools()
        .iter()
        .map(|tool| (tool.tool_id, tool.name.clone()))
        .collect();

    let mut passed_cases = 0usize;
    let mut failed_cases = 0usize;
    let mut total_routing_llm_tokens = 0usize;
    let mut total_prompt_tokens = 0usize;
    let mut total_pruned_tokens = 0usize;
    let mut outcomes = Vec::with_capacity(cases.len());

    for (idx, case) in cases.iter().enumerate() {
        let mut coprocessor = OfflineSimCoProcessor;
        let mut tool_executor = OfflineSimToolExecutor::from_bundle(bundle);
        let mut escape_handler = OfflineSimEscapeHandler;

        let (
            status,
            entry_node,
            final_node,
            visited_nodes,
            dispatched_tools,
            blocked_tools,
            registers_map,
            steps,
            prompt_tokens,
            pruned_tokens,
            routing_llm_tokens,
        ) = match executor.run_turn_with_escape(
            &case.query,
            &mut coprocessor,
            &mut tool_executor,
            &mut escape_handler,
        ) {
            Ok(exec) => {
                let status = match &exec.status {
                    ExecutionStatus::Completed { .. } => "completed",
                    ExecutionStatus::Escalated { .. } => "escalated",
                    ExecutionStatus::Escaped { .. } => "escaped",
                }
                .to_string();
                let visited_nodes: Vec<u32> = exec.steps.iter().map(|s| s.node_id).collect();
                let entry_node = exec
                    .entry_node_id
                    .or_else(|| visited_nodes.first().copied());
                let final_node = visited_nodes.last().copied();
                let (dispatched, blocked) =
                    collect_trace_tools(&exec.trace.events, &tool_names_by_id);
                let registers_map: BTreeMap<String, String> = exec
                    .registers
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect();
                (
                    status,
                    entry_node,
                    final_node,
                    visited_nodes,
                    dispatched,
                    blocked,
                    registers_map,
                    exec.steps.len(),
                    exec.trace.budget.total_prompt_tokens,
                    exec.trace.budget.total_pruned_tokens,
                    exec.trace.budget.routing_llm_tokens,
                )
            }
            Err(RuntimeError::ToolPolicyViolation { node_id, trace, .. }) => {
                let (dispatched, blocked) = collect_trace_tools(&trace.events, &tool_names_by_id);
                let visited_nodes: Vec<u32> = trace
                    .events
                    .iter()
                    .filter_map(|ev| match ev.kind {
                        TraceEventKind::NodeExecuted { node_id, .. } => Some(node_id),
                        _ => None,
                    })
                    .collect();
                let entry_node = visited_nodes.first().copied().or(Some(node_id));
                let final_node = Some(node_id);
                (
                    "policy_blocked".to_string(),
                    entry_node,
                    final_node,
                    visited_nodes,
                    dispatched,
                    blocked,
                    BTreeMap::new(),
                    trace
                        .events
                        .iter()
                        .filter(|ev| matches!(ev.kind, TraceEventKind::NodeExecuted { .. }))
                        .count(),
                    trace.budget.total_prompt_tokens,
                    trace.budget.total_pruned_tokens,
                    trace.budget.routing_llm_tokens,
                )
            }
            Err(other) => {
                return Err(format!(
                    "case '{}' (line {}) failed with runtime error: {other}",
                    case.name, case.line
                ));
            }
        };

        total_routing_llm_tokens += routing_llm_tokens;
        total_prompt_tokens += prompt_tokens;
        total_pruned_tokens += pruned_tokens;

        let failures = evaluate_assertions(
            case,
            &status,
            entry_node,
            final_node,
            &visited_nodes,
            &dispatched_tools,
            &blocked_tools,
            &registers_map,
            steps,
            prompt_tokens,
        );

        let passed = failures.is_empty();
        if passed {
            passed_cases += 1;
        } else {
            failed_cases += 1;
        }

        let registers_written: Vec<String> = registers_map.keys().cloned().collect();
        outcomes.push(CaseOutcome {
            index: idx + 1,
            line: case.line,
            name: case.name.clone(),
            passed,
            status,
            entry_node,
            final_node,
            visited_nodes,
            dispatched_tools,
            blocked_tools,
            registers_written,
            steps,
            prompt_tokens,
            pruned_tokens,
            routing_llm_tokens,
            failures,
        });

        if fail_fast && !passed {
            break;
        }
    }

    let executed_cases = outcomes.len();
    let skipped_cases = cases.len().saturating_sub(executed_cases);

    Ok(SuiteReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_cases: cases.len(),
        executed_cases,
        passed_cases,
        failed_cases,
        skipped_cases,
        idle_context_tokens: idle_context_overhead(),
        total_routing_llm_tokens,
        total_prompt_tokens,
        total_pruned_tokens,
        cases: outcomes,
    })
}

fn collect_trace_tools(
    events: &[taut_runtime::TraceEvent],
    tool_names_by_id: &BTreeMap<u32, String>,
) -> (Vec<String>, Vec<String>) {
    let mut dispatched = Vec::new();
    let mut blocked = Vec::new();
    for event in events {
        match &event.kind {
            TraceEventKind::ToolDispatched { tool_id, .. } => {
                let name = tool_names_by_id
                    .get(tool_id)
                    .cloned()
                    .unwrap_or_else(|| format!("tool#{tool_id}"));
                dispatched.push(name);
            }
            TraceEventKind::ToolPolicyBlocked { tool_name, .. } => {
                blocked.push(tool_name.clone());
            }
            _ => {}
        }
    }
    (dispatched, blocked)
}

#[allow(clippy::too_many_arguments)]
fn evaluate_assertions(
    case: &SmokeTestCase,
    status: &str,
    entry_node: Option<u32>,
    final_node: Option<u32>,
    visited_nodes: &[u32],
    dispatched_tools: &[String],
    blocked_tools: &[String],
    registers_map: &BTreeMap<String, String>,
    steps: usize,
    prompt_tokens: usize,
) -> Vec<String> {
    let mut failures = Vec::new();

    if let Some(ref expected) = case.expect_status {
        if status != expected {
            failures.push(format!("expected status '{expected}', got '{status}'"));
        }
    }
    if let Some(expected_node) = case.expect_node {
        if entry_node != Some(expected_node) {
            failures.push(format!(
                "expected entry node #{expected_node}, got {entry_node:?}"
            ));
        }
    }
    if let Some(expected_final) = case.expect_final_node {
        if final_node != Some(expected_final) {
            failures.push(format!(
                "expected final node #{expected_final}, got {final_node:?}"
            ));
        }
    }
    if let Some(ref expected_path) = case.expect_path {
        if visited_nodes != expected_path.as_slice() {
            failures.push(format!(
                "expected node path {expected_path:?}, got {visited_nodes:?}"
            ));
        }
    }

    for reg in &case.expect_registers {
        if !registers_map.contains_key(reg) {
            let present: Vec<&String> = registers_map.keys().collect();
            failures.push(format!(
                "expected register '{reg}' to be written, present registers: {present:?}"
            ));
        }
    }

    for (reg, needle) in &case.expect_register_contains {
        match registers_map.get(reg) {
            Some(val) => {
                if !val.contains(needle.as_str()) {
                    failures.push(format!(
                        "expected register '{reg}' to contain '{needle}', got '{val}'"
                    ));
                }
            }
            None => {
                failures.push(format!(
                    "expected register '{reg}' containing '{needle}', but register was not written"
                ));
            }
        }
    }

    let dispatched_set: BTreeSet<&str> = dispatched_tools.iter().map(String::as_str).collect();
    for tool in &case.expect_tools {
        if !dispatched_set.contains(tool.as_str()) {
            failures.push(format!(
                "expected tool '{tool}' to be dispatched, dispatched tools: {dispatched_tools:?}"
            ));
        }
    }

    for tool in &case.forbid_tools {
        if dispatched_set.contains(tool.as_str()) {
            failures.push(format!("forbidden tool '{tool}' was dispatched"));
        }
    }

    if let Some(ref expected_blocked) = case.expect_blocked_tool {
        if !blocked_tools.iter().any(|b| b == expected_blocked) {
            failures.push(format!(
                "expected tool '{expected_blocked}' to be blocked by policy, blocked tools: {blocked_tools:?}"
            ));
        }
    }

    if let Some(limit) = case.max_steps {
        if steps > limit {
            failures.push(format!("step count {steps} exceeded max_steps {limit}"));
        }
    }

    if let Some(limit) = case.max_prompt_tokens {
        if prompt_tokens > limit {
            failures.push(format!(
                "prompt tokens {prompt_tokens} exceeded max_prompt_tokens {limit}"
            ));
        }
    }

    failures
}

fn render_human(report: &SuiteReport) -> String {
    let mut out = String::new();
    let verdict = if report.failed_cases == 0 {
        "PASS"
    } else {
        "FAIL"
    };
    let _ = writeln!(
        out,
        "Taut Smoke-Test Suite [{verdict}] - {} v{}",
        report.bundle_name, report.bundle_version
    );
    let _ = writeln!(
        out,
        "Cases: {}/{} passed, {} failed, {} skipped",
        report.passed_cases, report.total_cases, report.failed_cases, report.skipped_cases
    );
    let _ = writeln!(
        out,
        "Budgets: idle_context_tokens={}, routing_llm_tokens={}, prompt_tokens={}, pruned_tokens={}",
        report.idle_context_tokens,
        report.total_routing_llm_tokens,
        report.total_prompt_tokens,
        report.total_pruned_tokens
    );

    for c in &report.cases {
        let tag = if c.passed { "PASS" } else { "FAIL" };
        let node_str = c
            .entry_node
            .map(|n| format!("#{n}"))
            .unwrap_or_else(|| "none".to_string());
        let tools_str = if c.dispatched_tools.is_empty() {
            "none".to_string()
        } else {
            c.dispatched_tools.join(",")
        };
        let regs_str = if c.registers_written.is_empty() {
            "none".to_string()
        } else {
            c.registers_written.join(",")
        };
        let _ = writeln!(
            out,
            "  [{tag}] #{index} {name} (line {line}): status={status} node={node_str} steps={steps} tools=[{tools_str}] registers=[{regs_str}]",
            index = c.index,
            name = c.name,
            line = c.line,
            status = c.status,
            steps = c.steps,
        );
        for f in &c.failures {
            let _ = writeln!(out, "         - {f}");
        }
    }

    out.trim_end_matches('\n').to_string()
}

fn render_json(report: &SuiteReport) -> String {
    let mut out = String::new();
    out.push('{');
    let _ = write!(
        out,
        "\"bundle_name\":{},\"bundle_version\":{},\"passed_all\":{},\"total_cases\":{},\"executed_cases\":{},\"passed_cases\":{},\"failed_cases\":{},\"skipped_cases\":{},\"idle_context_tokens\":{},\"total_routing_llm_tokens\":{},\"total_prompt_tokens\":{},\"total_pruned_tokens\":{},\"cases\":[",
        json_str(&report.bundle_name),
        json_str(&report.bundle_version),
        report.failed_cases == 0,
        report.total_cases,
        report.executed_cases,
        report.passed_cases,
        report.failed_cases,
        report.skipped_cases,
        report.idle_context_tokens,
        report.total_routing_llm_tokens,
        report.total_prompt_tokens,
        report.total_pruned_tokens,
    );

    for (idx, c) in report.cases.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let entry_json = c
            .entry_node
            .map(|n| n.to_string())
            .unwrap_or_else(|| "null".to_string());
        let final_json = c
            .final_node
            .map(|n| n.to_string())
            .unwrap_or_else(|| "null".to_string());
        let _ = write!(
            out,
            "{{\"index\":{},\"line\":{},\"name\":{},\"passed\":{},\"status\":{},\"entry_node\":{},\"final_node\":{},\"visited_nodes\":{},\"dispatched_tools\":{},\"blocked_tools\":{},\"registers_written\":{},\"steps\":{},\"prompt_tokens\":{},\"pruned_tokens\":{},\"routing_llm_tokens\":{},\"failures\":{}}}",
            c.index,
            c.line,
            json_str(&c.name),
            c.passed,
            json_str(&c.status),
            entry_json,
            final_json,
            json_u32_array(&c.visited_nodes),
            json_str_array(&c.dispatched_tools),
            json_str_array(&c.blocked_tools),
            json_str_array(&c.registers_written),
            c.steps,
            c.prompt_tokens,
            c.pruned_tokens,
            c.routing_llm_tokens,
            json_str_array(&c.failures),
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

fn json_str_array(items: &[String]) -> String {
    let mut out = String::from("[");
    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&json_str(item));
    }
    out.push(']');
    out
}

fn json_u32_array(items: &[u32]) -> String {
    let mut out = String::from("[");
    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{item}");
    }
    out.push(']');
    out
}

fn parse_unit_f32(flag: &str, raw: &str) -> Result<f32, String> {
    let parsed = raw
        .parse::<f32>()
        .map_err(|_| format!("invalid {flag} '{raw}'"))?;
    if !parsed.is_finite() || !(0.0..=1.0).contains(&parsed) {
        return Err(format!("{flag} must be finite and within 0.0..=1.0"));
    }
    Ok(parsed)
}

fn parse_suite_jsonl(raw: &str) -> Result<Vec<SmokeTestCase>, String> {
    let mut cases = Vec::new();

    for (idx, raw_line) in raw.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
            continue;
        }
        let mut parser = MiniJsonParser::new(trimmed);
        let value = parser
            .parse_value()
            .map_err(|e| format!("suite line {line_no}: {e}"))?;
        parser
            .expect_eof()
            .map_err(|e| format!("suite line {line_no}: {e}"))?;

        let obj = match value {
            JsonVal::Object(map) => map,
            _ => {
                return Err(format!(
                    "suite line {line_no}: each JSONL test case must be a JSON object"
                ));
            }
        };

        let mut query: Option<String> = None;
        let mut name: Option<String> = None;
        let mut expect_status: Option<String> = None;
        let mut expect_node: Option<u32> = None;
        let mut expect_final_node: Option<u32> = None;
        let mut expect_path: Option<Vec<u32>> = None;
        let mut expect_registers: Vec<String> = Vec::new();
        let mut expect_register_contains: BTreeMap<String, String> = BTreeMap::new();
        let mut expect_tools: Vec<String> = Vec::new();
        let mut forbid_tools: Vec<String> = Vec::new();
        let mut expect_blocked_tool: Option<String> = None;
        let mut max_steps: Option<usize> = None;
        let mut max_prompt_tokens: Option<usize> = None;

        for (key, val) in obj {
            match key.as_str() {
                "query" => {
                    let s = expect_string(line_no, "query", val)?;
                    if s.trim().is_empty() {
                        return Err(format!("suite line {line_no}: 'query' must not be empty"));
                    }
                    query = Some(s);
                }
                "name" => {
                    let s = expect_string(line_no, "name", val)?;
                    if s.trim().is_empty() {
                        return Err(format!("suite line {line_no}: 'name' must not be empty"));
                    }
                    name = Some(s);
                }
                "expect_status" => {
                    let s = expect_string(line_no, "expect_status", val)?;
                    if !matches!(
                        s.as_str(),
                        "completed" | "escalated" | "escaped" | "policy_blocked"
                    ) {
                        return Err(format!(
                            "suite line {line_no}: invalid expect_status '{s}' (expected completed, escalated, escaped, or policy_blocked)"
                        ));
                    }
                    expect_status = Some(s);
                }
                "expect_node" => {
                    expect_node = Some(expect_u32(line_no, "expect_node", val)?);
                }
                "expect_final_node" => {
                    expect_final_node = Some(expect_u32(line_no, "expect_final_node", val)?);
                }
                "expect_path" => {
                    expect_path = Some(expect_u32_vec(line_no, "expect_path", val)?);
                }
                "expect_register" => {
                    let reg = expect_string(line_no, "expect_register", val)?;
                    expect_registers.push(reg);
                }
                "expect_registers" => {
                    expect_registers.extend(expect_string_vec(line_no, "expect_registers", val)?);
                }
                "expect_register_contains" => {
                    let map = expect_string_map(line_no, "expect_register_contains", val)?;
                    expect_register_contains.extend(map);
                }
                "expect_tool" => {
                    let tool = expect_string(line_no, "expect_tool", val)?;
                    expect_tools.push(tool);
                }
                "expect_tools" => {
                    expect_tools.extend(expect_string_vec(line_no, "expect_tools", val)?);
                }
                "forbid_tools" => {
                    forbid_tools.extend(expect_string_vec(line_no, "forbid_tools", val)?);
                }
                "expect_blocked_tool" => {
                    expect_blocked_tool = Some(expect_string(line_no, "expect_blocked_tool", val)?);
                }
                "max_steps" => {
                    max_steps = Some(expect_usize(line_no, "max_steps", val)?);
                }
                "max_prompt_tokens" => {
                    max_prompt_tokens = Some(expect_usize(line_no, "max_prompt_tokens", val)?);
                }
                other => {
                    return Err(format!(
                        "suite line {line_no}: unknown test-case field '{other}'"
                    ));
                }
            }
        }

        let query =
            query.ok_or_else(|| format!("suite line {line_no}: missing required 'query' field"))?;
        let case_index = cases.len() + 1;
        cases.push(SmokeTestCase {
            line: line_no,
            name: name.unwrap_or_else(|| format!("case-{case_index}")),
            query,
            expect_status,
            expect_node,
            expect_final_node,
            expect_path,
            expect_registers,
            expect_register_contains,
            expect_tools,
            forbid_tools,
            expect_blocked_tool,
            max_steps,
            max_prompt_tokens,
        });
    }

    if cases.is_empty() {
        return Err("smoke-test suite contains no test cases".to_string());
    }
    Ok(cases)
}

#[derive(Debug, Clone)]
enum JsonVal {
    Str(String),
    Int(u64),
    Bool,
    Null,
    Array(Vec<JsonVal>),
    Object(BTreeMap<String, JsonVal>),
}

struct MiniJsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> MiniJsonParser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn expect_eof(&mut self) -> Result<(), String> {
        self.skip_ws();
        if self.pos == self.bytes.len() {
            Ok(())
        } else {
            Err(format!("unexpected trailing input at byte {}", self.pos))
        }
    }

    fn parse_value(&mut self) -> Result<JsonVal, String> {
        self.skip_ws();
        if self.pos >= self.bytes.len() {
            return Err("unexpected end of JSON input".to_string());
        }
        match self.bytes[self.pos] {
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b'"' => self.parse_string().map(JsonVal::Str),
            b'0'..=b'9' => self.parse_uint().map(JsonVal::Int),
            b't' => self.parse_literal(b"true", JsonVal::Bool),
            b'f' => self.parse_literal(b"false", JsonVal::Bool),
            b'n' => self.parse_literal(b"null", JsonVal::Null),
            other => Err(format!(
                "unexpected byte '{}' at position {}",
                other as char, self.pos
            )),
        }
    }

    fn parse_literal(&mut self, lit: &[u8], val: JsonVal) -> Result<JsonVal, String> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(val)
        } else {
            Err(format!("invalid JSON literal at position {}", self.pos))
        }
    }

    fn parse_uint(&mut self) -> Result<u64, String> {
        let start = self.pos;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| "invalid UTF-8 in integer".to_string())?;
        s.parse::<u64>()
            .map_err(|_| format!("invalid unsigned integer '{s}'"))
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if self.bytes.get(self.pos) != Some(&b'"') {
            return Err(format!("expected '\"' at position {}", self.pos));
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = *self
                    .bytes
                    .get(self.pos)
                    .ok_or_else(|| "unterminated string escape".to_string())?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'b' => out.push('\x08'),
                    b'f' => out.push('\x0c'),
                    other => {
                        return Err(format!("unsupported escape sequence '\\{}'", other as char));
                    }
                }
            } else {
                let rest = std::str::from_utf8(&self.bytes[self.pos..])
                    .map_err(|_| "invalid UTF-8 in JSON string".to_string())?;
                let ch = rest
                    .chars()
                    .next()
                    .ok_or_else(|| "unterminated JSON string".to_string())?;
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        Err("unterminated JSON string".to_string())
    }

    fn parse_array(&mut self) -> Result<JsonVal, String> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b']') {
            self.pos += 1;
            return Ok(JsonVal::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(&b',') => {
                    self.pos += 1;
                }
                Some(&b']') => {
                    self.pos += 1;
                    return Ok(JsonVal::Array(items));
                }
                _ => {
                    return Err(format!(
                        "expected ',' or ']' in array at position {}",
                        self.pos
                    ));
                }
            }
        }
    }

    fn parse_object(&mut self) -> Result<JsonVal, String> {
        self.pos += 1; // '{'
        let mut map = BTreeMap::new();
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b'}') {
            self.pos += 1;
            return Ok(JsonVal::Object(map));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.bytes.get(self.pos) != Some(&b':') {
                return Err(format!(
                    "expected ':' after key '{key}' at position {}",
                    self.pos
                ));
            }
            self.pos += 1;
            let val = self.parse_value()?;
            map.insert(key, val);
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(&b',') => {
                    self.pos += 1;
                }
                Some(&b'}') => {
                    self.pos += 1;
                    return Ok(JsonVal::Object(map));
                }
                _ => {
                    return Err(format!(
                        "expected ',' or '}}' in object at position {}",
                        self.pos
                    ));
                }
            }
        }
    }
}

fn expect_string(line: usize, field: &str, val: JsonVal) -> Result<String, String> {
    match val {
        JsonVal::Str(s) => Ok(s),
        _ => Err(format!("suite line {line}: '{field}' must be a string")),
    }
}

fn expect_u32(line: usize, field: &str, val: JsonVal) -> Result<u32, String> {
    match val {
        JsonVal::Int(n) => u32::try_from(n)
            .map_err(|_| format!("suite line {line}: '{field}' integer out of u32 range")),
        _ => Err(format!(
            "suite line {line}: '{field}' must be an unsigned integer"
        )),
    }
}

fn expect_usize(line: usize, field: &str, val: JsonVal) -> Result<usize, String> {
    match val {
        JsonVal::Int(n) => usize::try_from(n)
            .map_err(|_| format!("suite line {line}: '{field}' integer out of usize range")),
        _ => Err(format!(
            "suite line {line}: '{field}' must be an unsigned integer"
        )),
    }
}

fn expect_u32_vec(line: usize, field: &str, val: JsonVal) -> Result<Vec<u32>, String> {
    match val {
        JsonVal::Array(arr) => arr
            .into_iter()
            .map(|item| expect_u32(line, field, item))
            .collect(),
        _ => Err(format!(
            "suite line {line}: '{field}' must be an array of unsigned integers"
        )),
    }
}

fn expect_string_vec(line: usize, field: &str, val: JsonVal) -> Result<Vec<String>, String> {
    match val {
        JsonVal::Array(arr) => arr
            .into_iter()
            .map(|item| expect_string(line, field, item))
            .collect(),
        _ => Err(format!(
            "suite line {line}: '{field}' must be an array of strings"
        )),
    }
}

fn expect_string_map(
    line: usize,
    field: &str,
    val: JsonVal,
) -> Result<BTreeMap<String, String>, String> {
    match val {
        JsonVal::Object(map) => {
            let mut out = BTreeMap::new();
            for (k, v) in map {
                out.insert(k, expect_string(line, field, v)?);
            }
            Ok(out)
        }
        _ => Err(format!(
            "suite line {line}: '{field}' must be a JSON object of string values"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_declarative_jsonl_suite_with_comments_and_assertions() {
        let suite = r#"
# Smoke-test cases
{"name":"deploy-check","query":"deploy service","expect_status":"completed","expect_node":0,"expect_final_node":1,"expect_path":[0,1],"expect_register":"deploy_id","expect_tools":["run_deploy"],"forbid_tools":["delete_db"],"max_steps":4}
{"query":"unknown topic","expect_status":"escalated","expect_register_contains":{"summary":"ok"}}
"#;
        let cases = parse_suite_jsonl(suite).expect("suite should parse");
        assert_eq!(cases.len(), 2);
        assert_eq!(cases[0].name, "deploy-check");
        assert_eq!(cases[0].expect_node, Some(0));
        assert_eq!(cases[0].expect_final_node, Some(1));
        assert_eq!(cases[0].expect_path, Some(vec![0, 1]));
        assert_eq!(cases[0].expect_registers, vec!["deploy_id"]);
        assert_eq!(cases[0].expect_tools, vec!["run_deploy"]);
        assert_eq!(cases[0].forbid_tools, vec!["delete_db"]);
        assert_eq!(cases[1].name, "case-2");
        assert_eq!(
            cases[1]
                .expect_register_contains
                .get("summary")
                .map(String::as_str),
            Some("ok")
        );
    }

    #[test]
    fn rejects_unknown_fields_and_invalid_status() {
        let bad_field = r#"{"query":"hi","expect_nodes":0}"#;
        let err = parse_suite_jsonl(bad_field).expect_err("unknown field must fail");
        assert!(err.contains("unknown test-case field 'expect_nodes'"));

        let bad_status = r#"{"query":"hi","expect_status":"maybe"}"#;
        let err = parse_suite_jsonl(bad_status).expect_err("invalid status must fail");
        assert!(err.contains("invalid expect_status"));
    }

    #[test]
    fn evaluate_assertions_reports_node_register_and_tool_mismatches() {
        let case = SmokeTestCase {
            line: 1,
            name: "mismatch".to_string(),
            query: "check".to_string(),
            expect_status: Some("completed".to_string()),
            expect_node: Some(0),
            expect_final_node: Some(1),
            expect_path: Some(vec![0, 1]),
            expect_registers: vec!["missing_reg".to_string()],
            expect_register_contains: BTreeMap::from([(
                "present_reg".to_string(),
                "expected-needle".to_string(),
            )]),
            expect_tools: vec!["required_tool".to_string()],
            forbid_tools: vec!["bad_tool".to_string()],
            expect_blocked_tool: Some("blocked_tool".to_string()),
            max_steps: Some(1),
            max_prompt_tokens: Some(10),
        };
        let regs = BTreeMap::from([("present_reg".to_string(), "actual-value".to_string())]);
        let failures = evaluate_assertions(
            &case,
            "escalated",
            Some(2),
            Some(2),
            &[2],
            &["bad_tool".to_string()],
            &[],
            &regs,
            2,
            25,
        );
        assert_eq!(failures.len(), 11);
    }
}
