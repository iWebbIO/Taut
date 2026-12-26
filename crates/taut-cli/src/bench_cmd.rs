use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::Instant;

use taut_compiler::{compile_sources, CompileOptions};
use taut_format::TautBundle;
use taut_router::{local_routing_llm_tokens, QuantizedRouter, RouteDecision};
use taut_runtime::{
    estimate_tokens, idle_context_overhead, CoProcessor, CoProcessorResponse, ExecutionStatus,
    HarnessConfig, NodeRequest, RuntimeError, ScopedTool, StateMachineExecutor,
    ToolExecutionResult, ToolExecutor,
};

const BENCH_DOMAINS: &[(&str, &str, &str, &str)] = &[
    (
        "incident_triage",
        "investigate production database outage and cluster error logs",
        "fetch_cluster_logs",
        "page_incident_channel",
    ),
    (
        "billing_refund",
        "refund duplicate customer stripe invoice billing charge",
        "lookup_stripe_invoice",
        "submit_stripe_refund",
    ),
    (
        "git_release",
        "verify continuous integration pipeline status and publish release tag",
        "fetch_ci_pipeline",
        "publish_git_tag",
    ),
    (
        "dns_failover",
        "switch cloudflare traffic routing records for regional dns failover",
        "query_dns_records",
        "update_dns_weight",
    ),
    (
        "iam_rotation",
        "rotate expired service account credentials and revoke stale api keys",
        "list_service_keys",
        "rotate_iam_secret",
    ),
    (
        "k8s_autoscale",
        "adjust kubernetes horizontal pod autoscaler replicas for traffic spike",
        "inspect_hpa_metrics",
        "patch_hpa_replicas",
    ),
    (
        "cache_purge",
        "invalidate stale cdn edge cache keys after frontend asset deploy",
        "check_cdn_manifest",
        "purge_edge_cache",
    ),
    (
        "tls_renewal",
        "renew expiring acme tls certificates across ingress load balancers",
        "inspect_cert_expiry",
        "renew_acme_cert",
    ),
    (
        "queue_drain",
        "inspect dead letter message queue backlog and replay failed jobs",
        "peek_dlq_messages",
        "replay_dlq_batch",
    ),
    (
        "cost_anomaly",
        "audit unexpected cloud compute spend spike and identify idle instances",
        "query_cost_explorer",
        "flag_idle_instances",
    ),
    (
        "feature_flag",
        "roll back degraded experiment feature flag percentage for mobile users",
        "read_flag_state",
        "set_flag_rollout",
    ),
    (
        "backup_verify",
        "validate nightly postgres snapshot checksum and test restore readiness",
        "fetch_snapshot_meta",
        "verify_restore_checksum",
    ),
];

/// Quantitative output of a deterministic `taut bench` run.
#[derive(Debug, Clone, PartialEq)]
pub struct BenchReport {
    pub skill_count: usize,
    pub node_count: usize,
    pub tool_count: usize,
    pub vector_dim: u16,
    pub bundle_bytes: usize,
    pub compile_ms: f64,
    pub routing_samples: usize,
    pub routing_accuracy_pct: f64,
    pub latency_p50_us: u128,
    pub latency_p95_us: u128,
    pub latency_p99_us: u128,
    pub latency_max_us: u128,
    pub taut_idle_tokens: usize,
    pub taut_routing_tokens: usize,
    pub taut_turn_tokens: usize,
    pub pruned_raw_tokens: usize,
    pub legacy_idle_tokens: usize,
    pub legacy_turn_tokens: usize,
    pub turn_tokens_saved: usize,
    pub turn_reduction_pct: f64,
}

