use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use taut_format::TautBundle;
use taut_router::{local_routing_llm_tokens, QuantizedRouter, RouteDecision, RouterConfig};
use taut_runtime::{
    estimate_tokens, idle_context_overhead, parse_side_effect_class, CoProcessor,
    CoProcessorResponse, EscapeHandler, EscapeRequest, EscapeResolution, ExecutionStatus,
    HarnessConfig, NodeRequest, RuntimeError, ScopedTool, StateMachineExecutor,
    ToolExecutionResult, ToolExecutor, ToolPolicy,
};

/// Executes `taut route <BUNDLE.taut> --query <TEXT> [OPTIONS]`.
pub fn cmd_route(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(route_usage().to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut query: Option<String> = None;
    let mut top_k: usize = 3;
    let mut ambiguity_margin: Option<f32> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-q" | "--query" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --query".to_string())?;
                query = Some(val.clone());
            }
            "--top-k" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --top-k".to_string())?;
                top_k = val
                    .parse()
                    .map_err(|_| format!("invalid --top-k '{val}': expected positive integer"))?;
                if top_k == 0 {
                    return Err("--top-k must be >= 1".to_string());
                }
            }
            "--ambiguity-margin" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --ambiguity-margin".to_string())?;
                ambiguity_margin = Some(parse_unit_float("--ambiguity-margin", val)?);
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut route'"));
            }
            path => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{path}' for 'taut route'"
                    ));
                }
                bundle_path = Some(PathBuf::from(path));
            }
        }
        i += 1;
    }

    let path =
        bundle_path.ok_or_else(|| "taut route requires a <BUNDLE.taut> file path".to_string())?;
    let query_text = query.ok_or_else(|| "taut route requires -q/--query <TEXT>".to_string())?;

    let raw = fs::read(&path)
        .map_err(|err| format!("failed to read bundle '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let router_cfg = match ambiguity_margin {
        Some(margin) => RouterConfig::new(margin).map_err(|err| err.to_string())?,
        None => RouterConfig::default(),
    };
    let router = QuantizedRouter::from_bundle_with_config(&bundle, router_cfg)
        .map_err(|err| format!("failed to initialize local router: {err}"))?;

    let start = Instant::now();
    let trace = router
        .route_hierarchical_with_trace(&query_text, top_k)
        .map_err(|err| format!("routing failed: {err}"))?;
    let elapsed_us = start.elapsed().as_micros();

    let mut out = String::new();
    let _ = writeln!(out, "TAUT LOCAL ROUTING DIAGNOSTICS: {}", path.display());
    let _ = writeln!(
        out,
        "  Bundle: {} v{} | Query: \"{}\"",
        bundle.metadata().bundle_name,
        bundle.metadata().bundle_version,
        query_text
    );
    let _ = writeln!(
        out,
        "  Latency: {} us | Idle context: {} tokens | Routing LLM tokens: {}",
        elapsed_us,
        idle_context_overhead(),
        trace.llm_tokens_used
    );

    match trace.final_decision {
        RouteDecision::Matched {
            target_node_id,
            confidence,
        } => {
            if let Some(node) = bundle.graph().get(target_node_id) {
                let shard_tokens = bundle
                    .shards()
                    .get(node.shard_id)
                    .map(|s| s.token_count)
                    .unwrap_or(0);
                let _ = writeln!(
                    out,
                    "  Decision: MATCHED node #{} (confidence {:.4}, shard #{} [{} tokens], {} scoped tool(s))",
                    target_node_id,
                    confidence,
                    node.shard_id,
                    shard_tokens,
                    node.tool_ids.len()
                );
            } else {
                let _ = writeln!(
                    out,
                    "  Decision: MATCHED node #{} (confidence {:.4})",
                    target_node_id, confidence
                );
            }
        }
        RouteDecision::EscapeHatch { reason } => {
            let _ = writeln!(out, "  Decision: ESCAPE_HATCH (reason: {reason:?})");
        }
    }

    let _ = writeln!(out, "\nROUTING HOPS ({} total)", trace.hops.len());
    for (hop_idx, hop) in trace.hops.iter().enumerate() {
        let scope_label = match hop.scope_node_id {
            None => "root".to_string(),
            Some(id) => format!("scope node #{id}"),
        };
        let _ = writeln!(
            out,
            "  Hop #{hop_idx} [{scope_label}]: {:?}",
            hop.trace.decision
        );
        if hop.trace.candidates.is_empty() {
            let _ = writeln!(out, "    (no candidates in scope)");
        } else {
            for (rank, cand) in hop.trace.candidates.iter().enumerate() {
                let _ = writeln!(
                    out,
                    "    {}. node #{} | score={:.4} | min_conf={:.2} | priority={}",
                    rank + 1,
                    cand.target_node_id,
                    cand.score,
                    cand.min_confidence,
                    cand.priority
                );
            }
        }
    }

    Ok(out.trim_end().to_string())
}

