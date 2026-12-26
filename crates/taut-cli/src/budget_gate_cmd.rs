use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS, MAX_SHARD_TOKENS, MAX_TOOLS_PER_NODE};
use taut_router::{local_routing_llm_tokens, QuantizedRouter};

const DEFAULT_ITERATIONS: usize = 100;
const MIN_ITERATIONS: usize = 10;

const BUDGET_GATE_USAGE: &str = "\
USAGE:
    taut budget-gate <BASELINE.taut> <CANDIDATE.taut> [OPTIONS]

OPTIONS:
    --max-token-delta <INT>        Max allowed increase in peak per-node shard tokens (default: 0)
    --max-total-token-delta <INT>  Max allowed increase in total shard tokens across the bundle
    --max-byte-delta <INT>         Max allowed increase in bundle byte footprint
    --max-p99-us <UINT>            Max allowed candidate p99 local routing latency (microseconds)
    --max-p99-delta-us <INT>       Max allowed increase in p99 routing latency (microseconds)
    --iterations <UINT>            Routing benchmark iterations per bundle (default: 100, min: 10)
    --json                         Emit deterministic JSON gate report
    -h, --help                     Print help information";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleMetrics {
    pub path: String,
    pub bundle_name: String,
    pub bundle_version: String,
    pub bytes: usize,
    pub peak_shard_tokens: u16,
    pub total_shard_tokens: usize,
    pub max_tools_per_node: usize,
    pub node_count: usize,
    pub shard_count: usize,
    pub tool_count: usize,
    pub vector_count: usize,
    pub latency_p50_us: u128,
    pub latency_p99_us: u128,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateCheck {
    pub name: String,
    pub passed: bool,
    pub actual: String,
    pub limit: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetGateReport {
    pub passed: bool,
    pub iterations: usize,
    pub idle_context_tokens: usize,
    pub local_routing_llm_tokens: usize,
    pub baseline: BundleMetrics,
    pub candidate: BundleMetrics,
    pub peak_token_delta: i64,
    pub total_token_delta: i64,
    pub byte_delta: i64,
    pub p99_delta_us: i128,
    pub checks: Vec<GateCheck>,
}

struct GateOptions {
    baseline: PathBuf,
    candidate: PathBuf,
    max_token_delta: i64,
    max_total_token_delta: Option<i64>,
    max_byte_delta: Option<i64>,
    max_p99_us: Option<u128>,
    max_p99_delta_us: Option<i128>,
    iterations: usize,
    json_output: bool,
}

/// Executes `taut budget-gate <BASELINE.taut> <CANDIDATE.taut> [OPTIONS]`.
pub fn cmd_budget_gate(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(BUDGET_GATE_USAGE.to_string());
    }

    let opts = parse_args(args)?;

    let base_bytes = fs::read(&opts.baseline)
        .map_err(|e| format!("failed to read baseline '{}': {e}", opts.baseline.display()))?;
    let base_bundle = TautBundle::decode(&base_bytes).map_err(|e| {
        format!(
            "failed to decode baseline '{}': {e}",
            opts.baseline.display()
        )
    })?;

    let cand_bytes = fs::read(&opts.candidate).map_err(|e| {
        format!(
            "failed to read candidate '{}': {e}",
            opts.candidate.display()
        )
    })?;
    let cand_bundle = TautBundle::decode(&cand_bytes).map_err(|e| {
        format!(
            "failed to decode candidate '{}': {e}",
            opts.candidate.display()
        )
    })?;

    let probes = build_probe_queries(&base_bundle, &cand_bundle);
    let baseline = measure_bundle(
        &opts.baseline.display().to_string(),
        &base_bundle,
        base_bytes.len(),
        &probes,
        opts.iterations,
    )?;
    let candidate = measure_bundle(
        &opts.candidate.display().to_string(),
        &cand_bundle,
        cand_bytes.len(),
        &probes,
        opts.iterations,
    )?;

    let report = evaluate_gate(&opts, baseline, candidate);
    let rendered = if opts.json_output {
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

fn parse_args(args: &[String]) -> Result<GateOptions, String> {
    let mut positionals: Vec<PathBuf> = Vec::new();
    let mut max_token_delta: i64 = 0;
    let mut max_total_token_delta: Option<i64> = None;
    let mut max_byte_delta: Option<i64> = None;
    let mut max_p99_us: Option<u128> = None;
    let mut max_p99_delta_us: Option<i128> = None;
    let mut iterations: usize = DEFAULT_ITERATIONS;
    let mut json_output = false;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--max-token-delta" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --max-token-delta".to_string())?;
                max_token_delta = val
                    .parse::<i64>()
                    .map_err(|_| format!("invalid --max-token-delta '{val}' (expected integer)"))?;
            }
            "--max-total-token-delta" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --max-total-token-delta".to_string())?;
                max_total_token_delta = Some(val.parse::<i64>().map_err(|_| {
                    format!("invalid --max-total-token-delta '{val}' (expected integer)")
                })?);
            }
            "--max-byte-delta" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --max-byte-delta".to_string())?;
                max_byte_delta =
                    Some(val.parse::<i64>().map_err(|_| {
                        format!("invalid --max-byte-delta '{val}' (expected integer)")
                    })?);
            }
            "--max-p99-us" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --max-p99-us".to_string())?;
                max_p99_us = Some(val.parse::<u128>().map_err(|_| {
                    format!("invalid --max-p99-us '{val}' (expected non-negative integer)")
                })?);
            }
            "--max-p99-delta-us" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --max-p99-delta-us".to_string())?;
                max_p99_delta_us = Some(val.parse::<i128>().map_err(|_| {
                    format!("invalid --max-p99-delta-us '{val}' (expected integer)")
                })?);
            }
            "--iterations" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --iterations".to_string())?;
                iterations = val.parse::<usize>().map_err(|_| {
                    format!("invalid --iterations '{val}' (expected integer >= {MIN_ITERATIONS})")
                })?;
                if iterations < MIN_ITERATIONS {
                    return Err(format!(
                        "--iterations must be at least {MIN_ITERATIONS} (got {iterations})"
                    ));
                }
            }
            "--json" => json_output = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut budget-gate'"));
            }
            positional => positionals.push(PathBuf::from(positional)),
        }
        idx += 1;
    }

    if positionals.len() != 2 {
        return Err(
            "taut budget-gate requires exactly 2 arguments: <BASELINE.taut> <CANDIDATE.taut>. Run 'taut budget-gate --help'."
                .to_string(),
        );
    }

    Ok(GateOptions {
        baseline: positionals.remove(0),
        candidate: positionals.remove(0),
        max_token_delta,
        max_total_token_delta,
        max_byte_delta,
        max_p99_us,
        max_p99_delta_us,
        iterations,
        json_output,
    })
}

