#![forbid(unsafe_code)]
#![deny(warnings)]

mod attest_verify_cmd;
mod audit_routing_cmd;
mod badge_cmd;
mod bench_cmd;
mod blast_radius_cmd;
mod bridges_cmd;
mod budget_gate_cmd;
mod catalog_cmd;
mod changelog_cmd;
mod check_cmd;
mod checksum_cmd;
mod ci_init_cmd;
mod commands;
mod compat_cmd;
mod completions_cmd;
mod compliance_gate_cmd;
mod compress_est_cmd;
mod confidence_hist_cmd;
mod conflict_check_cmd;
mod cosign_cmd;
mod coverage_cmd;
mod cycles_cmd;
mod decompile_cmd;
mod degree_cmd;
mod density_cmd;
mod depth_cmd;
mod diameter_cmd;
mod diff_cmd;
mod doc_gen_cmd;
mod doctor_cmd;
mod dump_cmd;
mod edge_audit_cmd;
mod edges_cmd;
mod entrypoints_cmd;
mod escape_audit_cmd;
mod explain_route_cmd;
mod extract_cmd;
mod fingerprint_cmd;
mod fleet_report_cmd;
mod fmt_cmd;
mod fuzz_route_cmd;
mod gen_corpus_cmd;
mod girth_cmd;
mod graph_check_cmd;
mod graph_viz_cmd;
mod grep_cmd;
mod header_cmd;
mod hotspots_cmd;
mod init_cmd;
mod lineage_cmd;
mod lint_triggers_cmd;
mod lock_cmd;
mod loops_cmd;
mod matrix_cmd;
mod migrate_cmd;
mod node_info_cmd;
mod optimize_cmd;
mod orphan_audit_cmd;
mod patch_cmd;
mod path_cmd;
mod perf_gate_cmd;
mod policy_diff_cmd;
mod policy_matrix_cmd;
mod profile_cmd;
mod quant_audit_cmd;
mod register_audit_cmd;
mod registry_index_cmd;
mod release_check_cmd;
mod release_notes_cmd;
mod replay_cmd;
mod repro_check_cmd;
mod risk_report_cmd;
mod runtime_cmd;
mod sarif_cmd;
mod sbom_cmd;
mod scc_cmd;
mod schema_audit_cmd;
mod scorecard_cmd;
mod secret_scan_cmd;
mod shard_audit_cmd;
mod shard_dedup_cmd;
mod shard_info_cmd;
mod sign_cmd;
mod sim_cmd;
mod sinks_cmd;
mod size_report_cmd;
mod skills_cmd;
mod snapshot_cmd;
mod stats_cmd;
mod summary_cmd;
mod terminals_cmd;
mod test_cmd;
mod token_map_cmd;
mod tool_info_cmd;
mod tool_overlap_cmd;
mod topo_cmd;
mod trace_assert_cmd;
mod trace_diff_cmd;
mod trace_stats_cmd;
mod trace_viz_cmd;
mod tune_router_cmd;
mod upgrade_check_cmd;
mod vector_audit_cmd;
mod verify_cmd;

use std::env;
use std::process::ExitCode;

use taut_compiler::CompileConfig;
use taut_format::{FORMAT_VERSION_MAJOR, FORMAT_VERSION_MINOR};
use taut_router::local_routing_llm_tokens;
use taut_runtime::idle_context_overhead;

const USAGE: &str = "\
taut - Compiled single-file skill bundles and runtime-first agent harness

USAGE:
    taut <COMMAND> [OPTIONS]

