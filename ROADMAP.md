# Taut Roadmap

Each milestone is scoped as an atomic ~1-hour engineering increment with clear acceptance criteria and automated test gates. Pick the highest-priority unblocked `[ ]` item that is not already covered by an open PR or active branch.

## Phase 0: Foundation & Guardrails

- [x] **M0.1 — Repository Foundation & CI Gates**: Add `SPEC.md`, `CONTRIBUTING.md`, `ROADMAP.md`, `.gitignore`, GitHub Actions CI workflow (`.github/workflows/ci.yml`), and repository integrity validator (`scripts/verify_repo.py` + unit tests).
- [x] **M0.2 — Zero-Dependency Rust Workspace Skeleton**: Initialize Cargo workspace (`Cargo.toml`) with crates `taut-format`, `taut-router`, `taut-compiler`, `taut-runtime`, and `taut-cli`, enforcing `#![forbid(unsafe_code)]`, `#![deny(warnings)]`, and baseline smoke tests passing `fmt`, `clippy -D warnings`, and `cargo test`.

## Phase 1: `.taut` Binary Bundle Format (`taut-format`)

- [x] **M1.1 — Header, Section Directory & CRC32 Codec**: Implement little-endian v1 `Header`, `SectionEntry`, IEEE CRC32 checksum calculation, and strict bounds/version/corruption validation with comprehensive unit tests.
- [x] **M1.2 — Micro-Prompt Shard & Scoped Tool Registry Codec**: Implement binary serialization/deserialization for `ShardTable` (enforcing 30–80 token budget metadata) and `ToolRegistry` (compact tool schemas + side-effect flags).
- [x] **M1.3 — Quantized Vector Index & State-Machine Graph Codec**: Implement binary encoding/decoding for `int8` quantized routing vectors (`scale`, `target_node_id`, `min_confidence`, `priority`) and deterministic `Graph` nodes/transitions/escape policies.
- [x] **M1.4 — Full `.taut` Bundle Reader/Writer & Round-Trip Tests**: Assemble the unified `TautBundle` encoder/decoder with section-level and file-level checksum verification and deterministic round-trip/corruption test suites.

## Phase 2: Zero-Token Local Router (`taut-router`)

- [x] **M2.1 — Deterministic Local Feature Encoder & `int8` Quantizer**: Implement a zero-dependency deterministic local text vectorizer (character/word n-gram feature hashing with L2 normalization) and symmetric `int8` quantizer.
- [x] **M2.2 — Millisecond Quantized Routing Engine**: Implement fast `int8` dot-product/cosine scoring against `TautBundle` vector tables, top-k ranking, confidence-threshold gating, ambiguity margin checks, and escape-hatch signaling.
- [x] **M2.3 — Hierarchical Sub-Rule Routing & Latency Tests**: Support node-scoped sub-rule routing tables and add deterministic accuracy/latency regression tests proving millisecond local routing with 0 LLM tokens.

## Phase 3: Compiler & Graph/Vector Merger (`taut-compiler`)

- [x] **M3.1 — Declarative Skill Manifest Parser**: Implement a zero-dependency parser for `.taut.toml` skill manifests (metadata, triggers, micro-prompt shards, scoped tools, state nodes, transitions, and escape policies) with line-numbered diagnostics.
- [x] **M3.2 — Static Graph & Budget Validator**: Enforce all `SPEC.md` compile-time invariants: shard token budget (30–80 tokens), max 1–3 tools per node, valid tool/shard references, unreachable node detection, and unbounded cycle warnings/errors.
- [x] **M3.3 — Graph & Vector Merger with Collision Resolution**: Implement multi-skill graph merging with namespace isolation, explicit hook merging, and cosine-similarity trigger collision detection (> 0.92 threshold) with actionable compiler errors.
- [x] **M3.4 — End-to-End Compiler Pipeline & Golden Fixtures**: Wire `parse -> validate -> merge -> quantize -> emit .taut` with deterministic binary output and golden fixture tests.

## Phase 4: Deterministic Runtime Harness (`taut-runtime`)

- [x] **M4.1 — Deterministic State-Machine Executor & `CoProcessor` Trait**: Implement the core execution loop, typed state registers, pluggable `CoProcessor` trait, and a deterministic mock driver for offline testing.
- [x] **M4.2 — JIT Micro-Prompt Assembler & Dynamic Context Pruner**: Build the per-node context builder (injecting only the active 30–80 token shard + 1–3 valid tools + declared register reads) and prove immediate pruning of raw intermediate tool outputs across state transitions.
- [x] **M4.3 — Escape-Hatch Controller & Structured Trace Log**: Implement bounded retry/fallback escalation to broader LLM reasoning on low routing confidence or unexpected tool/schema failure, plus a structured execution trace recording token budgets and pruning savings.

## Phase 5: CLI & End-to-End Verification (`taut-cli`)

- [x] **M5.1 — `taut compile`, `taut merge`, and `taut inspect` Commands**: Build CLI subcommands to compile skill sources into `.taut` bundles, merge bundles, and print human-readable size, shard-token, tool-scope, and collision reports.
- [x] **M5.2 — `taut route` & `taut run` Commands**: Add CLI commands for local zero-token routing diagnostics and deterministic harness execution with context-token savings comparison against legacy `SKILL.md`/MCP dumps.
- [x] **M5.3 — Reference Multi-Skill Example & Integration Suite**: Ship a multi-skill reference example compiled into a single `.taut` bundle with end-to-end integration tests verifying zero idle context overhead and deterministic execution.

---

## Phase 6: v0.2 Hardening, Benchmarks & Tooling

