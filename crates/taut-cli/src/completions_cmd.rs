use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

const COMPLETIONS_USAGE: &str = "\
USAGE:
    taut completions <bash|zsh|fish|markdown> [OPTIONS]

OPTIONS:
    -o, --out <FILE>    Write generated completions/reference to FILE (default: stdout)
    -h, --help          Print help for completions";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionTarget {
    Bash,
    Zsh,
    Fish,
    Markdown,
}

#[derive(Debug, Clone, Copy)]
pub struct CommandSpec {
    pub name: &'static str,
    pub summary: &'static str,
    pub flags: &'static [&'static str],
}

pub const COMMAND_REGISTRY: &[CommandSpec] = &[
    CommandSpec {
        name: "compile",
        summary: "Compile .taut.toml skill manifests into a single .taut bundle",
        flags: &["-o", "--out", "--name", "--version", "--vector-dim", "--collision-threshold", "--strict"],
    },
    CommandSpec {
        name: "merge",
        summary: "Merge multiple .taut bundles with deterministic ID remapping & collision checks",
        flags: &["-o", "--out", "--name", "--version", "--collision-threshold"],
    },
    CommandSpec {
        name: "inspect",
        summary: "Inspect .taut bundle size, shard token budgets, tool scopes, and collision audit",
        flags: &["--collision-threshold", "--json"],
    },
    CommandSpec {
        name: "route",
        summary: "Run zero-token local routing diagnostics against a .taut bundle",
        flags: &["--query", "--top-k", "--ambiguity-margin", "--json"],
    },
    CommandSpec {
        name: "run",
        summary: "Execute a .taut bundle via the deterministic harness with token-savings report",
        flags: &["--query", "--trace-out", "--deny-side-effect", "--allow-tool", "--json"],
    },
    CommandSpec {
        name: "bench",
        summary: "Benchmark local quantized routing latency (p50/p99) and token-footprint savings",
        flags: &["--skills", "--iterations", "--vector-dim", "--json"],
    },
    CommandSpec {
        name: "dump",
        summary: "Disassemble a .taut bundle into Mermaid/DOT graph, shard inventory, and tool matrix",
        flags: &["--format", "-o", "--out"],
    },
    CommandSpec {
        name: "diff",
        summary: "Compare two .taut bundles for metadata, shard, tool, graph, and vector deltas",
        flags: &["--json"],
    },
    CommandSpec {
        name: "check",
        summary: "Lint and validate .taut.toml manifests and multi-skill collisions without emitting a bundle",
        flags: &["--strict", "--collision-threshold", "--json"],
    },
    CommandSpec {
        name: "replay",
        summary: "Replay an NDJSON ExecutionTrace against a .taut bundle to verify zero regressions",
        flags: &["--trace", "--query", "--json"],
    },
    CommandSpec {
        name: "init",
        summary: "Scaffold a spec-compliant starter .taut.toml skill manifest (single or workflow)",
        flags: &["--template", "-o", "--out", "--force"],
    },
    CommandSpec {
        name: "verify",
        summary: "Verify .taut bundle CRC32 integrity and enforce CI size, budget, and side-effect policies",
        flags: &[
            "--sig",
            "--hmac-key-file",
            "--hmac-key-env",
            "--require-reproducible",
            "--max-bundle-bytes",
            "--max-shard-tokens",
            "--max-tools-per-node",
            "--deny-side-effect",
            "--json",
        ],
    },
    CommandSpec {
        name: "audit-routing",
        summary: "Evaluate local quantized routing accuracy, confusion pairs, and escape-hatch rates",
        flags: &["-c", "--corpus", "--format", "--ambiguity-margin", "--min-accuracy", "--max-escape-rate", "--json"],
    },
    CommandSpec {
        name: "lock",
        summary: "Generate or verify a deterministic taut.lock digest pinning manifests and .taut bundle",
        flags: &["-b", "--bundle", "-o", "--out", "--check", "--vector-dim", "--collision-threshold", "--json"],
    },
    CommandSpec {
        name: "optimize",
        summary: "Prune unreachable nodes, unused shards/tools, and duplicate vectors from a .taut bundle",
        flags: &["-o", "--out", "--dry-run", "--json"],
    },
    CommandSpec {
        name: "migrate",
        summary: "Analyze legacy SKILL.md / JSON tool dumps and scaffold a budget-compliant .taut.toml",
        flags: &["--tools", "-o", "--out", "--name", "--json"],
    },
    CommandSpec {
        name: "extract",
        summary: "Extract a single skill or entry-node subset, or split a multi-skill .taut bundle",
        flags: &["--skill", "--entry-node", "-o", "--out", "--split-dir", "--json"],
    },
    CommandSpec {
        name: "sim",
        summary: "Simulate a scripted multi-turn JSONL session with register-isolation and token metrics",
        flags: &["--script", "--max-escape-rate", "--deny-side-effect", "--allow-tool", "--json"],
    },
    CommandSpec {
        name: "sign",
        summary: "Generate a detached HMAC-SHA256 provenance signature (.taut.sig) for a .taut bundle",
        flags: &["--key-file", "--key-env", "--key-id", "--signer", "-o", "--out", "--json"],
    },
    CommandSpec {
        name: "compat",
        summary: "Check contract compatibility between old and new .taut bundles for breaking changes",
        flags: &["--strict", "--json"],
    },
    CommandSpec {
        name: "catalog",
        summary: "Scan a directory of .taut bundles and emit a deterministic JSON/Markdown catalog",
        flags: &["--format", "-o", "--out", "--recursive"],
    },
    CommandSpec {
        name: "explain-route",
        summary: "Explain zero-token quantized routing scores, bucket attributions, and margin deltas",
        flags: &["--query", "--top-k", "--top-buckets", "--ambiguity-margin", "--json"],
    },
    CommandSpec {
        name: "profile",
        summary: "Profile exact byte ownership across sections, heaviest entities, and optimization headroom",
        flags: &["--top", "--json"],
    },
    CommandSpec {
        name: "doctor",
        summary: "Run unified CI health check (CRC32, budgets, collisions, headroom, HMAC signature)",
        flags: &["--sig", "--hmac-key-file", "--hmac-key-env", "--collision-threshold", "--max-bundle-bytes", "--strict", "--json"],
    },
    CommandSpec {
        name: "fmt",
        summary: "Canonically format or check .taut.toml skill manifests deterministically",
        flags: &["--check", "-w", "--write", "--sort", "--json"],
    },
    CommandSpec {
        name: "patch",
        summary: "Deterministically patch .taut bundle metadata, routing thresholds, and escape policies",
        flags: &[
            "-o",
            "--out",
            "--name",
            "--version",
            "--compiler-version",
            "--epoch",
            "--min-confidence",
            "--priority",
            "--target-node",
            "--escape-min-confidence",
            "--max-retries",
            "--node",
            "--dry-run",
            "--json",
        ],
    },
    CommandSpec {
        name: "gen-corpus",
        summary: "Synthesize a deterministic offline TSV/JSONL routing evaluation corpus from a .taut bundle",
        flags: &["-o", "--out", "--format", "-m", "--manifest", "--variants", "--negatives", "--no-header", "--json"],
    },
    CommandSpec {
        name: "release-check",
        summary: "Run unified v1.0 pre-release gate (doctor, lock, compat, HMAC sig, routing corpus)",
        flags: &[
            "--lock",
            "--baseline",
            "--corpus",
            "--min-accuracy",
            "--max-escape-rate",
            "--sig",
            "--hmac-key-file",
            "--hmac-key-env",
            "--collision-threshold",
            "--max-bundle-bytes",
            "--strict",
            "--json",
        ],
    },
    CommandSpec {
        name: "completions",
        summary: "Generate deterministic bash/zsh/fish shell completions or Markdown CLI reference",
        flags: &["-o", "--out"],
    },
    CommandSpec {
        name: "sbom",
        summary: "Export deterministic SPDX/CycloneDX/JSON SBOM and capability inventory for a .taut bundle",
        flags: &["--format", "-o", "--out"],
    },
    CommandSpec {
        name: "conflict-check",
        summary: "Scan multiple .taut bundles for cross-bundle routing, skill, and tool conflicts",
        flags: &["--threshold", "--allow-tool-overlap", "--json"],
    },
    CommandSpec {
        name: "budget-gate",
        summary: "Gate candidate .taut bundles against baseline token, byte, and routing latency budgets",
        flags: &["--max-token-delta", "--max-total-token-delta", "--max-byte-delta", "--max-p99-us", "--max-p99-delta-us", "--iterations", "--json"],
    },
    CommandSpec {
        name: "graph-check",
        summary: "Verify state-graph reachability, termination, cycles, max depth, and register dataflow",
        flags: &["--max-depth", "--forbid-cycles", "--strict", "--json"],
    },
    CommandSpec {
        name: "trace-stats",
        summary: "Aggregate NDJSON execution traces into pruning savings, escape-rate, and tool reports",
        flags: &["--bundle", "--format", "--json", "-o", "--out"],
    },
    CommandSpec {
        name: "test",
        summary: "Run a declarative JSONL smoke-test suite against a .taut bundle with CI exit codes",
        flags: &["-s", "--suite", "--deny-side-effect", "--allow-tool", "--ambiguity-margin", "--max-retries", "--max-steps", "--fail-fast", "--json"],
    },
    CommandSpec {
        name: "schema-audit",
        summary: "Audit compiled tool JSON schemas, side-effect alignment, and node tool-scope caps",
        flags: &["--max-schema-bytes", "--max-properties", "--max-tools-per-node", "--require-required-fields", "--forbid-side-effect", "--strict", "--json"],
    },
    CommandSpec {
        name: "tune-router",
        summary: "Sweep routing confidence thresholds and ambiguity margins offline on a labeled corpus",
        flags: &["-c", "--corpus", "--format", "--confidences", "--margins", "--min-accuracy", "--max-escape-rate", "--top", "--json"],
    },
    CommandSpec {
        name: "policy-matrix",
        summary: "Export deterministic per-skill, per-node capability and security review matrix",
        flags: &["--format", "--json", "-o", "--out"],
    },
    CommandSpec {
        name: "decompile",
        summary: "Reconstruct canonical .taut.toml skill manifests from a compiled .taut bundle",
        flags: &["-o", "--out", "--force", "--json"],
    },
    CommandSpec {
        name: "policy-diff",
        summary: "Diff per-node side-effect ceilings, tools, and register/retry drift between bundles",
        flags: &["--fail-on-escalation", "--json"],
    },
    CommandSpec {
        name: "sarif",
        summary: "Run static graph, schema, and budget checks and emit a SARIF 2.1.0 JSON report",
        flags: &["-o", "--out", "--max-schema-bytes", "--max-shard-tokens", "--max-tools-per-node", "--strict"],
    },
    CommandSpec {
        name: "fuzz-route",
        summary: "Stress-test local routing stability under deterministic query perturbations",
        flags: &["-c", "--corpus", "--seed", "--mutations", "--max-flip-rate", "--json"],
    },
    CommandSpec {
        name: "cosign",
        summary: "Verify multi-signer HMAC-SHA256 signature quorums and key-rotation policies",
        flags: &[
            "--sig",
            "--keys",
            "--threshold",
            "--allow-key-id",
            "--require-distinct-signers",
            "--reject-grace",
            "--json",
        ],
    },
    CommandSpec {
        name: "ci-init",
        summary: "Generate deterministic GitHub Actions or GitLab CI bundle-verification workflows",
        flags: &["--provider", "--manifests", "--bundle", "--baseline", "-o", "--out", "--force"],
    },
    CommandSpec {
        name: "trace-viz",
        summary: "Render per-turn context budgets, pruned savings, and transitions from an NDJSON trace",
        flags: &["--format", "-o", "--out"],
    },
    CommandSpec {
        name: "quant-audit",
        summary: "Measure int8 quantization SNR, cosine drift, and footprint trade-offs across dims",
        flags: &["-c", "--corpus", "--dims", "--max-drift", "--json"],
    },
    CommandSpec {
        name: "registry-index",
        summary: "Build or verify a deterministic static registry index and digest manifest for a dir",
        flags: &["-o", "--out", "--verify", "--strict"],
    },
    CommandSpec {
        name: "changelog",
        summary: "Generate structured Markdown or JSON release notes between two .taut bundles",
        flags: &["--format", "--json", "--fail-on-breaking", "-o", "--out"],
    },
    CommandSpec {
        name: "shard-audit",
        summary: "Analyze prompt shards for bloat, near-duplicates, and undeclared registers",
        flags: &["--max-dup-ratio", "--max-shard-tokens", "--strict", "--json"],
    },
    CommandSpec {
        name: "trace-assert",
        summary: "Validate runtime NDJSON execution traces against strict SLA and token gates",
        flags: &[
            "--max-prompt-tokens",
            "--max-steps",
            "--max-escalation-tokens",
            "--min-pruning-saved",
            "--forbid-escape",
            "--forbid-policy-block",
            "--require-completed",
            "--json",
        ],
    },
    CommandSpec {
        name: "trace-diff",
        summary: "Compare two NDJSON execution traces for route drift and token regressions",
        flags: &[
            "--max-prompt-delta",
            "--fail-on-route-drift",
            "--fail-on-new-escape",
            "--json",
        ],
    },
    CommandSpec {
        name: "lint-triggers",
        summary: "Lint source manifests for sparse, stop-word-heavy, or colliding triggers",
        flags: &["--min-triggers", "--max-overlap", "--strict", "--json"],
    },
    CommandSpec {
        name: "attest-verify",
        summary: "Cross-verify a .taut bundle against lockfile, registry index, and SBOM digests",
        flags: &["--lock", "--index", "--sbom", "--json"],
    },
    CommandSpec {
        name: "size-report",
        summary: "Break down a .taut bundle byte footprint by section and enforce size budgets",
        flags: &["--budget-bytes", "--top", "--json"],
    },
    CommandSpec {
        name: "graph-viz",
        summary: "Render compiled state-machine DAG topology as Mermaid or Graphviz DOT",
        flags: &["--format", "-o", "--out"],
    },
    CommandSpec {
        name: "snapshot",
        summary: "Record or verify golden routing targets and shard token counts over a corpus",
        flags: &["--corpus", "--snapshot", "--update", "--json"],
    },
    CommandSpec {
        name: "upgrade-check",
        summary: "Verify drop-in upgrade safety between an old and new .taut bundle",
        flags: &["--allow-removed-tools", "--max-size-growth-pct", "--json"],
    },
    CommandSpec {
        name: "coverage",
        summary: "Measure per-node routing coverage and dead triggers over a query corpus",
        flags: &["--corpus", "--min-node-coverage", "--json"],
    },
    CommandSpec {
        name: "scorecard",
        summary: "Compute a weighted 0-100 executive health scorecard for a .taut bundle",
        flags: &["--min-score", "--json"],
    },
    CommandSpec {
        name: "register-audit",
        summary: "Audit register reads/writes across the state-machine DAG for dataflow hazards",
        flags: &["--strict", "--json"],
    },
    CommandSpec {
        name: "fleet-report",
        summary: "Scan a directory or list of .taut bundles for fleet health and budgets",
        flags: &["--max-bytes", "--max-shard-tokens", "--json"],
    },
    CommandSpec {
        name: "fingerprint",
        summary: "Compute content-addressed section SHA-256 fingerprints across .taut bundles",
        flags: &["--json"],
    },
    CommandSpec {
        name: "escape-audit",
        summary: "Audit per-node EscapePolicy retry budgets and confidence floors",
        flags: &["--max-retries", "--min-confidence", "--json"],
    },
    CommandSpec {
        name: "blast-radius",
        summary: "Map per-node reachable side-effect classes and enforce irreversible caps",
        flags: &["--max-irreversible", "--json"],
    },
    CommandSpec {
        name: "doc-gen",
        summary: "Generate a deterministic Markdown spec card for a compiled .taut bundle",
        flags: &["-o", "--output"],
    },
    CommandSpec {
        name: "perf-gate",
        summary: "Benchmark local quantized routing latency and enforce size/p99 CI budgets",
        flags: &["--corpus", "--iterations", "--max-p99-us", "--max-bundle-kb", "--json"],
    },
    CommandSpec {
        name: "edge-audit",
        summary: "Audit per-node transition priorities, shadowed Always edges, and self-loops",
        flags: &["--strict", "--json"],
    },
    CommandSpec {
        name: "release-notes",
        summary: "Generate a deterministic Markdown release-notes diff between two .taut bundles",
        flags: &["-o", "--output"],
    },
    CommandSpec {
        name: "tool-overlap",
        summary: "Detect shared tool names, schema mismatches, and side-effect divergences across bundles",
        flags: &["--fail-on-conflict", "--json"],
    },
    CommandSpec {
        name: "shard-dedup",
        summary: "Hash prompt shards across bundles to quantify duplicate bytes and dedup savings",
        flags: &["--min-bytes", "--json"],
    },
    CommandSpec {
        name: "compliance-gate",
        summary: "Run single-pass enterprise compliance checks over zero-idle, tokens, retries, and irreversible tools",
        flags: &["--forbid-irreversible", "--max-shard-tokens", "--max-retries", "--max-tools-per-node", "--json"],
    },
    CommandSpec {
        name: "vector-audit",
        summary: "Audit quantized routing vectors for inter-node cosine separation margins",
        flags: &["--min-separation", "--json"],
    },
    CommandSpec {
        name: "token-map",
        summary: "Compute worst-case per-turn active token usage per node while proving 0 idle tokens",
        flags: &["--max-turn-tokens", "--json"],
    },
    CommandSpec {
        name: "badge",
        summary: "Export a self-contained SVG, Markdown, or Shields JSON health badge for a bundle",
        flags: &["--format", "-o", "--output"],
    },
    CommandSpec {
        name: "orphan-audit",
        summary: "Detect unreachable graph nodes, unreferenced prompt shards, and orphan tools",
        flags: &["--strict", "--json"],
    },
    CommandSpec {
        name: "repro-check",
        summary: "Compare two compiled bundles byte-for-byte and section-by-section for reproducibility",
        flags: &["--json"],
    },
    CommandSpec {
        name: "matrix",
        summary: "Export a node-by-tool-by-shard incidence matrix in Markdown, CSV, or JSON",
        flags: &["--format"],
    },
    CommandSpec {
        name: "confidence-hist",
        summary: "Bucket routing vector min_confidence thresholds into deterministic histogram bins",
        flags: &["--bins", "--json"],
    },
    CommandSpec {
        name: "risk-report",
        summary: "Score attached tools by SideEffectClass with optional CI risk threshold gating",
        flags: &["--max-risk-score", "--json"],
    },
    CommandSpec {
        name: "secret-scan",
        summary: "Scan compiled prompt shards, tool schemas, and metadata for accidental secrets",
        flags: &["--json"],
    },
    CommandSpec {
        name: "header",
        summary: "Inspect low-level binary header fields, section offsets, and CRC32 checksums",
        flags: &["--json"],
    },
    CommandSpec {
        name: "skills",
        summary: "List and filter compiled skills alongside bundle-wide token and entity counts",
        flags: &["--filter", "--json"],
    },
    CommandSpec {
        name: "compress-est",
        summary: "Estimate deterministic whitespace and dictionary compression savings for a bundle",
        flags: &["--json"],
    },
    CommandSpec {
        name: "node-info",
        summary: "Inspect one graph node (prompt shard, tools, transitions, registers, and vectors)",
        flags: &["--node", "--json"],
    },
    CommandSpec {
        name: "tool-info",
        summary: "Inspect one tool (compact schema, side-effect class, flags, and referencing nodes)",
        flags: &["--tool", "--json"],
    },
    CommandSpec {
        name: "stats",
        summary: "Emit a compact one-line bundle telemetry summary for CI logs and dashboards",
        flags: &["--json"],
    },
    CommandSpec {
        name: "shard-info",
        summary: "Inspect one prompt shard (text, bytes, tokens, flags, and referencing nodes)",
        flags: &["--shard", "--json"],
    },
    CommandSpec {
        name: "checksum",
        summary: "Print whole-file CRC32, per-section CRC32s, and FNV-1a digest with optional --verify",
        flags: &["--verify", "--json"],
    },
    CommandSpec {
        name: "grep",
        summary: "Search compiled skills, prompt shards, and tool schemas for a keyword pattern",
        flags: &["--ignore-case", "--json"],
    },
    CommandSpec {
        name: "path",
        summary: "Compute the shortest directed transition path between two graph nodes via BFS",
        flags: &["--from", "--to", "--json"],
    },
    CommandSpec {
        name: "entrypoints",
        summary: "List vector-targeted entry nodes with vector counts and reachable subgraph sizes",
        flags: &["--json"],
    },
    CommandSpec {
        name: "terminals",
        summary: "List nodes transitioning to Terminal or EscapeHatch with their escape actions",
        flags: &["--json"],
    },
    CommandSpec {
        name: "cycles",
        summary: "Detect directed cycles in the state graph via deterministic DFS",
        flags: &["--fail-on-cycle", "--json"],
    },
    CommandSpec {
        name: "depth",
        summary: "Compute per-entrypoint max hop depth and overall finite graph diameter",
        flags: &["--json"],
    },
    CommandSpec {
        name: "degree",
        summary: "Report node fan-in and fan-out degrees with optional --max-out CI gate",
        flags: &["--max-out", "--json"],
    },
    CommandSpec {
        name: "scc",
        summary: "Compute strongly connected components via deterministic Tarjan DFS",
        flags: &["--json"],
    },
    CommandSpec {
        name: "topo",
        summary: "Compute deterministic Kahn topological order and layer depths",
        flags: &["--json"],
    },
    CommandSpec {
        name: "density",
        summary: "Report graph edge density, branching factor, and isolated node count",
        flags: &["--json"],
    },
    CommandSpec {
        name: "lineage",
        summary: "Inspect upstream ancestors and downstream descendants of a graph node",
        flags: &["--node", "--json"],
    },
    CommandSpec {
        name: "edges",
        summary: "Export every directed transition edge in text, CSV, or JSON format",
        flags: &["--format", "--json"],
    },
    CommandSpec {
        name: "summary",
        summary: "Emit a compact one-shot operational executive bundle summary",
        flags: &["--json"],
    },
    CommandSpec {
        name: "hotspots",
        summary: "Rank graph nodes by combined fan-in and fan-out degree",
        flags: &["--top", "--json"],
    },
    CommandSpec {
        name: "sinks",
        summary: "Classify sink nodes into terminal, escape-only, or dead-end buckets",
        flags: &["--fail-on-dead-end", "--json"],
    },
    CommandSpec {
        name: "loops",
        summary: "Detect direct self-loops and mutual 2-cycles in the state graph",
        flags: &["--fail-on-loop", "--json"],
    },
    CommandSpec {
        name: "girth",
        summary: "Compute the shortest directed cycle length (girth) and witness cycle",
        flags: &["--json"],
    },
    CommandSpec {
        name: "diameter",
        summary: "Compute directed graph diameter, witness pair, and average shortest path",
        flags: &["--json"],
    },
    CommandSpec {
        name: "bridges",
        summary: "Audit undirected bridges and articulation points in the state graph",
        flags: &["--json"],
    },
];