COMMANDS:
    compile        Compile .taut.toml skill manifests into a single .taut bundle
    merge          Merge multiple .taut bundles with deterministic ID remapping & collision checks
    inspect        Inspect .taut bundle size, shard token budgets, tool scopes, and collision audit
    route          Run zero-token local routing diagnostics against a .taut bundle
    run            Execute a .taut bundle via the deterministic harness with token-savings report
    bench          Benchmark local quantized routing latency (p50/p99) and token-footprint savings
    dump           Disassemble a .taut bundle into Mermaid/DOT graph, shard inventory, and tool matrix
    diff           Compare two .taut bundles for metadata, shard, tool, graph, and vector deltas
    check          Lint and validate .taut.toml manifests and multi-skill collisions without emitting a bundle
    replay         Replay an NDJSON ExecutionTrace against a .taut bundle to verify zero regressions
    init           Scaffold a spec-compliant starter .taut.toml skill manifest (single or workflow)
    verify         Verify .taut bundle CRC32 integrity and enforce CI size, budget, and side-effect policies
    audit-routing  Evaluate local quantized routing accuracy, confusion pairs, and escape-hatch rates
    lock           Generate or verify a deterministic taut.lock digest pinning manifests and .taut bundle
    optimize       Prune unreachable nodes, unused shards/tools, and duplicate vectors from a .taut bundle
    migrate        Analyze legacy SKILL.md / JSON tool dumps and scaffold a budget-compliant .taut.toml
    extract        Extract a single skill or entry-node subset, or split a multi-skill .taut bundle
    sim            Simulate a scripted multi-turn JSONL session with register-isolation and token metrics
    sign           Generate a detached HMAC-SHA256 provenance signature (.taut.sig) for a .taut bundle
    compat         Check contract compatibility between old and new .taut bundles for breaking changes
    catalog        Scan a directory of .taut bundles and emit a deterministic JSON/Markdown catalog
    explain-route  Explain zero-token quantized routing scores, bucket attributions, and margin deltas
    profile        Profile exact byte ownership across sections, heaviest entities, and optimization headroom
    doctor         Run unified CI health check (CRC32, budgets, collisions, headroom, HMAC signature)
    fmt            Canonically format or check .taut.toml skill manifests deterministically
    patch          Deterministically patch .taut bundle metadata, routing thresholds, and escape policies
    gen-corpus     Synthesize a deterministic offline TSV/JSONL routing evaluation corpus from a .taut bundle
    release-check  Run unified v1.0 pre-release gate (doctor, lock, compat, HMAC sig, routing corpus)
    completions    Generate deterministic bash/zsh/fish shell completions or Markdown CLI reference
    sbom           Export deterministic SPDX/CycloneDX/JSON SBOM and capability inventory for a .taut bundle
    conflict-check Scan multiple .taut bundles for cross-bundle routing, skill, and tool conflicts
    budget-gate    Gate candidate .taut bundles against baseline token, byte, and routing latency budgets
    graph-check    Verify state-graph reachability, termination, cycles, max depth, and register dataflow
    trace-stats    Aggregate NDJSON execution traces into pruning savings, escape-rate, and tool reports
    test           Run a declarative JSONL smoke-test suite against a .taut bundle with CI exit codes
    schema-audit   Audit compiled tool JSON schemas, side-effect alignment, and node tool-scope caps
    tune-router    Sweep routing confidence thresholds and ambiguity margins offline on a labeled corpus
    policy-matrix  Export deterministic per-skill, per-node capability and security review matrix
    decompile      Reconstruct canonical .taut.toml skill manifests from a compiled .taut bundle
    policy-diff    Diff per-node side-effect ceilings, tools, and register/retry drift between bundles
    sarif          Run static graph, schema, and budget checks and emit a SARIF 2.1.0 JSON report
    fuzz-route     Stress-test local routing stability under deterministic query perturbations
    cosign         Verify multi-signer HMAC-SHA256 signature quorums and key-rotation policies
    ci-init        Generate deterministic GitHub Actions or GitLab CI bundle-verification workflows
    trace-viz      Render per-turn context budgets, pruned savings, and transitions from an NDJSON trace
    quant-audit    Measure int8 quantization SNR, cosine drift, and footprint trade-offs across dims
    registry-index Build or verify a deterministic static registry index and digest manifest for a dir
    changelog      Generate structured Markdown or JSON release notes between two .taut bundles
    shard-audit    Analyze prompt shards for bloat, near-duplicates, and undeclared registers
    trace-assert   Validate runtime NDJSON execution traces against strict SLA and token gates
    trace-diff     Compare two NDJSON execution traces for route drift and token regressions
    lint-triggers  Lint source manifests for sparse, stop-word-heavy, or colliding triggers
    attest-verify  Cross-verify a .taut bundle against lockfile, registry index, and SBOM digests
    size-report    Break down a .taut bundle byte footprint by section and enforce size budgets
    graph-viz      Render compiled state-machine DAG topology as Mermaid or Graphviz DOT
    snapshot       Record or verify golden routing targets and shard token counts over a corpus
    upgrade-check  Verify drop-in upgrade safety between an old and new .taut bundle
    coverage       Measure per-node routing coverage and dead triggers over a query corpus
    scorecard      Compute a weighted 0-100 executive health scorecard for a .taut bundle
    register-audit Audit register reads/writes across the state-machine DAG for dataflow hazards
    fleet-report   Scan a directory or list of .taut bundles for fleet health and budgets
    fingerprint    Compute content-addressed section SHA-256 fingerprints across .taut bundles
    escape-audit   Audit per-node EscapePolicy retry budgets and confidence floors
    blast-radius   Map per-node reachable side-effect classes and enforce irreversible caps
    doc-gen        Generate a deterministic Markdown spec card for a compiled .taut bundle
    perf-gate      Benchmark local quantized routing latency and enforce size/p99 CI budgets
    edge-audit     Audit per-node transition priorities, shadowed Always edges, and self-loops
    release-notes  Generate a deterministic Markdown release-notes diff between two .taut bundles
    tool-overlap   Detect shared tool names, schema mismatches, and side-effect divergences across bundles
    shard-dedup    Hash prompt shards across bundles to quantify duplicate bytes and dedup savings
    compliance-gate Run single-pass enterprise compliance checks over zero-idle, tokens, retries, and irreversible tools
    vector-audit   Audit quantized routing vectors for inter-node cosine separation margins
    token-map      Compute worst-case per-turn active token usage per node while proving 0 idle tokens
    badge          Export a self-contained SVG, Markdown, or Shields JSON health badge for a bundle
    orphan-audit   Detect unreachable graph nodes, unreferenced prompt shards, and orphan tools
    repro-check    Compare two compiled bundles byte-for-byte and section-by-section for reproducibility
    matrix         Export a node-by-tool-by-shard incidence matrix in Markdown, CSV, or JSON
    confidence-hist Bucket routing vector min_confidence thresholds into deterministic histogram bins
    risk-report    Score attached tools by SideEffectClass with optional CI risk threshold gating
    secret-scan    Scan compiled prompt shards, tool schemas, and metadata for accidental secrets
    header         Inspect low-level binary header fields, section offsets, and CRC32 checksums
    skills         List and filter compiled skills alongside bundle-wide token and entity counts
    compress-est   Estimate deterministic whitespace and dictionary compression savings for a bundle
    node-info      Inspect one graph node (prompt shard, tools, transitions, registers, and vectors)
    tool-info      Inspect one tool (compact schema, side-effect class, flags, and referencing nodes)
    stats          Emit a compact one-line bundle telemetry summary for CI logs and dashboards
    shard-info     Inspect one prompt shard (text, bytes, tokens, flags, and referencing nodes)
    checksum       Print whole-file CRC32, per-section CRC32s, and FNV-1a digest with optional --verify
    grep           Search compiled skills, prompt shards, and tool schemas for a keyword pattern
    path           Compute the shortest directed transition path between two graph nodes via BFS
    entrypoints    List vector-targeted entry nodes with vector counts and reachable subgraph sizes
    terminals      List nodes transitioning to Terminal or EscapeHatch with their escape actions
    cycles         Detect directed cycles in the state graph via deterministic DFS
    depth          Compute per-entrypoint max hop depth and overall finite graph diameter
    degree         Report node fan-in and fan-out degrees with optional --max-out CI gate
    scc            Compute strongly connected components via deterministic Tarjan DFS
    topo           Compute deterministic Kahn topological order and layer depths
    density        Report graph edge density, branching factor, and isolated node count
    lineage        Inspect upstream ancestors and downstream descendants of a graph node
    edges          Export every directed transition edge in text, CSV, or JSON format
    summary        Emit a compact one-shot operational executive bundle summary
    hotspots       Rank graph nodes by combined fan-in and fan-out degree
    sinks          Classify sink nodes into terminal, escape-only, or dead-end buckets
    loops          Detect direct self-loops and mutual 2-cycles in the state graph
    girth          Compute the shortest directed cycle length (girth) and witness cycle
    diameter       Compute directed graph diameter, witness pair, and average shortest path
    bridges        Audit undirected bridges and articulation points in the state graph