fn build_probe_queries(baseline: &TautBundle, candidate: &TautBundle) -> Vec<String> {
    let mut queries: Vec<String> = Vec::new();
    for skill in baseline
        .metadata()
        .skill_names
        .iter()
        .chain(candidate.metadata().skill_names.iter())
    {
        let normalized = skill.replace(['_', '-'], " ");
        let probe = format!("execute {normalized} workflow step");
        if !queries.contains(&probe) {
            queries.push(probe);
        }
    }
    queries.push("investigate production outage and inspect service telemetry".to_string());
    queries.push("refund duplicate customer invoice charge cleanly".to_string());
    queries.push("unrelated weather forecast request for out of domain probe".to_string());
    queries
}

fn measure_bundle(
    path: &str,
    bundle: &TautBundle,
    bytes: usize,
    probes: &[String],
    iterations: usize,
) -> Result<BundleMetrics, String> {
    let router = QuantizedRouter::from_bundle(bundle)
        .map_err(|err| format!("router init failed for '{path}': {err}"))?;

    // Short warm-up pass before collecting timing samples
    for probe in probes.iter().take(4) {
        let trace = router
            .route_hierarchical_with_trace(probe, 3)
            .map_err(|err| format!("warm-up routing failed for '{path}': {err}"))?;
        if trace.llm_tokens_used != 0 {
            return Err("invariant violation: local routing consumed non-zero LLM tokens".into());
        }
    }

    let mut latencies_us = Vec::with_capacity(iterations);
    for iter in 0..iterations {
        let q = &probes[iter % probes.len()];
        let t0 = Instant::now();
        let trace = router
            .route_hierarchical_with_trace(q, 3)
            .map_err(|err| format!("routing failed for '{path}': {err}"))?;
        latencies_us.push(t0.elapsed().as_micros());
        if trace.llm_tokens_used != 0 {
            return Err("invariant violation: local routing consumed non-zero LLM tokens".into());
        }
    }
    latencies_us.sort_unstable();

    let peak_shard_tokens = bundle
        .shards()
        .shards()
        .iter()
        .map(|s| s.token_count)
        .max()
        .unwrap_or(0);
    let total_shard_tokens: usize = bundle
        .shards()
        .shards()
        .iter()
        .map(|s| usize::from(s.token_count))
        .sum();
    let max_tools_per_node = bundle
        .graph()
        .nodes()
        .iter()
        .map(|n| n.tool_ids.len())
        .max()
        .unwrap_or(0);

    let summary = bundle.summary();
    Ok(BundleMetrics {
        path: path.to_string(),
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        bytes,
        peak_shard_tokens,
        total_shard_tokens,
        max_tools_per_node,
        node_count: summary.node_count,
        shard_count: summary.shard_count,
        tool_count: summary.tool_count,
        vector_count: summary.vector_count,
        latency_p50_us: percentile(&latencies_us, 50),
        latency_p99_us: percentile(&latencies_us, 99),
    })
}

