use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::TautBundle;
use taut_router::RouterConfig;
use taut_runtime::{
    parse_trace_ndjson, verify_trace_replay, HarnessConfig, ReplayConfig, ReplayVerification,
    StateMachineExecutor,
};

use crate::runtime_cmd::{OfflineSimCoProcessor, OfflineSimEscapeHandler, OfflineSimToolExecutor};

const REPLAY_USAGE: &str = "\
USAGE:
    taut replay <BUNDLE.taut> --trace <TRACE.ndjson> --query <TEXT> [OPTIONS]

OPTIONS:
    -t, --trace <FILE>           Path to recorded NDJSON ExecutionTrace file (required)
    -q, --query <TEXT>           User query to replay deterministically (required)
    --max-shard-delta <N>        Allowed absolute delta in total shard tokens (default: 0)
    --max-prompt-delta <N>       Allowed absolute delta in total prompt tokens (default: 0)
    --require-same-bundle        Fail if bundle_name differs from recorded trace
    --json                       Emit machine-readable JSON verification report
    -h, --help                   Print help information";

pub fn cmd_replay(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(REPLAY_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut trace_path: Option<PathBuf> = None;
    let mut query: Option<String> = None;
    let mut replay_cfg = ReplayConfig::default();
    let mut json_mode = false;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "-t" | "--trace" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --trace".to_string())?;
                trace_path = Some(PathBuf::from(val));
            }
            "-q" | "--query" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --query".to_string())?;
                query = Some(val.clone());
            }
            "--max-shard-delta" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --max-shard-delta".to_string())?;
                replay_cfg.max_shard_token_delta = val
                    .parse()
                    .map_err(|_| format!("invalid --max-shard-delta '{val}' (expected usize)"))?;
            }
            "--max-prompt-delta" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --max-prompt-delta".to_string())?;
                replay_cfg.max_prompt_token_delta = val
                    .parse()
                    .map_err(|_| format!("invalid --max-prompt-delta '{val}' (expected usize)"))?;
            }
            "--require-same-bundle" => {
                replay_cfg.require_same_bundle_name = true;
            }
            "--json" => {
                json_mode = true;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut replay'"));
            }
            positional => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{positional}' for 'taut replay'"
                    ));
                }
                bundle_path = Some(PathBuf::from(positional));
            }
        }
        idx += 1;
    }

    let b_path =
        bundle_path.ok_or_else(|| "taut replay requires a <BUNDLE.taut> path".to_string())?;
    let t_path =
        trace_path.ok_or_else(|| "taut replay requires -t/--trace <TRACE.ndjson>".to_string())?;
    let query_text = query.ok_or_else(|| "taut replay requires -q/--query <TEXT>".to_string())?;

    let raw_bundle = fs::read(&b_path)
        .map_err(|err| format!("failed to read bundle '{}': {err}", b_path.display()))?;
    let bundle = TautBundle::decode(&raw_bundle)
        .map_err(|err| format!("invalid bundle '{}': {err}", b_path.display()))?;

    let raw_trace = fs::read_to_string(&t_path)
        .map_err(|err| format!("failed to read trace '{}': {err}", t_path.display()))?;
    let expected_trace = parse_trace_ndjson(&raw_trace)
        .map_err(|err| format!("invalid trace '{}': {err}", t_path.display()))?;

    let executor = StateMachineExecutor::with_router_config(
        &bundle,
        HarnessConfig::default(),
        RouterConfig::default(),
    )
    .map_err(|err| format!("failed to initialize runtime executor: {err}"))?;
    let mut coprocessor = OfflineSimCoProcessor;
    let mut tool_executor = OfflineSimToolExecutor::from_bundle(&bundle);
    let mut escape_handler = OfflineSimEscapeHandler;

    let report = executor
        .run_turn_with_escape(
            &query_text,
            &mut coprocessor,
            &mut tool_executor,
            &mut escape_handler,
        )
        .map_err(|err| format!("replay execution failed: {err}"))?;

    let verification = verify_trace_replay(&expected_trace, &report.trace, &replay_cfg);
    let rendered = if json_mode {
        render_json(&verification)
    } else {
        render_human(&verification)
    };

    if verification.passed {
        Ok(rendered)
    } else {
        Err(rendered)
    }
}

fn render_human(v: &ReplayVerification) -> String {
    let mut out = String::new();
    let status = if v.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "TAUT TRACE REPLAY: {status} (expected bundle '{}' -> actual bundle '{}')",
        v.expected_bundle, v.actual_bundle
    );
    let _ = writeln!(
        out,
        "Events: expected {} vs actual {} | Mismatches: {}",
        v.expected_events,
        v.actual_events,
        v.mismatches.len()
    );
    let _ = writeln!(
        out,
        "Budget: idle={}->{} tok | routing={}->{} tok | shard={}->{} tok | prompt={}->{} tok",
        v.expected_budget.idle_context_tokens,
        v.actual_budget.idle_context_tokens,
        v.expected_budget.routing_llm_tokens,
        v.actual_budget.routing_llm_tokens,
        v.expected_budget.total_shard_tokens,
        v.actual_budget.total_shard_tokens,
        v.expected_budget.total_prompt_tokens,
        v.actual_budget.total_prompt_tokens
    );

    if v.mismatches.is_empty() {
        let _ = writeln!(
            out,
            "Result: deterministic routing, state transitions, and token budgets match baseline"
        );
    } else {
        let _ = writeln!(out, "Mismatches:");
        for m in &v.mismatches {
            let _ = writeln!(out, "  [{}] {}", m.category, m.detail);
        }
    }

    out.trim_end().to_string()
}

fn render_json(v: &ReplayVerification) -> String {
    let mismatches = v
        .mismatches
        .iter()
        .map(|m| {
            format!(
                r#"{{"category":"{}","detail":"{}"}}"#,
                m.category,
                escape_json(&m.detail)
            )
        })
        .collect::<Vec<_>>()
        .join(",");

    format!(
        r#"{{"passed":{},"expected_bundle":"{}","actual_bundle":"{}","expected_events":{},"actual_events":{},"idle_context_tokens":{},"routing_llm_tokens":{},"expected_shard_tokens":{},"actual_shard_tokens":{},"expected_prompt_tokens":{},"actual_prompt_tokens":{},"mismatches":[{}]}}"#,
        v.passed,
        escape_json(&v.expected_bundle),
        escape_json(&v.actual_bundle),
        v.expected_events,
        v.actual_events,
        v.actual_budget.idle_context_tokens,
        v.actual_budget.routing_llm_tokens,
        v.expected_budget.total_shard_tokens,
        v.actual_budget.total_shard_tokens,
        v.expected_budget.total_prompt_tokens,
        v.actual_budget.total_prompt_tokens,
        mismatches
    )
}

fn escape_json(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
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
    out
}