pub fn cmd_completions(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(COMPLETIONS_USAGE.to_owned());
    }

    let mut target: Option<CompletionTarget> = None;
    let mut out_path: Option<PathBuf> = None;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--out" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for `-o/--out`".to_owned())?;
                out_path = Some(PathBuf::from(val));
            }
            other if other.starts_with('-') => {
                return Err(format!(
                    "unknown option '{other}' for `taut completions`. Run `taut completions --help`."
                ));
            }
            raw => {
                if target.is_some() {
                    return Err(format!(
                        "unexpected extra argument `{raw}`. Expected one of: bash, zsh, fish, markdown."
                    ));
                }
                target = Some(match raw.to_ascii_lowercase().as_str() {
                    "bash" => CompletionTarget::Bash,
                    "zsh" => CompletionTarget::Zsh,
                    "fish" => CompletionTarget::Fish,
                    "markdown" | "md" => CompletionTarget::Markdown,
                    _ => {
                        return Err(format!(
                            "unsupported completion target `{raw}` (expected bash, zsh, fish, or markdown)"
                        ));
                    }
                });
            }
        }
        i += 1;
    }

    let target = target.ok_or_else(|| {
        "missing target <bash|zsh|fish|markdown>. Run `taut completions --help`.".to_owned()
    })?;

    let content = render_completions(target);
    if let Some(path) = out_path {
        fs::write(&path, &content)
            .map_err(|e| format!("failed to write `{}`: {e}", path.display()))?;
        Ok(format!(
            "taut completions: wrote {} ({} bytes, {} commands)",
            path.display(),
            content.len(),
            COMMAND_REGISTRY.len()
        ))
    } else {
        Ok(content.trim_end_matches('\n').to_owned())
    }
}