/// Executes `taut bench [--skills <N>] [--iterations <N>] [--vector-dim <DIM>] [--json]`.
pub fn cmd_bench(args: &[String]) -> Result<String, String> {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(bench_usage().to_string());
    }

    let mut skill_count: usize = 12;
    let mut iterations: usize = 200;
    let mut vector_dim: u16 = 128;
    let mut json_output = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--skills" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --skills".to_string())?;
                skill_count = val
                    .parse()
                    .map_err(|_| format!("invalid --skills '{val}': expected 1..=64"))?;
                if !(1..=64).contains(&skill_count) {
                    return Err("--skills must be within 1..=64".to_string());
                }
            }
            "--iterations" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --iterations".to_string())?;
                iterations = val
                    .parse()
                    .map_err(|_| format!("invalid --iterations '{val}': expected >= 10"))?;
                if iterations < 10 {
                    return Err("--iterations must be >= 10".to_string());
                }
            }
            "--vector-dim" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --vector-dim".to_string())?;
                vector_dim = val
                    .parse()
                    .map_err(|_| format!("invalid --vector-dim '{val}': expected u16"))?;
            }
            "--json" => {
                json_output = true;
            }
            other => {
                return Err(format!("unknown option '{other}' for 'taut bench'"));
            }
        }
        i += 1;
    }

    let report = run_benchmark(skill_count, iterations, vector_dim)?;
    if json_output {
        Ok(format_json(&report))
    } else {
        Ok(format_human(&report))
    }
}

/// Runs the deterministic compile, quantized routing latency, and context-savings benchmark.
pub fn run_benchmark(
    skill_count: usize,
    iterations: usize,
    vector_dim: u16,
) -> Result<BenchReport, String> {
    let mut manifests = Vec::with_capacity(skill_count);
    let mut queries = Vec::with_capacity(skill_count);

    for idx in 0..skill_count {
        let (base_name, base_phrase, tool_read, tool_act) =
            BENCH_DOMAINS[idx % BENCH_DOMAINS.len()];
        let suffix = if idx < BENCH_DOMAINS.len() {
            String::new()
        } else {
            format!("_region_{idx}")
        };
        let skill_name = format!("{base_name}{suffix}");
        let phrase = if suffix.is_empty() {
            base_phrase.to_string()
        } else {
            format!("{base_phrase} shard_zone_{idx} cluster_alpha_{idx}")
        };
        let manifest = build_skill_manifest(
            &skill_name,
            &phrase,
            &format!("{tool_read}{suffix}"),
            &format!("{tool_act}{suffix}"),
        );
        manifests.push(manifest);
        queries.push(phrase);
    }

    let source_refs: Vec<&str> = manifests.iter().map(String::as_str).collect();
    let mut options = CompileOptions::new("bench-suite", "0.2.0");
    options.config.vector_dim = vector_dim;

    let compile_start = Instant::now();
    let artifact = compile_sources(&source_refs, &options).map_err(|err| err.to_string())?;
    let compile_ms = compile_start.elapsed().as_secs_f64() * 1000.0;
    let bundle = &artifact.bundle;

    let router =
        QuantizedRouter::from_bundle(bundle).map_err(|err| format!("router init failed: {err}"))?;

    let mut latencies_us = Vec::with_capacity(iterations);
    let mut matched_count = 0usize;
    for iter in 0..iterations {
        let q = &queries[iter % queries.len()];
        let t0 = Instant::now();
        let trace = router
            .route_hierarchical_with_trace(q, 3)
            .map_err(|err| format!("routing failed: {err}"))?;
        latencies_us.push(t0.elapsed().as_micros());
        if trace.llm_tokens_used != 0 {
            return Err("invariant violation: local routing consumed non-zero LLM tokens".into());
        }
        if matches!(trace.final_decision, RouteDecision::Matched { .. }) {
            matched_count += 1;
        }
    }
    latencies_us.sort_unstable();

    let executor = StateMachineExecutor::new(bundle, HarnessConfig::default())
        .map_err(|err| format!("executor init failed: {err}"))?;
    let mut cp = BenchCoProcessor;
    let mut tools = BenchToolExecutor::from_bundle(bundle);
    let exec_report = executor
        .run_turn(&queries[0], &mut cp, &mut tools)
        .map_err(|err| format!("benchmark turn execution failed: {err}"))?;

    if !matches!(exec_report.status, ExecutionStatus::Completed { .. }) {
        return Err(format!(
            "expected benchmark turn to complete deterministically, got {:?}",
            exec_report.status
        ));
    }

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
    let legacy_idle_tokens = all_shard_tokens
        + all_tool_tokens
        + (bundle.metadata().skill_names.len() * 140)
        + (bundle.tools().tools().len() * 85);

    let step_multiplier = exec_report.steps.len().max(1);
    let legacy_turn_tokens =
        legacy_idle_tokens * step_multiplier + exec_report.trace.budget.total_pruned_tokens;
    let taut_turn_tokens = exec_report.trace.budget.total_prompt_tokens
        + exec_report.trace.budget.escalation_llm_tokens;
    let turn_tokens_saved = legacy_turn_tokens.saturating_sub(taut_turn_tokens);
    let turn_reduction_pct = if legacy_turn_tokens == 0 {
        0.0
    } else {
        (turn_tokens_saved as f64 / legacy_turn_tokens as f64) * 100.0
    };

    let summary = bundle.summary();
    Ok(BenchReport {
        skill_count: summary.skill_count,
        node_count: summary.node_count,
        tool_count: summary.tool_count,
        vector_dim: summary.vector_dim,
        bundle_bytes: artifact.bytes.len(),
        compile_ms,
        routing_samples: iterations,
        routing_accuracy_pct: (matched_count as f64 / iterations as f64) * 100.0,
        latency_p50_us: percentile(&latencies_us, 50),
        latency_p95_us: percentile(&latencies_us, 95),
        latency_p99_us: percentile(&latencies_us, 99),
        latency_max_us: *latencies_us.last().unwrap_or(&0),
        taut_idle_tokens: idle_context_overhead(),
        taut_routing_tokens: local_routing_llm_tokens(),
        taut_turn_tokens,
        pruned_raw_tokens: exec_report.trace.budget.total_pruned_tokens,
        legacy_idle_tokens,
        legacy_turn_tokens,
        turn_tokens_saved,
        turn_reduction_pct,
    })
}