/// Executes `taut run <BUNDLE.taut> --query <TEXT> [OPTIONS]`.
pub fn cmd_run(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(run_usage().to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut query: Option<String> = None;
    let mut show_trace = false;
    let mut trace_out: Option<PathBuf> = None;
    let mut cfg = HarnessConfig::default();
    let mut ambiguity_margin: Option<f32> = None;
    let mut tool_policy = ToolPolicy::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-q" | "--query" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --query".to_string())?;
                query = Some(val.clone());
            }
            "--trace" => {
                show_trace = true;
            }
            "--trace-out" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --trace-out".to_string())?;
                trace_out = Some(PathBuf::from(val));
            }
            "--no-prune" => {
                cfg.prune_on_transition = false;
            }
            "--max-retries" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-retries".to_string())?;
                cfg.max_node_retries = val
                    .parse()
                    .map_err(|_| format!("invalid --max-retries '{val}': expected u8"))?;
            }
            "--max-steps" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-steps".to_string())?;
                cfg.max_steps = val
                    .parse()
                    .map_err(|_| format!("invalid --max-steps '{val}': expected usize"))?;
            }
            "--ambiguity-margin" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --ambiguity-margin".to_string())?;
                ambiguity_margin = Some(parse_unit_float("--ambiguity-margin", val)?);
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
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut run'"));
            }
            path => {
                if bundle_path.is_some() {
                    return Err(format!("unexpected extra argument '{path}' for 'taut run'"));
                }
                bundle_path = Some(PathBuf::from(path));
            }
        }
        i += 1;
    }

    let path =
        bundle_path.ok_or_else(|| "taut run requires a <BUNDLE.taut> file path".to_string())?;
    let query_text = query.ok_or_else(|| "taut run requires -q/--query <TEXT>".to_string())?;

    let raw = fs::read(&path)
        .map_err(|err| format!("failed to read bundle '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let router_cfg = match ambiguity_margin {
        Some(margin) => RouterConfig::new(margin).map_err(|err| err.to_string())?,
        None => RouterConfig::default(),
    };
    let executor = StateMachineExecutor::with_router_config(&bundle, cfg, router_cfg)
        .map_err(|err| format!("failed to initialize runtime executor: {err}"))?
        .with_tool_policy(tool_policy);

    let mut coprocessor = OfflineSimCoProcessor;
    let mut tool_executor = OfflineSimToolExecutor::from_bundle(&bundle);
    let mut escape_handler = OfflineSimEscapeHandler;

    let report = match executor.run_turn_with_escape(
        &query_text,
        &mut coprocessor,
        &mut tool_executor,
        &mut escape_handler,
    ) {
        Ok(report) => report,
        Err(err) => {
            if let RuntimeError::ToolPolicyViolation { ref trace, .. } = err {
                if let Some(ref dest) = trace_out {
                    write_trace_file(dest, trace)?;
                }
            }
            return Err(format!("harness execution failed: {err}"));
        }
    };

    let legacy = LegacyComparison::compute(&bundle, &report);

    let mut out = String::new();
    let _ = writeln!(out, "TAUT DETERMINISTIC HARNESS RUN: {}", path.display());
    let _ = writeln!(
        out,
        "  Bundle: {} v{} | Query: \"{}\"",
        bundle.metadata().bundle_name,
        bundle.metadata().bundle_version,
        query_text
    );

    match &report.status {
        ExecutionStatus::Completed {
            final_node_id,
            output,
        } => {
            let _ = writeln!(out, "  Status: COMPLETED (final node #{final_node_id})");
            let _ = writeln!(out, "  Output: {output}");
        }
        ExecutionStatus::Escalated {
            trigger,
            output,
            escalation_tokens,
        } => {
            let _ = writeln!(
                out,
                "  Status: ESCALATED ({}; {} escalation tokens)",
                trigger.diagnostic(),
                escalation_tokens
            );
            let _ = writeln!(out, "  Output: {output}");
        }
        ExecutionStatus::Escaped {
            trigger,
            action,
            last_output,
        } => {
            let _ = writeln!(
                out,
                "  Status: ESCAPED ({}; action: {action:?})",
                trigger.diagnostic()
            );
            if let Some(text) = last_output {
                let _ = writeln!(out, "  Last output: {text}");
            }
        }
    }

    let budget = &report.trace.budget;
    let _ = writeln!(
        out,
        "\nEXECUTION BUDGET ({} step(s), {} local routing LLM tokens, {} idle tokens)",
        report.steps.len(),
        local_routing_llm_tokens(),
        budget.idle_context_tokens
    );
    let _ = writeln!(
        out,
        "  Shard tokens: {} | JIT prompt tokens: {} | Escalation tokens: {}",
        budget.total_shard_tokens, budget.total_prompt_tokens, budget.escalation_llm_tokens
    );
    let _ = writeln!(
        out,
        "  Dynamic pruning: {} event(s), {} bytes dropped, {} raw tokens pruned, {} net tokens saved",
        report.pruning_stats.pruned_events,
        budget.total_pruned_bytes,
        budget.total_pruned_tokens,
        budget.net_pruning_tokens_saved
    );

    let _ = writeln!(
        out,
        "\nLEGACY SKILL.MD / MCP COMPARISON (estimated baseline)"
    );
    let _ = writeln!(
        out,
        "  Idle context overhead:   Legacy {} tokens  vs  Taut {} tokens (100.0% idle reduction)",
        legacy.legacy_idle_tokens, budget.idle_context_tokens
    );
    let _ = writeln!(
        out,
        "  Turn context footprint:  Legacy {} tokens  vs  Taut {} tokens (saved {} tokens, {:.1}% reduction)",
        legacy.legacy_turn_tokens,
        legacy.taut_turn_tokens,
        legacy.tokens_saved,
        legacy.reduction_pct
    );

    if let Some(dest) = trace_out {
        write_trace_file(&dest, &report.trace)?;
    }

    if show_trace {
        let _ = writeln!(out, "\nTRACE (NDJSON)");
        out.push_str(report.trace.to_json_lines().trim_end());
    }

    Ok(out.trim_end().to_string())
}