OPTIONS:
    -h, --help       Print help information
    -V, --version    Print version and bundle format information";

fn version_line() -> String {
    let cfg = CompileConfig::default();
    format!(
        "taut {} (bundle format v{}.{}, default vector dim {}, idle context {} tokens, routing {} tokens)",
        env!("CARGO_PKG_VERSION"),
        FORMAT_VERSION_MAJOR,
        FORMAT_VERSION_MINOR,
        cfg.vector_dim,
        idle_context_overhead(),
        local_routing_llm_tokens(),
    )
}

fn dispatch<I, S>(args: I) -> Result<String, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let collected: Vec<String> = args.into_iter().map(|s| s.as_ref().to_string()).collect();
    let Some(cmd) = collected.get(1).map(String::as_str) else {
        return Ok(USAGE.to_string());
    };
    let rest = &collected[2..];

    match cmd {
        "-h" | "--help" | "help" => Ok(USAGE.to_string()),
        "-V" | "--version" | "version" => Ok(version_line()),
        "compile" => commands::cmd_compile(rest),
        "merge" => commands::cmd_merge(rest),
        "inspect" => commands::cmd_inspect(rest),
        "route" => runtime_cmd::cmd_route(rest),
        "run" => runtime_cmd::cmd_run(rest),
        "bench" => bench_cmd::cmd_bench(rest),
        "dump" => dump_cmd::cmd_dump(rest),
        "diff" => diff_cmd::cmd_diff(rest),
        "check" => check_cmd::cmd_check(rest),
        "replay" => replay_cmd::cmd_replay(rest),
        "init" => init_cmd::cmd_init(rest),
        "verify" => verify_cmd::cmd_verify(rest),
        "audit-routing" => audit_routing_cmd::cmd_audit_routing(rest),
        "lock" => lock_cmd::cmd_lock(rest),
        "optimize" => optimize_cmd::cmd_optimize(rest),
        "migrate" => migrate_cmd::cmd_migrate(rest),
        "extract" => extract_cmd::cmd_extract(rest),
        "sim" => sim_cmd::cmd_sim(rest),
        "sign" => sign_cmd::cmd_sign(rest),
        "compat" => compat_cmd::cmd_compat(rest),
        "catalog" => catalog_cmd::cmd_catalog(rest),
        "explain-route" => explain_route_cmd::cmd_explain_route(rest),
        "profile" => profile_cmd::cmd_profile(rest),
        "doctor" => doctor_cmd::cmd_doctor(rest),
        "fmt" => fmt_cmd::cmd_fmt(rest),
        "patch" => patch_cmd::cmd_patch(rest),
        "gen-corpus" => gen_corpus_cmd::cmd_gen_corpus(rest),
        "release-check" => release_check_cmd::cmd_release_check(rest),
        "completions" => completions_cmd::cmd_completions(rest),
        "sbom" => sbom_cmd::cmd_sbom(rest),
        "conflict-check" => conflict_check_cmd::cmd_conflict_check(rest),
        "budget-gate" => budget_gate_cmd::cmd_budget_gate(rest),
        "graph-check" => graph_check_cmd::cmd_graph_check(rest),
        "trace-stats" => trace_stats_cmd::cmd_trace_stats(rest),
        "test" => test_cmd::cmd_test(rest),
        "schema-audit" => schema_audit_cmd::cmd_schema_audit(rest),
        "tune-router" => tune_router_cmd::cmd_tune_router(rest),
        "policy-matrix" => policy_matrix_cmd::cmd_policy_matrix(rest),
        "decompile" => decompile_cmd::cmd_decompile(rest),
        "policy-diff" => policy_diff_cmd::cmd_policy_diff(rest),
        "sarif" => sarif_cmd::cmd_sarif(rest),
        "fuzz-route" => fuzz_route_cmd::cmd_fuzz_route(rest),
        "cosign" => cosign_cmd::cmd_cosign(rest),
        "ci-init" => ci_init_cmd::cmd_ci_init(rest),
        "trace-viz" => trace_viz_cmd::cmd_trace_viz(rest),
        "quant-audit" => quant_audit_cmd::cmd_quant_audit(rest),
        "registry-index" => registry_index_cmd::cmd_registry_index(rest),
        "changelog" => changelog_cmd::cmd_changelog(rest),
        "shard-audit" => shard_audit_cmd::cmd_shard_audit(rest),
        "trace-assert" => trace_assert_cmd::cmd_trace_assert(rest),
        "trace-diff" => trace_diff_cmd::cmd_trace_diff(rest),
        "lint-triggers" => lint_triggers_cmd::cmd_lint_triggers(rest),
        "attest-verify" => attest_verify_cmd::cmd_attest_verify(rest),
        "size-report" => size_report_cmd::cmd_size_report(rest),
        "graph-viz" => graph_viz_cmd::cmd_graph_viz(rest),
        "snapshot" => snapshot_cmd::cmd_snapshot(rest),
        "upgrade-check" => upgrade_check_cmd::cmd_upgrade_check(rest),
        "coverage" => coverage_cmd::cmd_coverage(rest),
        "scorecard" => scorecard_cmd::cmd_scorecard(rest),
        "register-audit" => register_audit_cmd::cmd_register_audit(rest),
        "fleet-report" => fleet_report_cmd::cmd_fleet_report(rest),
        "fingerprint" => fingerprint_cmd::cmd_fingerprint(rest),
        "escape-audit" => escape_audit_cmd::cmd_escape_audit(rest),
        "blast-radius" => blast_radius_cmd::cmd_blast_radius(rest),
        "doc-gen" => doc_gen_cmd::cmd_doc_gen(rest),
        "perf-gate" => perf_gate_cmd::cmd_perf_gate(rest),
        "edge-audit" => edge_audit_cmd::cmd_edge_audit(rest),
        "release-notes" => release_notes_cmd::cmd_release_notes(rest),
        "tool-overlap" => tool_overlap_cmd::cmd_tool_overlap(rest),
        "shard-dedup" => shard_dedup_cmd::cmd_shard_dedup(rest),
        "compliance-gate" => compliance_gate_cmd::cmd_compliance_gate(rest),
        "vector-audit" => vector_audit_cmd::cmd_vector_audit(rest),
        "token-map" => token_map_cmd::cmd_token_map(rest),
        "badge" => badge_cmd::cmd_badge(rest),
        "orphan-audit" => orphan_audit_cmd::cmd_orphan_audit(rest),
        "repro-check" => repro_check_cmd::cmd_repro_check(rest),
        "matrix" => matrix_cmd::cmd_matrix(rest),
        "confidence-hist" => confidence_hist_cmd::cmd_confidence_hist(rest),
        "risk-report" => risk_report_cmd::cmd_risk_report(rest),
        "secret-scan" => secret_scan_cmd::cmd_secret_scan(rest),
        "header" => header_cmd::cmd_header(rest),
        "skills" => skills_cmd::cmd_skills(rest),
        "compress-est" => compress_est_cmd::cmd_compress_est(rest),
        "node-info" => node_info_cmd::cmd_node_info(rest),
        "tool-info" => tool_info_cmd::cmd_tool_info(rest),
        "stats" => stats_cmd::cmd_stats(rest),
        "shard-info" => shard_info_cmd::cmd_shard_info(rest),
        "checksum" => checksum_cmd::cmd_checksum(rest),
        "grep" => grep_cmd::cmd_grep(rest),
        "path" => path_cmd::cmd_path(rest),
        "entrypoints" => entrypoints_cmd::cmd_entrypoints(rest),
        "terminals" => terminals_cmd::cmd_terminals(rest),
        "cycles" => cycles_cmd::cmd_cycles(rest),
        "depth" => depth_cmd::cmd_depth(rest),
        "degree" => degree_cmd::cmd_degree(rest),
        "scc" => scc_cmd::cmd_scc(rest),
        "topo" => topo_cmd::cmd_topo(rest),
        "density" => density_cmd::cmd_density(rest),
        "lineage" => lineage_cmd::cmd_lineage(rest),
        "edges" => edges_cmd::cmd_edges(rest),
        "summary" => summary_cmd::cmd_summary(rest),
        "hotspots" => hotspots_cmd::cmd_hotspots(rest),
        "sinks" => sinks_cmd::cmd_sinks(rest),
        "loops" => loops_cmd::cmd_loops(rest),
        "girth" => girth_cmd::cmd_girth(rest),
        "diameter" => diameter_cmd::cmd_diameter(rest),
        "bridges" => bridges_cmd::cmd_bridges(rest),
        other => Err(format!(
            "unknown command '{other}'. Run 'taut --help' for usage."
        )),
    }
}