- [x] **M6.1 — Context-Savings & Routing Latency Benchmark Suite (`taut bench`)**: Add a deterministic zero-dependency benchmark harness measuring local quantized routing latency (p50/p99) and token-footprint reduction across 10+ compiled skills compared against legacy `SKILL.md`/MCP dumps.
- [x] **M6.2 — Corpus Fuzz & Corruption Property Suite (`taut-format` / `taut-compiler`)**: Add deterministic fuzzing/property tests covering truncated binaries, malformed `.taut.toml` manifests, adversarial UTF-8/escape sequences, and boundary vector dimensions to guarantee panic-free decoding and parsing.
- [x] **M6.3 — Bundle Disassembler & Manifest Export (`taut dump`)**: Add a CLI command to export a decoded `.taut` bundle's state graph (Mermaid/DOT), shard inventory, and tool matrix for visual auditing and documentation.

---

## Phase 7: v0.3 Auditing, Linting & Replay

- [x] **M7.1 — Semantic Bundle Diff (`taut diff`)**: Add a CLI command comparing two `.taut` bundles (metadata, shard token deltas, added/removed/changed tools, state-graph transitions, and routing vector counts) in human-readable and JSON formats for PR and release audits.
- [x] **M7.2 — Standalone Manifest Static Linter (`taut check`)**: Add a fast CLI command to parse, validate, and check multi-skill trigger collisions across `.taut.toml` manifests without emitting a binary, supporting `--strict` (warnings as errors) and `--json` diagnostics for CI pipelines.
- [x] **M7.3 — Deterministic Trace Replay & Regression Verifier (`taut replay`)**: Add a CLI command and runtime verifier that replays an exported NDJSON `ExecutionTrace` against a `.taut` bundle to assert identical routing decisions, register transitions, and token budgets across bundle upgrades.

---

## Phase 8: v0.4 Authoring, Policy Gates & Routing Audits

- [x] **M8.1 — Skill Manifest Scaffolder (`taut init`)**: Add a CLI command to scaffold valid, spec-compliant `.taut.toml` starter manifests (single-node or multi-node workflows) that immediately pass `taut check --strict` and `taut compile`.
- [x] **M8.2 — Bundle Integrity & Policy Gate (`taut verify`)**: Add a CI-focused CLI command to verify `.taut` bundle CRC32 integrity, enforce configurable max-bundle-bytes, max-shard-tokens, max-tools-per-node, and disallowed-side-effect policies, and emit deterministic `--json` audit reports.
- [x] **M8.3 — Routing Confusion Matrix & Trigger Audit (`taut audit-routing`)**: Add a CLI command that evaluates a `.taut` bundle's local quantized router against a labeled query corpus (TSV/JSONL) and reports accuracy, confusion pairs, and escape-hatch rates at 0 LLM tokens.

---

## Phase 9: v0.5 Reproducibility, Optimization & Migration

- [x] **M9.1 — Bundle Integrity Lockfile (`taut lock`)**: Add a deterministic zero-dependency lockfile generator and verifier (`taut.lock`) pinning source `.taut.toml` SHA-256 digests, compiler configuration, and output `.taut` bundle CRC32/SHA-256 checksums for reproducible CI builds.
- [x] **M9.2 — Bundle Pruning & Dead-Code Optimizer (`taut optimize`)**: Add a compiler optimization pass and CLI command to strip unreachable nodes, unused shards/tools, and redundant low-priority duplicate vectors from a `.taut` bundle while preserving deterministic routing and CRC32 integrity.
- [x] **M9.3 — Legacy `SKILL.md` Migration Analyzer (`taut migrate`)**: Add a CLI command that analyzes legacy `SKILL.md` prompt files and JSON tool-schema dumps, measures their idle token footprint, and scaffolds a budget-compliant `.taut.toml` migration skeleton with estimated context savings.

---

## Phase 10: v0.6 Runtime Policy, Extraction & Multi-Turn Simulation

- [x] **M10.1 — Runtime Tool-Policy & Side-Effect Guard (`taut-runtime` / `taut run`)**: Add a runtime `ToolPolicy` guard allowing callers and `taut run --deny-side-effect <CLASS> [--allow-tool <NAME>]` to block disallowed tool classes or enforce explicit tool allowlists at execution time with structured trace events.
- [x] **M10.2 — Bundle Skill Extractor & Splitter (`taut extract`)**: Add a compiler pass and CLI command to extract a single skill or explicit subset of entry nodes from a multi-skill `.taut` bundle into a standalone, CRC32-verified `.taut` bundle with automatic dead-code pruning.
- [x] **M10.3 — Deterministic Multi-Turn Harness Simulator (`taut sim`)**: Add a zero-dependency multi-turn conversation simulator (`taut sim <BUNDLE.taut> --script <TURNS.jsonl>`) that executes scripted multi-turn sessions, verifies register isolation across turns, and reports aggregate token-savings and escape-hatch statistics.

---

## Phase 11: v0.7 Provenance Signing, Compatibility & Bundle Catalog

- [x] **M11.1 — Bundle Provenance Signing & Verification (`taut sign` / `taut verify --hmac-key`)**: Add zero-dependency HMAC-SHA256 detached signature generation and verification (`.taut.sig`) over `.taut` bundle bytes and provenance metadata so CI/CD pipelines can attest and verify trusted skill bundles offline.
- [x] **M11.2 — Bundle Upgrade & Contract Compatibility Checker (`taut compat`)**: Add a CLI command comparing an old and new `.taut` bundle for breaking contract changes (removed skills, removed or renamed tools, escalated tool side-effect classes, or dropped root routing targets) with `--strict` and `--json` CI gates.
- [x] **M11.3 — Deterministic Local Bundle Catalog & Manifest Index (`taut catalog`)**: Add a CLI command that scans a directory of `.taut` bundles, verifies CRC32 integrity, computes SHA-256 digests and aggregate zero-idle metrics, and emits a deterministic JSON or Markdown catalog for multi-bundle deployments.

---

## Phase 12: v0.8 Explainability, Footprint Profiling & Unified CI Diagnostics