fn write_trace_file(
    dest: &std::path::Path,
    trace: &taut_runtime::ExecutionTrace,
) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| {
                format!(
                    "failed to create trace directory '{}': {err}",
                    parent.display()
                )
            })?;
        }
    }
    fs::write(dest, trace.to_json_lines().as_bytes())
        .map_err(|err| format!("failed to write trace to '{}': {err}", dest.display()))
}

struct LegacyComparison {
    legacy_idle_tokens: usize,
    legacy_turn_tokens: usize,
    taut_turn_tokens: usize,
    tokens_saved: usize,
    reduction_pct: f64,
}

impl LegacyComparison {
    fn compute(bundle: &TautBundle, report: &taut_runtime::ExecutionReport) -> Self {
        // Legacy SKILL.md + MCP catalogs inject all skill prose and all tool schemas up front on every turn.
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
                estimate_tokens(&t.name)
                    + estimate_tokens(&String::from_utf8_lossy(&t.compact_schema))
            })
            .sum();
        let skill_prose_overhead = bundle.metadata().skill_names.len() * 140;
        let mcp_wrapper_overhead = bundle.tools().tools().len() * 85;
        let legacy_idle_tokens =
            all_shard_tokens + all_tool_tokens + skill_prose_overhead + mcp_wrapper_overhead;

        let step_multiplier = report.steps.len().max(1);
        let legacy_turn_tokens =
            legacy_idle_tokens * step_multiplier + report.trace.budget.total_pruned_tokens;
        let taut_turn_tokens =
            report.trace.budget.total_prompt_tokens + report.trace.budget.escalation_llm_tokens;
        let tokens_saved = legacy_turn_tokens.saturating_sub(taut_turn_tokens);
        let reduction_pct = if legacy_turn_tokens == 0 {
            0.0
        } else {
            (tokens_saved as f64 / legacy_turn_tokens as f64) * 100.0
        };

        Self {
            legacy_idle_tokens,
            legacy_turn_tokens,
            taut_turn_tokens,
            tokens_saved,
            reduction_pct,
        }
    }
}

/// Deterministic offline co-processor used by `taut run` for local harness verification.
pub(crate) struct OfflineSimCoProcessor;