pub fn render_completions(target: CompletionTarget) -> String {
    match target {
        CompletionTarget::Bash => render_bash(),
        CompletionTarget::Zsh => render_zsh(),
        CompletionTarget::Fish => render_fish(),
        CompletionTarget::Markdown => render_markdown(),
    }
}

fn render_bash() -> String {
    let mut out = String::new();
    let names: Vec<&str> = COMMAND_REGISTRY.iter().map(|c| c.name).collect();
    let _ = writeln!(
        out,
        "# Bash completion for taut (generated by `taut completions bash`)"
    );
    let _ = writeln!(out, "_taut_completions() {{");
    let _ = writeln!(out, "    local cur prev cmd");
    let _ = writeln!(out, "    COMPREPLY=()");
    let _ = writeln!(out, "    cur=\"${{COMP_WORDS[COMP_CWORD]}}\"");
    let _ = writeln!(out, "    prev=\"${{COMP_WORDS[COMP_CWORD-1]}}\"");
    let _ = writeln!(out, "    if [[ ${{COMP_CWORD}} -eq 1 ]]; then");
    let _ = writeln!(
        out,
        "        COMPREPLY=( $(compgen -W \"{} -h --help -V --version\" -- \"${{cur}}\") )",
        names.join(" ")
    );
    let _ = writeln!(out, "        return 0");
    let _ = writeln!(out, "    fi");
    let _ = writeln!(out, "    cmd=\"${{COMP_WORDS[1]}}\"");
    let _ = writeln!(out, "    case \"${{cmd}}\" in");
    for spec in COMMAND_REGISTRY {
        let mut opts = spec.flags.join(" ");
        if !opts.is_empty() {
            opts.push(' ');
        }
        opts.push_str("-h --help");
        let _ = writeln!(out, "        {})", spec.name);
        let _ = writeln!(
            out,
            "            COMPREPLY=( $(compgen -W \"{opts}\" -- \"${{cur}}\") )"
        );
        let _ = writeln!(out, "            ;;");
    }
    let _ = writeln!(out, "    esac");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out, "complete -o default -F _taut_completions taut");
    out
}