- [x] **M12.1 — Routing Explainability & Feature Attribution (`taut explain-route`)**: Add a zero-token diagnostic command (`taut explain-route <BUNDLE.taut> --query <TEXT>`) that breaks down top-k quantized vector scores, active query feature hash buckets, ambiguity margins, and confidence-threshold deltas to help authors tune triggers cleanly.
- [x] **M12.2 — Bundle Footprint & Section Size Profiler (`taut profile`)**: Add a CLI command (`taut profile <BUNDLE.taut>`) that breaks down exact byte ownership across header, directory, metadata, shards, tool schemas, quantized vectors, and state graph, highlighting the heaviest entities and optimization headroom in text or `--json`.
- [x] **M12.3 — Unified CI Health & Policy Suite (`taut doctor`)**: Add a single-command bundle health check (`taut doctor <BUNDLE.taut>`) that runs CRC32 integrity verification, shard/tool budget checks, pairwise trigger collision audit, optional detached HMAC signature check, and zero-idle invariant assertions in one unified human or `--json` report.

---

## Phase 13: v0.9 Manifest Formatting, Bundle Patching & Corpus Generation

- [x] **M13.1 — Canonical Manifest Formatter (`taut fmt`)**: Add a zero-dependency `.taut.toml` canonicalizer and formatter (`taut fmt <MANIFEST.taut.toml>... [--check] [--write]`) that deterministically normalizes section ordering, key sorting, indentation, and whitespace for diff-clean manifests and CI formatting checks.
- [x] **M13.2 — Deterministic Bundle Metadata & Threshold Patcher (`taut patch`)**: Add a binary-safe CLI command (`taut patch <BUNDLE.taut> -o <OUT.taut>`) that updates bundle metadata (`--name`, `--version`), tunes per-skill or global routing `min_confidence` and `priority` thresholds, or adjusts escape-hatch caps while re-validating invariants and recomputing section/file CRC32 checksums.
- [x] **M13.3 — Offline Evaluation Corpus Generator (`taut gen-corpus`)**: Add a zero-token CLI command (`taut gen-corpus <BUNDLE.taut> [--out <FILE>] [--format tsv|jsonl]`) that synthesizes a deterministic labeled routing evaluation corpus (positive trigger variants, perturbed queries, and out-of-domain escape probes) from a compiled `.taut` bundle to bootstrap `taut audit-routing` CI suites.

---

## Phase 14: v1.0 Production Readiness, Stability & Release Engineering

- [x] **M14.1 — Format v1.0 Conformance & Wire-Stability Matrix (`taut-format`)**: Add a committed golden v1.0 binary conformance fixture and deterministic wire-layout test suite locking header magic/version bytes, section directory offsets, CRC32 stability, and decode compatibility invariants in CI.
- [x] **M14.2 — Unified Pre-Release Readiness Gate (`taut release-check`)**: Add a single-command v1.0 release gate (`taut release-check <BUNDLE.taut> [--lock <FILE>] [--sig <FILE>] [--hmac-key-file <FILE>] [--corpus <FILE>] [--json]`) chaining health checks, lockfile verification, detached HMAC provenance, and routing accuracy thresholds into one deterministic pass/fail verdict.
- [x] **M14.3 — Deterministic Shell Completions & CLI Reference Generator (`taut completions`)**: Add a zero-dependency CLI command (`taut completions <bash|zsh|fish|markdown>`) emitting deterministic shell completion scripts and a synchronized Markdown CLI reference directly from the `taut` command registry.

---

## Phase 15: v1.1 Supply-Chain Transparency, Multi-Bundle Safety & Budget Gates

- [x] **M15.1 — Bundle SBOM & Capability Transparency Export (`taut sbom`)**: Add a zero-dependency CLI command (`taut sbom <BUNDLE.taut> [--format spdx|cyclonedx|json] [-o <FILE>]`) emitting deterministic SPDX/CycloneDX-compatible JSON software bills of materials listing compiled skill components, tool permissions, side-effect classes, SHA-256/CRC32 digests, and zero-external-dependency runtime attestations.
- [x] **M15.2 — Cross-Bundle Routing & Tool Conflict Detector (`taut conflict-check`)**: Add a zero-token CLI command (`taut conflict-check <BUNDLE_A.taut> <BUNDLE_B.taut>... [--threshold 0.92] [--json]`) that scans multiple independently compiled `.taut` bundles for cross-bundle trigger collisions, overlapping tool names, and conflicting side-effect declarations before multi-bundle deployment.
- [x] **M15.3 — Deterministic Token-Budget & Latency Regression Gate (`taut budget-gate`)**: Add a CI-focused CLI command (`taut budget-gate <BASELINE.taut> <CANDIDATE.taut> [--max-token-delta N] [--max-byte-delta N] [--max-p99-us N] [--json]`) comparing two compiled bundles across peak per-node token budget, bundle byte footprint, and local quantized routing p99 latency with deterministic pass/fail exit codes.

---

## Phase 16: v1.2 Graph Verification, Trace Analytics & Declarative Test Harnesses

- [x] **M16.1 — State-Graph Reachability & Dataflow Verifier (`taut graph-check`)**: Add a zero-dependency static graph analyzer (`taut graph-check <BUNDLE.taut> [--max-depth N] [--forbid-cycles] [--json]`) that verifies every root routing target can reach a terminal or bounded escape state, computes max execution depth, detects unbounded cycles or dead-end states, and audits register read-before-write dataflow.
- [x] **M16.2 — Execution Trace Aggregator & Savings Reporter (`taut trace-stats`)**: Add a zero-dependency CLI command (`taut trace-stats <TRACE.ndjson>... [--format text|markdown|json]`) that aggregates one or more exported NDJSON `ExecutionTrace` files into deterministic per-skill invocation counts, context-pruning savings ratios, escape-hatch rates, and tool side-effect frequency tables.
- [x] **M16.3 — Deterministic Bundle Smoke-Test Runner (`taut test`)**: Add a zero-token offline test runner (`taut test <BUNDLE.taut> --suite <CASES.jsonl> [--deny-side-effect <CLASS>] [--json]`) that executes declarative query-to-expected-node, expected-register, and expected-tool assertions against the deterministic harness with CI pass/fail exit codes.