impl CoProcessor for OfflineSimCoProcessor {
    fn step(&mut self, request: &NodeRequest) -> Result<CoProcessorResponse, RuntimeError> {
        if let Some(tool) = request.scoped_tools.first() {
            let args = format!(
                r#"{{"query":"{}","node_id":{}}}"#,
                request.user_input.replace('"', "'"),
                request.node_id
            );
            Ok(CoProcessorResponse::text(format!(
                "Executed scoped tool '{}' on node #{}",
                tool.name, request.node_id
            ))
            .with_confidence(0.95)
            .with_tool_call(tool.tool_id, args))
        } else {
            let reg_summary = if request.registers.is_empty() {
                "no registers".to_string()
            } else {
                request
                    .registers
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            Ok(CoProcessorResponse::text(format!(
                "Completed node #{} deterministically ({reg_summary})",
                request.node_id
            ))
            .with_confidence(0.95))
        }
    }
}

/// Deterministic offline tool simulator that emits verbose raw tool payloads (to demonstrate
/// dynamic context pruning) alongside compact extracted registers.
pub(crate) struct OfflineSimToolExecutor {
    writes_by_tool: BTreeMap<u32, Vec<String>>,
}

impl OfflineSimToolExecutor {
    pub(crate) fn from_bundle(bundle: &TautBundle) -> Self {
        let mut writes_by_tool: BTreeMap<u32, Vec<String>> = BTreeMap::new();
        for node in bundle.graph().nodes() {
            for &tool_id in &node.tool_ids {
                writes_by_tool
                    .entry(tool_id)
                    .or_default()
                    .extend(node.register_writes.iter().cloned());
            }
        }
        Self { writes_by_tool }
    }
}

impl ToolExecutor for OfflineSimToolExecutor {
    fn execute(
        &mut self,
        tool: &ScopedTool,
        arguments: &str,
    ) -> Result<ToolExecutionResult, RuntimeError> {
        let verbose_raw = format!(
            "RAW_TOOL_TRACE tool={} args={} {}",
            tool.name,
            arguments,
            "telemetry_frame status=ok latency_ms=11 payload_chunk=0xdeadbeef ".repeat(24)
        );
        let mut result = ToolExecutionResult::success(tool.tool_id, verbose_raw);
        if let Some(writes) = self.writes_by_tool.get(&tool.tool_id) {
            for reg in writes {
                result = result.with_extracted_register(reg.as_str(), format!("sim_{reg}_ok"));
            }
        }
        Ok(result)
    }
}

/// Deterministic offline escape handler used by `taut run` when a turn escalates.
pub(crate) struct OfflineSimEscapeHandler;

impl EscapeHandler for OfflineSimEscapeHandler {
    fn handle_escape(&mut self, request: &EscapeRequest) -> Result<EscapeResolution, RuntimeError> {
        Ok(EscapeResolution::new(
            format!(
                "Escalated to broader LLM reasoning ({})",
                request.diagnostic
            ),
            240,
        ))
    }
}

fn parse_unit_float(flag: &str, raw: &str) -> Result<f32, String> {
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

fn route_usage() -> &'static str {
    "\
USAGE:
    taut route <BUNDLE.taut> --query <TEXT> [OPTIONS]

OPTIONS:
    -q, --query <TEXT>               User query to route locally at 0 LLM tokens (required)
    --top-k <N>                      Number of ranked candidates to display per hop (default: 3)
    --ambiguity-margin <FLOAT>       Minimum top-1/top-2 margin in 0.0..=1.0 (default: 0.05)"
}

fn run_usage() -> &'static str {
    "\
USAGE:
    taut run <BUNDLE.taut> --query <TEXT> [OPTIONS]

OPTIONS:
    -q, --query <TEXT>               User query to execute through the deterministic harness (required)
    --trace                          Append structured NDJSON execution trace log
    --max-retries <N>                Maximum bounded retries per node (default: 2)
    --max-steps <N>                  Maximum executed graph steps per turn (default: 32)
    --ambiguity-margin <FLOAT>       Minimum top-1/top-2 routing margin in 0.0..=1.0 (default: 0.05)
    --deny-side-effect <CLASS>       Block tools with side-effect class at runtime (repeatable)
    --allow-tool <NAME>              Restrict runtime execution to explicit tool name allowlist (repeatable)
    --no-prune                       Disable immediate raw tool-output pruning (for benchmarking)"
}