fn percentile(sorted: &[u128], pct: usize) -> u128 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = (sorted.len().saturating_sub(1) * pct) / 100;
    sorted[idx]
}

fn evaluate_gate(
    opts: &GateOptions,
    baseline: BundleMetrics,
    candidate: BundleMetrics,
) -> BudgetGateReport {
    let peak_token_delta =
        i64::from(candidate.peak_shard_tokens) - i64::from(baseline.peak_shard_tokens);
    let total_token_delta =
        (candidate.total_shard_tokens as i64) - (baseline.total_shard_tokens as i64);
    let byte_delta = (candidate.bytes as i64) - (baseline.bytes as i64);
    let p99_delta_us = (candidate.latency_p99_us as i128) - (baseline.latency_p99_us as i128);

    let mut checks: Vec<GateCheck> = Vec::new();

    // Spec hard ceilings on candidate
    checks.push(GateCheck {
        name: "spec_max_shard_tokens".to_string(),
        passed: candidate.peak_shard_tokens <= MAX_SHARD_TOKENS,
        actual: format!("{} tokens", candidate.peak_shard_tokens),
        limit: format!("<= {MAX_SHARD_TOKENS} tokens"),
    });
    checks.push(GateCheck {
        name: "spec_max_tools_per_node".to_string(),
        passed: candidate.max_tools_per_node <= MAX_TOOLS_PER_NODE,
        actual: format!("{} tools/node", candidate.max_tools_per_node),
        limit: format!("<= {MAX_TOOLS_PER_NODE} tools/node"),
    });

    // Peak per-node shard token delta gate
    checks.push(GateCheck {
        name: "peak_token_delta".to_string(),
        passed: peak_token_delta <= opts.max_token_delta,
        actual: format!("{peak_token_delta:+} tokens"),
        limit: format!("<= {:+} tokens", opts.max_token_delta),
    });

    if let Some(limit) = opts.max_total_token_delta {
        checks.push(GateCheck {
            name: "total_token_delta".to_string(),
            passed: total_token_delta <= limit,
            actual: format!("{total_token_delta:+} tokens"),
            limit: format!("<= {limit:+} tokens"),
        });
    }

    if let Some(limit) = opts.max_byte_delta {
        checks.push(GateCheck {
            name: "byte_delta".to_string(),
            passed: byte_delta <= limit,
            actual: format!("{byte_delta:+} bytes"),
            limit: format!("<= {limit:+} bytes"),
        });
    }

    if let Some(limit) = opts.max_p99_us {
        checks.push(GateCheck {
            name: "candidate_p99_us".to_string(),
            passed: candidate.latency_p99_us <= limit,
            actual: format!("{} us", candidate.latency_p99_us),
            limit: format!("<= {limit} us"),
        });
    }

    if let Some(limit) = opts.max_p99_delta_us {
        checks.push(GateCheck {
            name: "p99_delta_us".to_string(),
            passed: p99_delta_us <= limit,
            actual: format!("{p99_delta_us:+} us"),
            limit: format!("<= {limit:+} us"),
        });
    }

    let passed = checks.iter().all(|c| c.passed);

    BudgetGateReport {
        passed,
        iterations: opts.iterations,
        idle_context_tokens: IDLE_CONTEXT_TOKENS,
        local_routing_llm_tokens: local_routing_llm_tokens(),
        baseline,
        candidate,
        peak_token_delta,
        total_token_delta,
        byte_delta,
        p99_delta_us,
        checks,
    }
}

fn render_text(report: &BudgetGateReport) -> String {
    let mut out = String::new();
    let verdict = if report.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "Budget Gate: {verdict} ({} iterations, {} idle tokens, {} routing tokens)",
        report.iterations, report.idle_context_tokens, report.local_routing_llm_tokens
    );
    let _ = writeln!(
        out,
        "  baseline : {} v{} ({} bytes, peak {} tokens, total {} tokens, p50 {} us, p99 {} us)",
        report.baseline.bundle_name,
        report.baseline.bundle_version,
        report.baseline.bytes,
        report.baseline.peak_shard_tokens,
        report.baseline.total_shard_tokens,
        report.baseline.latency_p50_us,
        report.baseline.latency_p99_us
    );
    let _ = writeln!(
        out,
        "  candidate: {} v{} ({} bytes, peak {} tokens, total {} tokens, p50 {} us, p99 {} us)",
        report.candidate.bundle_name,
        report.candidate.bundle_version,
        report.candidate.bytes,
        report.candidate.peak_shard_tokens,
        report.candidate.total_shard_tokens,
        report.candidate.latency_p50_us,
        report.candidate.latency_p99_us
    );
    let _ = writeln!(
        out,
        "  deltas   : bytes {:+}, peak_tokens {:+}, total_tokens {:+}, p99 {:+} us",
        report.byte_delta, report.peak_token_delta, report.total_token_delta, report.p99_delta_us
    );
    let _ = writeln!(out, "Checks:");
    for check in &report.checks {
        let tag = if check.passed { "PASS" } else { "FAIL" };
        let _ = writeln!(
            out,
            "  - [{tag}] {}: {} (limit: {})",
            check.name, check.actual, check.limit
        );
    }
    out.trim_end().to_string()
}