---

## Phase 17: v1.3 Runtime Policy Simulation, Schema & Manifest Governance

- [x] **M17.1 — Tool Schema & Capability Auditor (`taut schema-audit`)**: Add a zero-dependency CLI command (`taut schema-audit <BUNDLE.taut> [--max-schema-bytes N] [--require-required-fields] [--json]`) that validates every compiled tool's JSON schema structure, flags oversized parameter schemas, verifies side-effect class alignment, and checks node tool-scope caps with CI pass/fail exit codes.
- [x] **M17.2 — Routing Threshold Sensitivity & Margin Sweep (`taut tune-router`)**: Add a zero-token offline calibration command (`taut tune-router <BUNDLE.taut> --corpus <FILE> [--min-accuracy FLOAT] [--max-escape-rate FLOAT] [--json]`) that sweeps candidate confidence thresholds and ambiguity margins deterministically and recommends an optimal routing configuration without invoking an LLM.
- [x] **M17.3 — Deterministic Bundle Security & Policy Matrix Exporter (`taut policy-matrix`)**: Add a zero-dependency CLI command (`taut policy-matrix <BUNDLE.taut> [--format markdown|csv|json] [-o <FILE>]`) that emits a deterministic per-skill, per-node capability matrix mapping shard token budgets, scoped tools, side-effect classes, register read/write flows, and escape actions for security review and compliance sign-off.

---

## Phase 18: v1.4 Bundle Decompilation, Policy Drift & Code Scanning Exports

- [x] **M18.1 — Bundle-to-Manifest Decompiler (`taut decompile`)**: Add a zero-dependency CLI command (`taut decompile <BUNDLE.taut> -o <OUT_DIR> [--json]`) that reconstructs canonical `.taut.toml` skill manifests from a compiled `.taut` bundle (preserving shards, tools, side-effect classes, state-graph transitions, register flows, and escape policies) for disaster recovery and round-trip inspection.
- [x] **M18.2 — Policy & Capability Drift Detector (`taut policy-diff`)**: Add a CI-focused CLI command (`taut policy-diff <OLD.taut> <NEW.taut> [--fail-on-escalation] [--json]`) that diffs per-node side-effect ceilings, newly introduced `state_mutating`/`external_irreversible` tools, and widened retry or register surfaces between bundle versions with deterministic pass/fail exit codes.
- [x] **M18.3 — SARIF 2.1.0 Static Analysis Exporter (`taut sarif`)**: Add a zero-dependency CLI command (`taut sarif <BUNDLE.taut> [-o <RESULTS.sarif>] [--strict]`) that runs state-graph reachability/dataflow, tool schema/capability, and bundle budget checks and emits a deterministic SARIF 2.1.0 JSON report for native GitHub Code Scanning integration.

---

## Phase 19: v1.5 Routing Robustness, Multi-Signer Provenance & CI Scaffolding

- [x] **M19.1 — Routing Stress & Adversarial Perturbation Fuzzer (`taut fuzz-route`)**: Add a zero-token offline routing robustness command (`taut fuzz-route <BUNDLE.taut> --corpus <FILE> [--seed N] [--mutations N] [--max-flip-rate FLOAT] [--json]`) that deterministically applies typo, token-drop, padding, and casing perturbations to corpus queries and gates routing stability with CI pass/fail exit codes.
- [x] **M19.2 — Multi-Signer Threshold Provenance Verifier (`taut cosign`)**: Add a zero-dependency CLI command (`taut cosign <BUNDLE.taut> --sig <FILE>... --keys <FILE> [--threshold N] [--json]`) that verifies multi-party detached HMAC-SHA256 signature quorum policies, key-ID allowlists, and key-rotation windows for high-assurance release pipelines.
- [x] **M19.3 — Deterministic CI Workflow Generator (`taut ci-init`)**: Add a zero-dependency CLI command (`taut ci-init [--provider github|gitlab] [--bundle <PATH>] [-o <FILE>] [--force]`) that emits hardened, ready-to-commit CI pipelines wiring `taut check`, `taut verify`, `taut sarif`, `taut policy-diff`, and `taut budget-gate`.

---

## Phase 20: v1.6 Trace Visualization, Quantization Audits & Registry Indexing

- [x] **M20.1 — Runtime Context-Budget & Pruning Visualizer (`taut trace-viz`)**: Add a zero-dependency CLI command (`taut trace-viz <TRACE.ndjson> [--format ascii|mermaid|html] [-o <FILE>]`) that renders per-turn active shard tokens, pruned tool-output savings, register mutations, and escape-hatch transitions from an exported `ExecutionTrace`.
- [x] **M20.2 — Bundle Footprint & Quantization Sensitivity Analyzer (`taut quant-audit`)**: Add a zero-token offline analyzer (`taut quant-audit <BUNDLE.taut> --corpus <FILE> [--dims 64,128,256] [--json]`) that measures `int8` quantization SNR, cosine-similarity drift vs. unquantized reference vectors, and size-vs-accuracy trade-offs across candidate vector dimensions.
- [x] **M20.3 — Multi-Bundle Registry Index & Integrity Manifest (`taut registry-index`)**: Add a zero-dependency CLI command (`taut registry-index <DIR> [-o <INDEX.json>] [--verify <INDEX.json>] [--strict]`) that builds or verifies a deterministic static registry index mapping bundle names, versions, SHA-256/CRC32 digests, skill counts, and side-effect ceilings for air-gapped distribution.

---

## Phase 21: v1.7 Release Changelogs, Shard Audits & Trace SLA Assertions