fn render_zsh() -> String {
    let mut out = String::new();
    let _ = writeln!(out, "#compdef taut");
    let _ = writeln!(
        out,
        "# Zsh completion for taut (generated by `taut completions zsh`)"
    );
    let _ = writeln!(out, "_taut() {{");
    let _ = writeln!(out, "    local -a commands");
    let _ = writeln!(out, "    commands=(");
    for spec in COMMAND_REGISTRY {
        let escaped = spec.summary.replace('\'', "'\\''");
        let _ = writeln!(out, "        '{}:{}'", spec.name, escaped);
    }
    let _ = writeln!(out, "    )");
    let _ = writeln!(out, "    if (( CURRENT == 2 )); then");
    let _ = writeln!(out, "        _describe 'command' commands");
    let _ = writeln!(out, "        return");
    let _ = writeln!(out, "    fi");
    let _ = writeln!(out, "    case \"$words[2]\" in");
    for spec in COMMAND_REGISTRY {
        let _ = write!(out, "        {}) _arguments", spec.name);
        for flag in spec.flags {
            let _ = write!(out, " '{flag}'");
        }
        let _ = writeln!(
            out,
            " '-h[Print help]' '--help[Print help]' '*:file:_files' ;;"
        );
    }
    let _ = writeln!(out, "    esac");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out, "compdef _taut taut");
    out
}