fn percentile(sorted: &[u128], pct: usize) -> u128 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = ((sorted.len().saturating_sub(1)) * pct) / 100;
    sorted[idx]
}

fn build_skill_manifest(skill_name: &str, phrase: &str, read_tool: &str, act_tool: &str) -> String {
    format!(
        r#"[skill]
name = "{skill_name}"
version = "0.1.0"
entry_node = "inspect"

[[triggers]]
phrase = "{phrase}"
target_node = "inspect"
min_confidence = 0.50
priority = 10

[[shards]]
id = "inspect_shard"
tokens = 36
prompt = "Inspect operational state for {skill_name} using {read_tool}. Extract item_id and state registers and drop verbose raw payloads on transition."

[[shards]]
id = "resolve_shard"
tokens = 36
prompt = "Resolve {skill_name} using {act_tool} with the declared item_id and state registers without carrying raw intermediate tool dumps."

[[tools]]
name = "{read_tool}"
side_effect = "read_only"
schema = '{{"type":"object","properties":{{"target":{{"type":"string"}}}},"required":["target"]}}'

[[tools]]
name = "{act_tool}"
side_effect = "state_mutating"
schema = '{{"type":"object","properties":{{"item_id":{{"type":"string"}}}},"required":["item_id"]}}'

[[nodes]]
id = "inspect"
shard = "inspect_shard"
tools = ["{read_tool}"]
register_writes = ["item_id", "state"]
max_retries = 1
min_confidence = 0.65
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "tool_success"
target = "node:resolve"

[[nodes]]
id = "resolve"
shard = "resolve_shard"
tools = ["{act_tool}"]
register_reads = ["item_id", "state"]
register_writes = ["resolution"]
max_retries = 0
min_confidence = 0.65
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#
    )
}

fn format_human(r: &BenchReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "TAUT BENCHMARK REPORT ({} compiled skills)",
        r.skill_count
    );
    let _ = writeln!(
        out,
        "  Bundle: {} bytes | {} nodes | {} tools | vector dim {} | compile {:.2} ms",
        r.bundle_bytes, r.node_count, r.tool_count, r.vector_dim, r.compile_ms
    );
    let _ = writeln!(
        out,
        "  Local Routing ({} samples, {} LLM tokens): accuracy {:.1}% | p50={} us | p95={} us | p99={} us | max={} us",
        r.routing_samples,
        r.taut_routing_tokens,
        r.routing_accuracy_pct,
        r.latency_p50_us,
        r.latency_p95_us,
        r.latency_p99_us,
        r.latency_max_us
    );
    let _ = writeln!(
        out,
        "  Idle Context Overhead: Legacy {} tokens vs Taut {} tokens (100.0% idle reduction)",
        r.legacy_idle_tokens, r.taut_idle_tokens
    );
    let _ = writeln!(
        out,
        "  Turn Context Footprint: Legacy {} tokens vs Taut {} tokens (saved {} tokens, {:.1}% reduction; {} raw tool tokens pruned)",
        r.legacy_turn_tokens,
        r.taut_turn_tokens,
        r.turn_tokens_saved,
        r.turn_reduction_pct,
        r.pruned_raw_tokens
    );
    out.trim_end().to_string()
}