- [x] **M21.1 — Deterministic Bundle Changelog Generator (`taut changelog`)**: Add a zero-dependency CLI command (`taut changelog <OLD.taut> <NEW.taut> [--format markdown|json] [--fail-on-breaking] [-o <FILE>]`) that emits structured release notes summarizing added/removed/modified nodes, tools, side-effect escalations, and byte/token budget deltas.
- [x] **M21.2 — Shard Token-Efficiency & Redundancy Analyzer (`taut shard-audit`)**: Add a zero-token static analyzer (`taut shard-audit <BUNDLE.taut> [--max-dup-ratio FLOAT] [--max-shard-tokens N] [--json]`) that detects near-duplicate shard wording, boilerplate bloat, unused register placeholders, and oversized prompt shards with concrete trim recommendations.
- [x] **M21.3 — Trace Invariant Assertion Gate (`taut trace-assert`)**: Add a zero-dependency CI assertion runner (`taut trace-assert <TRACE.ndjson> [--max-prompt-tokens N] [--max-steps N] [--forbid-escape] [--forbid-policy-block] [--require-completed] [--json]`) that validates runtime execution traces against strict operational and token-budget SLAs.

---

## Phase 22: v1.8 Trace Regression Diffs, Trigger Linting & Attestation Verification

- [x] **M22.1 — Execution Trace Diff & Regression Comparator (`taut trace-diff`)**: Add a zero-dependency CLI command (`taut trace-diff <BASE.ndjson> <CANDIDATE.ndjson> [--max-prompt-delta N] [--fail-on-route-drift] [--json]`) that compares two runtime execution traces step-by-step, surfacing routing target drift, prompt-token regressions, pruning efficiency deltas, and newly triggered policy blocks or escape hatches.
- [x] **M22.2 — Manifest Trigger Quality & Overlap Linter (`taut lint-triggers`)**: Add a zero-token static trigger analyzer (`taut lint-triggers <MANIFEST.taut.toml>... [--min-triggers N] [--max-overlap FLOAT] [--strict] [--json]`) that checks source manifests before compilation for sparse triggers, stop-word-heavy phrases, cross-skill trigger collisions, and duplicate exemplars.
- [x] **M22.3 — Cross-Artifact Bundle Attestation Verifier (`taut attest-verify`)**: Add a zero-dependency offline verifier (`taut attest-verify <BUNDLE.taut> [--lock <LOCK.json>] [--index <INDEX.json>] [--sbom <SBOM.json>] [--json]`) that cross-verifies a compiled `.taut` bundle against its lockfile, static registry index, and SBOM digests in a single atomic CI gate.

---

## Phase 23: v1.9 Size Forensics, Graph Topology Visualization & Golden Snapshots

- [x] **M23.1 — Section-Level Bundle Size Forensics (`taut size-report`)**: Add a zero-dependency CLI command (`taut size-report <BUNDLE.taut> [--budget-bytes N] [--top N] [--json]`) that breaks down a compiled `.taut` bundle's exact byte footprint by section, ranks the heaviest shards and tools, and enforces an optional `--budget-bytes` ceiling.
- [x] **M23.2 — Deterministic Graph Topology Exporter (`taut graph-viz`)**: Add a zero-dependency CLI command (`taut graph-viz <BUNDLE.taut> [--format mermaid|dot] [-o <FILE>]`) that renders the compiled state-machine DAG (nodes, shard token counts, allowed tools, register reads/writes, and transitions) as a clean Mermaid flowchart or Graphviz DOT graph.
- [x] **M23.3 — Golden Routing & Execution Snapshot Runner (`taut snapshot`)**: Add a zero-dependency golden snapshot CLI (`taut snapshot <BUNDLE.taut> --corpus <CORPUS.toml> [--update] [--snapshot <SNAP.json>] [--json]`) that records or verifies deterministic routing targets, confidence bands, and active prompt token counts across a query corpus to catch regressions in CI.

---

## Phase 24: v2.0 Upgrade Verification, Routing Coverage & Health Scorecards

- [x] **M24.1 — Bundle Drop-In Upgrade Verifier (`taut upgrade-check`)**: Add a zero-dependency CLI command (`taut upgrade-check <OLD.taut> <NEW.taut> [--allow-removed-tools] [--max-size-growth-pct F] [--json]`) that verifies a new bundle release is a safe drop-in upgrade over a previous version (checking tool contract preservation, entry reachability, and bounded byte growth).
- [x] **M24.2 — Routing Coverage & Dead-Trigger Detector (`taut coverage`)**: Add a zero-dependency CLI command (`taut coverage <BUNDLE.taut> --corpus <CORPUS> [--min-node-coverage F] [--json]`) that runs a query corpus through the local quantized router and reports per-node hit counts, uncovered graph nodes, and dead triggers.
- [x] **M24.3 — Deterministic Bundle Health Scorecard (`taut scorecard`)**: Add a zero-dependency single-command executive scorecard (`taut scorecard <BUNDLE.taut> [--min-score N] [--json]`) aggregating integrity, zero-idle compliance, token efficiency, graph hygiene, schema strictness, and quantization quality into a weighted 0–100 score.

---

## Phase 25: v2.1 Register Flow Auditing, Fleet Reporting & Content Fingerprinting

- [x] **M25.1 — Deterministic Register Flow & Data-Dependency Auditor (`taut register-audit`)**: Add a zero-dependency CLI command (`taut register-audit <BUNDLE.taut> [--strict] [--json]`) that traces `register_reads` and `register_writes` across the state-machine DAG to detect read-before-write hazards and dead/unread register writes.
- [x] **M25.2 — Multi-Bundle Fleet Matrix Summary (`taut fleet-report`)**: Add a zero-dependency CLI command (`taut fleet-report <DIR_OR_BUNDLES...> [--min-score N] [--json]`) that scans a directory or list of `.taut` bundles and produces a comparative fleet health, size, tool-count, and zero-idle compliance matrix.
- [x] **M25.3 — Deterministic Bundle Section Fingerprinter (`taut fingerprint`)**: Add a zero-dependency CLI command (`taut fingerprint <BUNDLE.taut>... [--json]`) that computes content-addressed section fingerprints (metadata, shards, tools, vectors, graph) to identify unchanged or duplicated sections across bundle versions.