fn render_fish() -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# Fish completion for taut (generated by `taut completions fish`)"
    );
    let _ = writeln!(out, "complete -c taut -f");
    for spec in COMMAND_REGISTRY {
        let escaped = spec.summary.replace('\'', "\\'");
        let _ = writeln!(
            out,
            "complete -c taut -n '__fish_use_subcommand' -a '{}' -d '{}'",
            spec.name, escaped
        );
        for flag in spec.flags {
            if let Some(long) = flag.strip_prefix("--") {
                let _ = writeln!(
                    out,
                    "complete -c taut -n '__fish_seen_subcommand_from {}' -l '{}'",
                    spec.name, long
                );
            } else if let Some(short) = flag.strip_prefix('-') {
                let _ = writeln!(
                    out,
                    "complete -c taut -n '__fish_seen_subcommand_from {}' -s '{}'",
                    spec.name, short
                );
            }
        }
    }
    out
}

fn render_markdown() -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# `taut` CLI Reference");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "Generated deterministically by `taut completions markdown` ({} subcommands).",
        COMMAND_REGISTRY.len()
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "| Command | Summary | Flags |");
    let _ = writeln!(out, "| --- | --- | --- |");
    for spec in COMMAND_REGISTRY {
        let flags = spec
            .flags
            .iter()
            .map(|f| format!("`{f}`"))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "| `{}` | {} | {} |", spec.name, spec.summary, flags);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn registry_has_unique_sorted_coverage_and_all_targets_render_deterministically() {
        let mut seen = BTreeSet::new();
        for spec in COMMAND_REGISTRY {
            assert!(
                seen.insert(spec.name),
                "duplicate command in registry: {}",
                spec.name
            );
            assert!(!spec.summary.is_empty());
        }
        assert_eq!(COMMAND_REGISTRY.len(), 107);

        let bash = render_completions(CompletionTarget::Bash);
        assert!(bash.contains("_taut_completions()"));
        assert!(bash.contains("release-check"));
        assert!(bash.contains("completions"));
        assert_eq!(bash, render_completions(CompletionTarget::Bash));

        let zsh = render_completions(CompletionTarget::Zsh);
        assert!(zsh.starts_with("#compdef taut\n"));
        assert!(zsh.contains("gen-corpus:"));

        let fish = render_completions(CompletionTarget::Fish);
        assert!(fish.contains("__fish_use_subcommand"));
        assert!(fish.contains("-a 'release-check'"));

        let md = render_completions(CompletionTarget::Markdown);
        assert!(md.starts_with("# `taut` CLI Reference\n"));
        assert!(md.contains("| `completions` |"));

        assert!(cmd_completions(&["powershell".to_owned()]).is_err());
    }
}