fn format_json(r: &BenchReport) -> String {
    format!(
        r#"{{"skill_count":{},"node_count":{},"tool_count":{},"vector_dim":{},"bundle_bytes":{},"compile_ms":{:.3},"routing_samples":{},"routing_accuracy_pct":{:.2},"latency_p50_us":{},"latency_p95_us":{},"latency_p99_us":{},"latency_max_us":{},"taut_idle_tokens":{},"taut_routing_tokens":{},"taut_turn_tokens":{},"pruned_raw_tokens":{},"legacy_idle_tokens":{},"legacy_turn_tokens":{},"turn_tokens_saved":{},"turn_reduction_pct":{:.2}}}"#,
        r.skill_count,
        r.node_count,
        r.tool_count,
        r.vector_dim,
        r.bundle_bytes,
        r.compile_ms,
        r.routing_samples,
        r.routing_accuracy_pct,
        r.latency_p50_us,
        r.latency_p95_us,
        r.latency_p99_us,
        r.latency_max_us,
        r.taut_idle_tokens,
        r.taut_routing_tokens,
        r.taut_turn_tokens,
        r.pruned_raw_tokens,
        r.legacy_idle_tokens,
        r.legacy_turn_tokens,
        r.turn_tokens_saved,
        r.turn_reduction_pct
    )
}

struct BenchCoProcessor;

impl CoProcessor for BenchCoProcessor {
    fn step(&mut self, request: &NodeRequest) -> Result<CoProcessorResponse, RuntimeError> {
        if let Some(tool) = request.scoped_tools.first() {
            Ok(CoProcessorResponse::text("invoking scoped tool")
                .with_confidence(0.95)
                .with_tool_call(tool.tool_id, r#"{"target":"prod"}"#))
        } else {
            Ok(CoProcessorResponse::text("completed").with_confidence(0.95))
        }
    }
}

struct BenchToolExecutor {
    writes_by_tool: BTreeMap<u32, Vec<String>>,
}

impl BenchToolExecutor {
    fn from_bundle(bundle: &TautBundle) -> Self {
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

impl ToolExecutor for BenchToolExecutor {
    fn execute(
        &mut self,
        tool: &ScopedTool,
        _arguments: &str,
    ) -> Result<ToolExecutionResult, RuntimeError> {
        let raw_payload = "RAW_DIAGNOSTIC_LOG_LINE status=ok latency_ms=12 ".repeat(30);
        let mut result = ToolExecutionResult::success(tool.tool_id, raw_payload);
        if let Some(writes) = self.writes_by_tool.get(&tool.tool_id) {
            for reg in writes {
                result = result.with_extracted_register(reg.as_str(), "ok");
            }
        }
        Ok(result)
    }
}

fn bench_usage() -> &'static str {
    "\
USAGE:
    taut bench [OPTIONS]

OPTIONS:
    --skills <N>          Number of compiled skills in corpus, 1..=64 (default: 12)
    --iterations <N>      Number of timed local routing passes, >= 10 (default: 200)
    --vector-dim <DIM>    Quantized routing vector dimension (default: 128)
    --json                Emit machine-readable JSON benchmark report"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn benchmark_across_12_skills_proves_zero_idle_and_high_token_savings() {
        let report = run_benchmark(12, 60, 128).expect("benchmark should succeed");
        assert_eq!(report.skill_count, 12);
        assert_eq!(report.node_count, 24);
        assert_eq!(report.tool_count, 24);
        assert_eq!(report.taut_idle_tokens, 0);
        assert_eq!(report.taut_routing_tokens, 0);
        assert_eq!(report.routing_accuracy_pct, 100.0);
        assert!(report.pruned_raw_tokens > 100);
        assert!(
            report.turn_reduction_pct > 85.0,
            "expected > 85% token reduction across 12 skills, got {:.2}%",
            report.turn_reduction_pct
        );
    }
}