---

## Phase 26: v2.2 Escape-Policy Auditing, Blast-Radius Mapping & Spec Card Generation

- [x] **M26.1 — Deterministic Escape-Hatch & Retry Budget Auditor (`taut escape-audit`)**: Add a zero-dependency CLI command (`taut escape-audit <BUNDLE.taut> [--max-retries N] [--min-confidence F] [--json]`) that audits per-node `EscapePolicy` settings (`max_retries`, `min_confidence`, `action`) across the state-machine DAG.
- [x] **M26.2 — Deterministic Blast-Radius & Side-Effect Mapper (`taut blast-radius`)**: Add a zero-dependency CLI command (`taut blast-radius <BUNDLE.taut> [--max-irreversible N] [--json]`) that maps every graph node to its reachable `SideEffectClass` and enforces caps on irreversible external actions.
- [x] **M26.3 — Deterministic Bundle Markdown Spec Card Generator (`taut doc-gen`)**: Add a zero-dependency CLI command (`taut doc-gen <BUNDLE.taut> [-o <SPEC.md>]`) that generates a clean, self-contained Markdown documentation card (metadata, zero-idle proof, shard budgets, tool contracts, and state-machine transitions).

---

## Phase 27: v2.3 Performance Gating, Transition Edge Auditing & Release Notes

- [x] **M27.1 — Deterministic Routing Latency & Footprint Gate (`taut perf-gate`)**: Add a zero-dependency CLI command (`taut perf-gate <BUNDLE.taut> --corpus <CORPUS> [--max-p99-us N] [--max-bundle-kb N] [--json]`) that benchmarks local quantized routing latency (p50/p95/p99 microseconds) over a query corpus and enforces strict CI performance and size budgets.
- [x] **M27.2 — Deterministic Transition Priority & Dead-Edge Auditor (`taut edge-audit`)**: Add a zero-dependency CLI command (`taut edge-audit <BUNDLE.taut> [--strict] [--json]`) that audits per-node transition lists for duplicate priorities, shadowed unconditional edges, and self-transition loops.
- [x] **M27.3 — Deterministic Markdown Release Notes Generator (`taut release-notes`)**: Add a zero-dependency CLI command (`taut release-notes <OLD.taut> <NEW.taut> [-o <NOTES.md>]`) that generates a structured Markdown release-notes summary comparing two `.taut` bundle versions (tool/shard/node deltas and upgrade safety verdict).

---

## Phase 28: v2.4 Fleet Deduplication, Tool Overlap & Enterprise Compliance

- [x] **M28.1 — Deterministic Multi-Bundle Tool Overlap Auditor (`taut tool-overlap`)**: Add a zero-dependency CLI command (`taut tool-overlap <BUNDLE_A.taut> <BUNDLE_B.taut>... [--fail-on-conflict] [--json]`) that detects shared tool names, schema mismatches, and side-effect divergences across multiple `.taut` bundles before fleet merging.
- [x] **M28.2 — Deterministic Prompt Shard Deduplication Report (`taut shard-dedup`)**: Add a zero-dependency CLI command (`taut shard-dedup <BUNDLE.taut>... [--min-bytes N] [--json]`) that hashes prompt shard payloads across one or more bundles to quantify duplicate prompt bytes and estimate dedup savings.
- [x] **M28.3 — Deterministic Enterprise Compliance Gate (`taut compliance-gate`)**: Add a zero-dependency CLI command (`taut compliance-gate <BUNDLE.taut> [--forbid-irreversible] [--max-shard-tokens N] [--max-retries N] [--json]`) that runs a single-pass enterprise compliance audit over zero-idle invariants, shard token ceilings, escape-policy bounds, and irreversible tool restrictions.

---

## Phase 29: v2.5 Vector Margin Auditing, Turn Token Mapping & Badges

- [x] **M29.1 — Deterministic Vector Collision & Margin Auditor (`taut vector-audit`)**: Add a zero-dependency CLI command (`taut vector-audit <BUNDLE.taut> [--min-separation F32] [--json]`) that inspects quantized routing vectors across distinct target nodes to flag near-duplicate centroids and low inter-node cosine separation margins.
- [x] **M29.2 — Deterministic Per-Turn Active Token Budget Mapper (`taut token-map`)**: Add a zero-dependency CLI command (`taut token-map <BUNDLE.taut> [--max-turn-tokens N] [--json]`) that computes worst-case per-turn active token usage (`shard.token_count` plus attached tool schema estimates) per node and enforces `--max-turn-tokens` while proving `idle_context_tokens = 0`.
- [x] **M29.3 — Deterministic Bundle Health Badge Exporter (`taut badge`)**: Add a zero-dependency CLI command (`taut badge <BUNDLE.taut> [--format svg|markdown|json] [-o <FILE>]`) that emits a self-contained SVG or Markdown shield badge summarizing bundle version, `0 idle tokens`, and integrity status.

---

## Phase 30: v2.6 Determinism Audits, Entrypoint Hygiene & Bundle Provenance

- [x] **M30.1 — Deterministic Node Reachability & Orphan Tool Auditor (`taut orphan-audit`)**: Add a zero-dependency CLI command (`taut orphan-audit <BUNDLE.taut> [--strict] [--json]`) that detects unreachable graph nodes, unreferenced prompt shards, and orphan tools never bound to any reachable node.
- [x] **M30.2 — Deterministic Bundle Manifest Checksum & Reproducibility Verifier (`taut repro-check`)**: Add a zero-dependency CLI command (`taut repro-check <BUNDLE_A.taut> <BUNDLE_B.taut> [--json]`) that compares two independently compiled bundles byte-for-byte and section-by-section to verify deterministic, reproducible builds.
- [x] **M30.3 — Deterministic Bundle Dependency & Graph Summary Table (`taut matrix`)**: Add a zero-dependency CLI command (`taut matrix <BUNDLE.taut> [--format markdown|csv|json]`) that emits a compact node-by-tool-by-shard incidence matrix documenting exact per-turn surface area for security and review sign-off.