fn render_metrics_json(m: &BundleMetrics) -> String {
    format!(
        "{{\"path\": \"{}\", \"name\": \"{}\", \"version\": \"{}\", \"bytes\": {}, \"peak_shard_tokens\": {}, \"total_shard_tokens\": {}, \"max_tools_per_node\": {}, \"nodes\": {}, \"shards\": {}, \"tools\": {}, \"vectors\": {}, \"latency_p50_us\": {}, \"latency_p99_us\": {}}}",
        json_escape(&m.path),
        json_escape(&m.bundle_name),
        json_escape(&m.bundle_version),
        m.bytes,
        m.peak_shard_tokens,
        m.total_shard_tokens,
        m.max_tools_per_node,
        m.node_count,
        m.shard_count,
        m.tool_count,
        m.vector_count,
        m.latency_p50_us,
        m.latency_p99_us
    )
}

fn render_json(report: &BudgetGateReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{{");
    let _ = writeln!(out, "  \"passed\": {},", report.passed);
    let _ = writeln!(out, "  \"iterations\": {},", report.iterations);
    let _ = writeln!(
        out,
        "  \"idle_context_tokens\": {},",
        report.idle_context_tokens
    );
    let _ = writeln!(
        out,
        "  \"local_routing_llm_tokens\": {},",
        report.local_routing_llm_tokens
    );
    let _ = writeln!(
        out,
        "  \"baseline\": {},",
        render_metrics_json(&report.baseline)
    );
    let _ = writeln!(
        out,
        "  \"candidate\": {},",
        render_metrics_json(&report.candidate)
    );
    let _ = writeln!(out, "  \"deltas\": {{");
    let _ = writeln!(
        out,
        "    \"peak_token_delta\": {},",
        report.peak_token_delta
    );
    let _ = writeln!(
        out,
        "    \"total_token_delta\": {},",
        report.total_token_delta
    );
    let _ = writeln!(out, "    \"byte_delta\": {},", report.byte_delta);
    let _ = writeln!(out, "    \"p99_delta_us\": {}", report.p99_delta_us);
    let _ = writeln!(out, "  }},");
    let _ = writeln!(out, "  \"checks\": [");
    for (idx, check) in report.checks.iter().enumerate() {
        let trailing = if idx + 1 < report.checks.len() {
            ","
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "    {{\"name\": \"{}\", \"passed\": {}, \"actual\": \"{}\", \"limit\": \"{}\"}}{trailing}",
            json_escape(&check.name),
            check.passed,
            json_escape(&check.actual),
            json_escape(&check.limit)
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
    fn budget_gate_help_prints_usage() {
        let out = cmd_budget_gate(&["--help".to_string()]).expect("help should succeed");
        assert!(out.contains("taut budget-gate"));
        assert!(out.contains("--max-token-delta"));
        assert!(out.contains("--max-byte-delta"));
        assert!(out.contains("--max-p99-us"));
    }

    #[test]
    fn budget_gate_requires_two_positional_bundles() {
        let err =
            cmd_budget_gate(&["only_one.taut".to_string()]).expect_err("single bundle must fail");
        assert!(err.contains("requires exactly 2 arguments"));
    }

    #[test]
    fn budget_gate_rejects_too_few_iterations() {
        let err = cmd_budget_gate(&[
            "a.taut".to_string(),
            "b.taut".to_string(),
            "--iterations".to_string(),
            "3".to_string(),
        ])
        .expect_err("too few iterations must fail");
        assert!(err.contains("--iterations must be at least"));
    }

    #[test]
    fn percentile_handles_empty_and_sorted_slices() {
        assert_eq!(percentile(&[], 99), 0);
        assert_eq!(percentile(&[10, 20, 30, 40, 50], 50), 30);
        assert_eq!(percentile(&[10, 20, 30, 40, 50], 99), 40);
    }
}