fn main() -> ExitCode {
    match dispatch(env::args()) {
        Ok(output) => {
            println!("{output}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_prints_usage() {
        let out = dispatch(["taut", "--help"]).expect("help should succeed");
        assert!(out.contains("USAGE:"));
        assert!(out.contains("compile"));
        assert!(out.contains("merge"));
        assert!(out.contains("inspect"));
        assert!(out.contains("route"));
        assert!(out.contains("run"));
        assert!(out.contains("bench"));
        assert!(out.contains("dump"));
        assert!(out.contains("diff"));
        assert!(out.contains("check"));
        assert!(out.contains("replay"));
        assert!(out.contains("init"));
        assert!(out.contains("verify"));
        assert!(out.contains("audit-routing"));
        assert!(out.contains("lock"));
        assert!(out.contains("optimize"));
        assert!(out.contains("migrate"));
        assert!(out.contains("extract"));
        assert!(out.contains("sim"));
        assert!(out.contains("sign"));
        assert!(out.contains("compat"));
        assert!(out.contains("catalog"));
        assert!(out.contains("explain-route"));
        assert!(out.contains("profile"));
        assert!(out.contains("doctor"));
        assert!(out.contains("fmt"));
        assert!(out.contains("patch"));
        assert!(out.contains("gen-corpus"));
        assert!(out.contains("release-check"));
        assert!(out.contains("completions"));
        assert!(out.contains("sbom"));
        assert!(out.contains("conflict-check"));
        assert!(out.contains("budget-gate"));
        assert!(out.contains("graph-check"));
        assert!(out.contains("trace-stats"));
        assert!(out.contains("test"));
        assert!(out.contains("schema-audit"));
        assert!(out.contains("tune-router"));
        assert!(out.contains("policy-matrix"));
        assert!(out.contains("decompile"));
        assert!(out.contains("policy-diff"));
        assert!(out.contains("sarif"));
        assert!(out.contains("fuzz-route"));
        assert!(out.contains("cosign"));
        assert!(out.contains("ci-init"));
        assert!(out.contains("trace-viz"));
        assert!(out.contains("quant-audit"));
        assert!(out.contains("registry-index"));
        assert!(out.contains("changelog"));
        assert!(out.contains("shard-audit"));
        assert!(out.contains("trace-assert"));
        assert!(out.contains("trace-diff"));
        assert!(out.contains("lint-triggers"));
        assert!(out.contains("attest-verify"));
        assert!(out.contains("size-report"));
        assert!(out.contains("graph-viz"));
        assert!(out.contains("snapshot"));
        assert!(out.contains("upgrade-check"));
        assert!(out.contains("coverage"));
        assert!(out.contains("scorecard"));
        assert!(out.contains("register-audit"));
        assert!(out.contains("fleet-report"));
        assert!(out.contains("fingerprint"));
        assert!(out.contains("escape-audit"));
        assert!(out.contains("blast-radius"));
        assert!(out.contains("doc-gen"));
        assert!(out.contains("perf-gate"));
        assert!(out.contains("edge-audit"));
        assert!(out.contains("release-notes"));
        assert!(out.contains("tool-overlap"));
        assert!(out.contains("shard-dedup"));
        assert!(out.contains("compliance-gate"));
        assert!(out.contains("vector-audit"));
        assert!(out.contains("token-map"));
        assert!(out.contains("badge"));
        assert!(out.contains("orphan-audit"));
        assert!(out.contains("repro-check"));
        assert!(out.contains("matrix"));
        assert!(out.contains("confidence-hist"));
        assert!(out.contains("risk-report"));
        assert!(out.contains("secret-scan"));
        assert!(out.contains("header"));
        assert!(out.contains("skills"));
        assert!(out.contains("compress-est"));
        assert!(out.contains("node-info"));
        assert!(out.contains("tool-info"));
        assert!(out.contains("stats"));
        assert!(out.contains("shard-info"));
        assert!(out.contains("checksum"));
        assert!(out.contains("grep"));
        assert!(out.contains("path"));
        assert!(out.contains("entrypoints"));
        assert!(out.contains("terminals"));
        assert!(out.contains("cycles"));
        assert!(out.contains("depth"));
        assert!(out.contains("degree"));
        assert!(out.contains("scc"));
        assert!(out.contains("topo"));
        assert!(out.contains("density"));
        assert!(out.contains("lineage"));
        assert!(out.contains("edges"));
        assert!(out.contains("summary"));
        assert!(out.contains("hotspots"));
        assert!(out.contains("sinks"));
        assert!(out.contains("loops"));
        assert!(out.contains("girth"));
        assert!(out.contains("diameter"));
        assert!(out.contains("bridges"));
    }

    #[test]
    fn version_reports_format_and_zero_overhead() {
        let out = dispatch(["taut", "--version"]).expect("version should succeed");
        assert!(out.contains("bundle format v1.0"));
        assert!(out.contains("idle context 0 tokens"));
    }

    #[test]
    fn unknown_command_returns_error() {
        let err = dispatch(["taut", "bogus"]).expect_err("unknown command must fail");
        assert!(err.contains("unknown command 'bogus'"));
    }

    #[test]
    fn subcommand_help_works_for_route_run_and_bench() {
        let route_help = dispatch(["taut", "route", "--help"]).expect("route help");
        assert!(route_help.contains("--query"));
        let run_help = dispatch(["taut", "run", "--help"]).expect("run help");
        assert!(run_help.contains("--trace"));
        let bench_help = dispatch(["taut", "bench", "--help"]).expect("bench help");
        assert!(bench_help.contains("--skills"));
        let dump_help = dispatch(["taut", "dump", "--help"]).expect("dump help");
        assert!(dump_help.contains("--format"));
        let diff_help = dispatch(["taut", "diff", "--help"]).expect("diff help");
        assert!(diff_help.contains("--json"));
        let check_help = dispatch(["taut", "check", "--help"]).expect("check help");
        assert!(check_help.contains("--strict"));
        let replay_help = dispatch(["taut", "replay", "--help"]).expect("replay help");
        assert!(replay_help.contains("--trace"));
        let init_help = dispatch(["taut", "init", "--help"]).expect("init help");
        assert!(init_help.contains("--template"));
        let verify_help = dispatch(["taut", "verify", "--help"]).expect("verify help");
        assert!(verify_help.contains("--deny-side-effect"));
        let audit_help = dispatch(["taut", "audit-routing", "--help"]).expect("audit-routing help");
        assert!(audit_help.contains("--corpus"));
        let lock_help = dispatch(["taut", "lock", "--help"]).expect("lock help");
        assert!(lock_help.contains("--check"));
        let opt_help = dispatch(["taut", "optimize", "--help"]).expect("optimize help");
        assert!(opt_help.contains("--dry-run"));
        let mig_help = dispatch(["taut", "migrate", "--help"]).expect("migrate help");
        assert!(mig_help.contains("--tools"));
        let fmt_help = dispatch(["taut", "fmt", "--help"]).expect("fmt help");
        assert!(fmt_help.contains("--check"));
        let patch_help = dispatch(["taut", "patch", "--help"]).expect("patch help");
        assert!(patch_help.contains("--min-confidence"));
        let corpus_help = dispatch(["taut", "gen-corpus", "--help"]).expect("gen-corpus help");
        assert!(corpus_help.contains("--variants"));
        let rel_help = dispatch(["taut", "release-check", "--help"]).expect("release-check help");
        assert!(rel_help.contains("--baseline"));
        let comp_help = dispatch(["taut", "completions", "--help"]).expect("completions help");
        assert!(comp_help.contains("markdown"));
        let sbom_help = dispatch(["taut", "sbom", "--help"]).expect("sbom help");
        assert!(sbom_help.contains("cyclonedx"));
        let conf_help =
            dispatch(["taut", "conflict-check", "--help"]).expect("conflict-check help");
        assert!(conf_help.contains("--allow-tool-overlap"));
    }
}