---

## Phase 31: v2.7 Confidence Histograms, Side-Effect Risk Scoring & Secret Scanning

- [x] **M31.1 — Deterministic Routing Confidence Histogram (`taut confidence-hist`)**: Add a zero-dependency CLI command (`taut confidence-hist <BUNDLE.taut> [--bins N] [--json]`) that buckets `min_confidence` thresholds across all routing vectors into deterministic histogram bins and reports min/median/max thresholds.
- [x] **M31.2 — Deterministic Side-Effect Inventory & Risk Summary (`taut risk-report`)**: Add a zero-dependency CLI command (`taut risk-report <BUNDLE.taut> [--max-risk-score N] [--json]`) that weights attached tools by `SideEffectClass` to produce deterministic per-node and bundle-wide risk scores with an optional CI threshold gate.
- [x] **M31.3 — Deterministic Prompt Shard & Schema Secret Scanner (`taut secret-scan`)**: Add a zero-dependency CLI command (`taut secret-scan <BUNDLE.taut> [--json]`) that scans compiled prompt shards, tool schemas, and metadata for accidental hardcoded API keys, bearer tokens, private keys, or credential patterns before distribution.

---

## Phase 32: v2.8 Low-Level Header Inspection, Skill Summaries & Compression Estimation

- [x] **M32.1 — Deterministic Binary Header & Section Directory Inspector (`taut header`)**: Add a zero-dependency CLI command (`taut header <BUNDLE.taut> [--json]`) that prints raw binary header fields (magic bytes, format version, section offsets and lengths, CRC32 checksum, total byte size, and `idle_context_tokens = 0`) for low-level format inspection.
- [x] **M32.2 — Deterministic Skill Inventory & Summary (`taut skills`)**: Add a zero-dependency CLI command (`taut skills <BUNDLE.taut> [--json]`) that lists every compiled skill alongside bundle-wide node, shard, tool, and vector statistics while proving `idle_context_tokens = 0`.
- [x] **M32.3 — Deterministic Bundle Compression Savings Estimator (`taut compress-est`)**: Add a zero-dependency CLI command (`taut compress-est <BUNDLE.taut> [--json]`) that estimates deterministic whitespace/token-repetition compression savings across prompt shards and tool schemas without adding external compression dependencies.

---

## Phase 33: v2.9 Targeted Node/Tool Inspection & Bundle Telemetry Summary

- [x] **M33.1 — Deterministic Single-Node Inspector (`taut node-info`)**: Add a zero-dependency CLI command (`taut node-info <BUNDLE.taut> --node <ID> [--json]`) that prints full details for one graph node: its prompt shard text and token count, attached tools with side-effect classes, incoming/outgoing transitions, and routing vectors pointing to it.
- [x] **M33.2 — Deterministic Single-Tool Inspector (`taut tool-info`)**: Add a zero-dependency CLI command (`taut tool-info <BUNDLE.taut> --tool <NAME_OR_ID> [--json]`) that prints a tool's compact schema, side-effect class, flags, and every graph node that references it.
- [x] **M33.3 — Deterministic One-Line Bundle Telemetry Summary (`taut stats`)**: Add a zero-dependency CLI command (`taut stats <BUNDLE.taut> [--json]`) that emits a compact single-screen summary of bundle size, skills, nodes, edges, shards, tools, vectors, token totals, and `idle_context_tokens = 0` for CI logs and dashboards.

---

## Phase 34: v3.0 Shard Inspection, Integrity Digests & Compiled Bundle Search

- [x] **M34.1 — Deterministic Single-Shard Inspector (`taut shard-info`)**: Add a zero-dependency CLI command (`taut shard-info <BUNDLE.taut> --shard <ID> [--json]`) that prints a prompt shard's exact text, UTF-8 byte length, token count, flags, and every graph node referencing it.
- [x] **M34.2 — Deterministic Bundle Checksum & Integrity Digest (`taut checksum`)**: Add a zero-dependency CLI command (`taut checksum <BUNDLE.taut> [--verify <HEX>] [--json]`) that prints whole-file CRC32, per-section CRC32s, and a deterministic 64-bit FNV-1a content digest, with optional `--verify` CI assertion.
- [x] **M34.3 — Deterministic Prompt & Schema Keyword Search (`taut grep`)**: Add a zero-dependency CLI command (`taut grep <BUNDLE.taut> <PATTERN> [--ignore-case] [--json]`) that searches compiled prompt shards, tool names/schemas, and skill names, reporting exact match locations and snippets with `idle_context_tokens = 0`.

---

## Phase 35: v3.1 Graph Topology Paths, Entrypoints & Terminal Sink Inspection

- [x] **M35.1 — Deterministic Graph Path Finder (`taut path`)**: Add a zero-dependency CLI command (`taut path <BUNDLE.taut> --from <NODE_ID> --to <NODE_ID> [--json]`) that runs deterministic BFS to compute the shortest directed transition path between two graph nodes (or reports unreachable) while asserting `idle_context_tokens = 0`.
- [x] **M35.2 — Deterministic Entrypoint & Reachability Map (`taut entrypoints`)**: Add a zero-dependency CLI command (`taut entrypoints <BUNDLE.taut> [--json]`) that lists every graph node targeted by routing vectors along with its vector count, outgoing degree, and reachable subgraph size.
- [x] **M35.3 — Deterministic Terminal & Escape Sink Inspector (`taut terminals`)**: Add a zero-dependency CLI command (`taut terminals <BUNDLE.taut> [--json]`) that lists every node transitioning to `Terminal` or `EscapeHatch` alongside its escape action, flagging graphs with zero terminal exits.

---

## Phase 36: v3.2 Graph Cycle Detection, Depth Profiling & Degree Analysis

- [x] **M36.1 — Deterministic Graph Cycle Detector (`taut cycles`)**: Add a zero-dependency CLI command (`taut cycles <BUNDLE.taut> [--fail-on-cycle] [--json]`) that detects directed cycles via deterministic DFS three-color marking, listing back-edges and cycle witness paths while asserting `idle_context_tokens = 0`.
- [x] **M36.2 — Deterministic Graph Depth & Diameter Profiler (`taut depth`)**: Add a zero-dependency CLI command (`taut depth <BUNDLE.taut> [--json]`) that computes per-entrypoint max hop depth, overall max finite shortest-path diameter, and deepest reachable nodes via deterministic BFS.
- [x] **M36.3 — Deterministic Node Fan-In / Fan-Out Degree Report (`taut degree`)**: Add a zero-dependency CLI command (`taut degree <BUNDLE.taut> [--max-out <N>] [--json]`) that prints in-degree and out-degree for every graph node, highlights hubs, and optionally fails CI if any node exceeds `--max-out`.

---

## Phase 37: v3.3 Strongly Connected Components, Topological Ordering & Graph Density

- [x] **M37.1 — Deterministic Strongly Connected Components Analyzer (`taut scc`)**: Add a zero-dependency CLI command (`taut scc <BUNDLE.taut> [--json]`) running Tarjan's SCC algorithm in deterministic node-ID order, listing every SCC, its size, and non-trivial cyclic components while asserting `idle_context_tokens = 0`.
- [x] **M37.2 — Deterministic Topological Order & Layer Ranker (`taut topo`)**: Add a zero-dependency CLI command (`taut topo <BUNDLE.taut> [--json]`) running Kahn's deterministic topological sort (`BTreeSet` tie-breaking) to emit execution order and layer depths, or report remaining cyclic nodes if the graph is not a DAG.
- [x] **M37.3 — Deterministic Graph Density & Sparsity Report (`taut density`)**: Add a zero-dependency CLI command (`taut density <BUNDLE.taut> [--json]`) computing node count, directed edge count, terminal/escape edge counts, edge density ratio, average branching factor, and isolated node count.

---

## Phase 38: v3.4 Node Lineage, Edge Export & Executive Summary (100+ Subcommands)

- [x] **M38.1 — Deterministic Node Ancestor & Descendant Inspector (`taut lineage`)**: Add a zero-dependency CLI command (`taut lineage <BUNDLE.taut> --node <ID> [--json]`) computing the exact sorted set of upstream ancestors and downstream descendants of a graph node via forward/reverse BFS while asserting `idle_context_tokens = 0`.
- [x] **M38.2 — Deterministic Transition Edge Exporter (`taut edges`)**: Add a zero-dependency CLI command (`taut edges <BUNDLE.taut> [--format text|csv|json]`) exporting every directed transition edge (`from_node`, `to_target`, `condition_summary`) in deterministic sorted order for downstream graph pipelines.
- [x] **M38.3 — Deterministic Executive Bundle Summary (`taut summary`)**: Add a zero-dependency CLI command (`taut summary <BUNDLE.taut> [--json]`) emitting a compact one-shot operational summary (bundle name/version, bytes, nodes, tools, shards, vectors, entrypoints, terminal exits, and `idle_context_tokens = 0`).

---

## Phase 39: v3.5 Bottleneck, Sink & Loop Triage

- [x] **M39.1 — Deterministic Node Fan-In / Fan-Out Hotspot Inspector (`taut hotspots`)**: Add a zero-dependency CLI command (`taut hotspots <BUNDLE.taut> [--top <N>] [--json]`) ranking graph nodes by combined in-degree + out-degree (with separate in/out counts) to surface routing bottlenecks and high-coupling hubs while asserting `idle_context_tokens = 0`.
- [x] **M39.2 — Deterministic Dead-End & Sink Node Auditor (`taut sinks`)**: Add a zero-dependency CLI command (`taut sinks <BUNDLE.taut> [--fail-on-dead-end] [--json]`) classifying every node with zero outgoing `Node(_)` transitions into clean terminal sinks, escape-only sinks, or unguarded dead ends while asserting `idle_context_tokens = 0`.
- [x] **M39.3 — Deterministic Self-Loop & Two-Cycle Detector (`taut loops`)**: Add a zero-dependency CLI command (`taut loops <BUNDLE.taut> [--fail-on-loop] [--json]`) enumerating direct self-loops (`u -> u`) and mutual 2-cycles (`u <-> v`) in deterministic sorted order for fast CI cycle triage while asserting `idle_context_tokens = 0`.

---

## Phase 40: v3.6 Structural Graph Metrics (Girth, Diameter & Bridges)

- [x] **M40.1 — Deterministic Shortest-Cycle / Girth Calculator (`taut girth`)**: Add a zero-dependency CLI command (`taut girth <BUNDLE.taut> [--json]`) computing the directed girth (minimum cycle length across all nodes via per-node BFS) and one witness shortest cycle, or `null` if acyclic, while asserting `idle_context_tokens = 0`.
- [x] **M40.2 — Deterministic Graph Diameter & Eccentricity Analyzer (`taut diameter`)**: Add a zero-dependency CLI command (`taut diameter <BUNDLE.taut> [--json]`) computing the directed graph diameter (longest finite shortest path between any ordered pair of reachable nodes), a witness pair `(from, to)`, and average finite shortest-path length while asserting `idle_context_tokens = 0`.
- [ ] **M40.3 — Deterministic Bridge & Articulation-Point Auditor (`taut bridges`)**: Add a zero-dependency CLI command (`taut bridges <BUNDLE.taut> [--json]`) running Tarjan's undirected bridge and articulation-point algorithm on the underlying state graph to surface single-point-of-failure nodes and edges while asserting `idle_context_tokens = 0`.
