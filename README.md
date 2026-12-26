# Taut

Compiled single-file skill bundles (`.taut`) and a runtime-first agent harness built in zero-dependency Rust. Taut replaces bloated `SKILL.md` prompt stacks and idle MCP tool-schema dumps with local `int8` quantized vector routing, deterministic state-machine execution, just-in-time micro-prompt shards, and immediate dynamic context pruning.

## Core Invariants

- **Zero Idle Context Overhead**: Installed skills and tools consume `0` LLM tokens while idle and `0` LLM tokens during local intent routing.
- **Harness-as-CPU, LLM-as-Co-Processor**: The deterministic runtime owns control flow, state registers, tool authorization, and context memory; the LLM is invoked only as a stateless co-processor for bounded reasoning inside active nodes.
- **Strict Per-Node Budgets**: Every compiled node loads only one validated micro-prompt shard (`30–80` tokens, or `1–80` for minimal guards), `0–3` scoped tools, and explicitly declared `register_reads`.
- **Immediate Dynamic Pruning**: Raw intermediate tool outputs are dropped immediately on state transition; only declared typed `register_writes` carry forward.
- **Compile-Time Collision Resolution**: Merging skills detects trigger vector collisions above `0.92` cosine similarity before runtime rather than stacking conflicting prose files.
- **Zero External Runtime Dependencies**: Core workspace crates use only the Rust standard library (`#![forbid(unsafe_code)]`, `#![deny(warnings)]`).

## Workspace Architecture

| Crate | Responsibility |
| --- | --- |
| `crates/taut-format` | Binary `.taut` v1 container, header/section directory, IEEE CRC32 integrity checks, codecs for metadata, shards, tools, quantized vectors, and state graphs, golden v1.0 wire-stability conformance fixtures, plus deterministic corruption/truncation fuzz tests |
| `crates/taut-router` | Deterministic local feature encoder, symmetric `int8` quantization, and zero-token hierarchical quantized routing engine |
| `crates/taut-compiler` | `.taut.toml` manifest parser, canonical formatter, static graph/budget/cycle validator, multi-skill namespace merger with collision detection, dead-code bundle optimizer, skill extractor/splitter, deterministic `.taut` binary emitter, and adversarial manifest fuzz tests |
| `crates/taut-runtime` | Deterministic `StateMachineExecutor`, runtime `ToolPolicy` side-effect/allowlist guard, typed `RegisterStore`, `JitContextAssembler`, `ContextPruner`, bounded `EscapeController`, NDJSON `ExecutionTrace`, and deterministic trace replay verifier |
| `crates/taut-cli` | Single binary (`taut`) implementing 104 subcommands: `init`, `ci-init`, `migrate`, `fmt`, `check`, `lint-triggers`, `compile`, `decompile`, `merge`, `optimize`, `extract`, `patch`, `lock`, `sign`, `cosign`, `verify`, `attest-verify`, `doctor`, `compat`, `upgrade-check`, `catalog`, `registry-index`, `sbom`, `conflict-check`, `tool-overlap`, `budget-gate`, `perf-gate`, `compliance-gate`, `graph-check`, `graph-viz`, `register-audit`, `escape-audit`, `edge-audit`, `vector-audit`, `orphan-audit`, `repro-check`, `confidence-hist`, `risk-report`, `secret-scan`, `header`, `skills`, `compress-est`, `node-info`, `tool-info`, `stats`, `shard-info`, `checksum`, `grep`, `path`, `entrypoints`, `terminals`, `cycles`, `depth`, `degree`, `scc`, `topo`, `density`, `lineage`, `edges`, `summary`, `hotspots`, `sinks`, `loops`, `token-map`, `matrix`, `blast-radius`, `size-report`, `fleet-report`, `fingerprint`, `doc-gen`, `release-notes`, `badge`, `schema-audit`, `quant-audit`, `shard-audit`, `shard-dedup`, `policy-matrix`, `policy-diff`, `sarif`, `release-check`, `scorecard`, `changelog`, `completions`, `inspect`, `profile`, `dump`, `diff`, `route`, `explain-route`, `gen-corpus`, `audit-routing`, `tune-router`, `fuzz-route`, `coverage`, `snapshot`, `run`, `sim`, `test`, `replay`, `trace-stats`, `trace-viz`, `trace-assert`, `trace-diff`, and `bench` |

## Quickstart

Scaffold a new spec-compliant `.taut.toml` skill manifest (single-node or multi-node workflow), or analyze a legacy `SKILL.md` + MCP tool dump and generate a budget-compliant migration skeleton:

```bash
cargo run -p taut-cli -- init incident_watch --template workflow -o /tmp/incident_watch.taut.toml

cargo run -p taut-cli -- migrate legacy_SKILL.md --tools legacy_tools.json -o /tmp/migrated.taut.toml
```

Canonically format and statically lint `.taut.toml` skill manifests (including multi-skill trigger collision checks) before compiling:

```bash
cargo run -p taut-cli -- fmt \
  examples/multi-skill/incident_triage.taut.toml \
  examples/multi-skill/billing_refund.taut.toml \
  examples/multi-skill/git_release.taut.toml \
  --check --json

cargo run -p taut-cli -- check \
  examples/multi-skill/incident_triage.taut.toml \
  examples/multi-skill/billing_refund.taut.toml \
  examples/multi-skill/git_release.taut.toml \
  --strict
```

Compile the 3-skill reference example (`examples/multi-skill/`) into a single `.taut` bundle, prune dead code, patch metadata or routing thresholds, extract or split individual skills, and pin reproducible SHA-256/CRC32 digests in `taut.lock`:

```bash
cargo run -p taut-cli -- compile \
  examples/multi-skill/incident_triage.taut.toml \
  examples/multi-skill/billing_refund.taut.toml \
  examples/multi-skill/git_release.taut.toml \
  -o /tmp/multi-skill.taut \
  --name workspace-ops \
  --version 3.5.0

cargo run -p taut-cli -- optimize /tmp/multi-skill.taut -o /tmp/multi-skill.opt.taut

cargo run -p taut-cli -- patch /tmp/multi-skill.taut \
  -o /tmp/multi-skill.patched.taut \
  --version 1.1.1 \
  --min-confidence 0.55 \
  --max-retries 2 \
  --json

cargo run -p taut-cli -- extract /tmp/multi-skill.taut \
  --skill billing_refund \
  -o /tmp/billing-only.taut

cargo run -p taut-cli -- extract /tmp/multi-skill.taut --split-dir /tmp/split-skills

cargo run -p taut-cli -- lock \
  examples/multi-skill/incident_triage.taut.toml \
  examples/multi-skill/billing_refund.taut.toml \
  examples/multi-skill/git_release.taut.toml \
  --bundle /tmp/multi-skill.taut \
  -o /tmp/taut.lock

cargo run -p taut-cli -- lock --check /tmp/taut.lock --json
```

Sign a bundle with detached HMAC-SHA256 provenance (`.taut.sig`), verify CRC32 integrity, signature authenticity, and CI budget/side-effect policies, run `taut doctor` or the unified `taut release-check` pre-release gate, check upgrade contract compatibility, and build a local bundle catalog:

```bash
cargo run -p taut-cli -- sign /tmp/multi-skill.taut \
  --key-file /tmp/signing.key \
  --key-id prod-2026 \
  --signer release-ci

cargo run -p taut-cli -- verify /tmp/multi-skill.taut \
  --hmac-key-file /tmp/signing.key \
  --require-reproducible \
  --max-shard-tokens 80 \
  --max-tools-per-node 3 \
  --json

cargo run -p taut-cli -- doctor /tmp/multi-skill.taut \
  --hmac-key-file /tmp/signing.key \
  --max-bundle-bytes 65536 \
  --strict \
  --json

cargo run -p taut-cli -- release-check /tmp/multi-skill.taut \
  --lock /tmp/taut.lock \
  --hmac-key-file /tmp/signing.key \
  --corpus /tmp/routing_eval.tsv \
  --min-accuracy 0.95 \
  --strict \
  --json

cargo run -p taut-cli -- compat /tmp/v1.taut /tmp/v2.taut --strict --json

cargo run -p taut-cli -- catalog /tmp/split-skills --format markdown
```

Export deterministic SPDX 2.3 / CycloneDX 1.5 / JSON SBOMs, scan multiple bundles for cross-bundle routing or tool conflicts, and gate candidate bundles against baseline token, byte, and routing latency budgets:

```bash
cargo run -p taut-cli -- sbom /tmp/multi-skill.taut   --format spdx   -o /tmp/multi-skill.spdx.json

cargo run -p taut-cli -- sbom /tmp/multi-skill.taut   --format cyclonedx   -o /tmp/multi-skill.cdx.json

cargo run -p taut-cli -- conflict-check /tmp/split-skills/*.taut   --threshold 0.92   --json

cargo run -p taut-cli -- budget-gate /tmp/v1.taut /tmp/v2.taut   --max-token-delta 0   --max-byte-delta 512   --max-p99-us 5000   --json
```

Generate deterministic shell completions (`bash`, `zsh`, `fish`) or a synchronized Markdown CLI reference directly from the command registry:

```bash
cargo run -p taut-cli -- completions bash -o /tmp/taut.bash
cargo run -p taut-cli -- completions zsh -o /tmp/_taut
cargo run -p taut-cli -- completions fish -o /tmp/taut.fish
cargo run -p taut-cli -- completions markdown -o /tmp/CLI.md
```

Inspect CRC32 integrity, shard token budgets, tool scopes, pairwise trigger collisions, and exact per-section byte ownership / optimization headroom:

```bash
cargo run -p taut-cli -- inspect /tmp/multi-skill.taut
cargo run -p taut-cli -- profile /tmp/multi-skill.taut --json
```

Disassemble a `.taut` bundle into a Markdown audit report, Mermaid flowchart, Graphviz DOT graph, or JSON inventory:

```bash
cargo run -p taut-cli -- dump /tmp/multi-skill.taut --format markdown
cargo run -p taut-cli -- dump /tmp/multi-skill.taut --format mermaid
cargo run -p taut-cli -- dump /tmp/multi-skill.taut --format dot --out /tmp/multi-skill.dot
```

Compare two compiled `.taut` bundles semantically (metadata, shard token deltas, tools, state graph, and routing vectors):

```bash
cargo run -p taut-cli -- diff /tmp/v1.taut /tmp/v2.taut
cargo run -p taut-cli -- diff /tmp/v1.taut /tmp/v2.taut --json
```

Run zero-token local routing diagnostics, explain feature-bucket attributions and ambiguity margins, synthesize an offline TSV/JSONL evaluation corpus, and audit routing accuracy/confusion pairs:

```bash
cargo run -p taut-cli -- route /tmp/multi-skill.taut \
  --query "investigate production database outage and check cluster error logs"

cargo run -p taut-cli -- explain-route /tmp/multi-skill.taut \
  --query "investigate production database outage and check cluster error logs" \
  --json

cargo run -p taut-cli -- gen-corpus /tmp/multi-skill.taut \
  --manifest examples/multi-skill/incident_triage.taut.toml \
  --manifest examples/multi-skill/billing_refund.taut.toml \
  --manifest examples/multi-skill/git_release.taut.toml \
  -o /tmp/routing_eval.tsv \
  --json

cargo run -p taut-cli -- audit-routing /tmp/multi-skill.taut \
  --corpus /tmp/routing_eval.tsv \
  --min-accuracy 0.95 \
  --max-escape-rate 0.35 \
  --json
```

Execute the deterministic harness with optional runtime `ToolPolicy` guards (`--deny-side-effect`, `--allow-tool`), simulate scripted multi-turn sessions (`taut sim`), and replay exported NDJSON traces across bundle upgrades:

```bash
cargo run -p taut-cli -- run /tmp/multi-skill.taut \
  --query "refund customer billing invoice and reverse duplicate stripe charge" \
  --trace-out /tmp/refund-baseline.ndjson

cargo run -p taut-cli -- run /tmp/multi-skill.taut \
  --query "refund customer billing invoice and reverse duplicate stripe charge" \
  --deny-side-effect external_irreversible \
  --trace-out /tmp/refund-blocked.ndjson

cargo run -p taut-cli -- sim /tmp/multi-skill.taut \
  --script turns.jsonl \
  --max-escape-rate 0.25 \
  --json

cargo run -p taut-cli -- replay /tmp/multi-skill.taut \
  --trace /tmp/refund-baseline.ndjson \
  --query "refund customer billing invoice and reverse duplicate stripe charge"
```

Verify state-graph reachability, cycles, and register dataflow (`taut graph-check`), aggregate exported NDJSON execution traces into pruning-savings and tool-usage reports (`taut trace-stats`), and run declarative offline smoke-test suites (`taut test`):

```bash
cargo run -p taut-cli -- graph-check /tmp/multi-skill.taut \
  --max-depth 8 \
  --forbid-cycles \
  --json

cargo run -p taut-cli -- trace-stats /tmp/refund-baseline.ndjson \
  --bundle /tmp/multi-skill.taut \
  --format markdown

cargo run -p taut-cli -- test /tmp/multi-skill.taut \
  --suite smoke_cases.jsonl \
  --deny-side-effect external_irreversible \
  --json
```

Audit compiled tool JSON schemas and side-effect alignment (`taut schema-audit`), sweep routing confidence thresholds and ambiguity margins offline (`taut tune-router`), and export a deterministic per-skill, per-node security and policy matrix (`taut policy-matrix`):

```bash
cargo run -p taut-cli -- schema-audit /tmp/multi-skill.taut \
  --require-required-fields \
  --strict \
  --json

cargo run -p taut-cli -- tune-router /tmp/multi-skill.taut \
  --corpus /tmp/routing_eval.tsv \
  --min-accuracy 0.95 \
  --max-escape-rate 0.35 \
  --json

cargo run -p taut-cli -- policy-matrix /tmp/multi-skill.taut \
  --format markdown \
  -o /tmp/policy-matrix.md
```

Reconstruct canonical `.taut.toml` manifests from a compiled bundle (`taut decompile`), detect per-node capability or side-effect escalations across bundle versions (`taut policy-diff`), and emit a SARIF 2.1.0 static analysis report for GitHub Code Scanning (`taut sarif`):

```bash
cargo run -p taut-cli -- decompile /tmp/multi-skill.taut \
  -o /tmp/decompiled-skills \
  --json

cargo run -p taut-cli -- policy-diff /tmp/v1.taut /tmp/v2.taut \
  --fail-on-escalation \
  --json

cargo run -p taut-cli -- sarif /tmp/multi-skill.taut \
  -o /tmp/taut-results.sarif \
  --strict
```

Stress-test local routing stability under deterministic query perturbations (`taut fuzz-route`), verify multi-party HMAC-SHA256 signature quorums and key-rotation windows (`taut cosign`), and scaffold hardened GitHub Actions or GitLab CI bundle-verification workflows (`taut ci-init`):

```bash
cargo run -p taut-cli -- fuzz-route /tmp/multi-skill.taut \
  --corpus /tmp/routing_eval.tsv \
  --seed 42 \
  --mutations 4 \
  --max-flip-rate 0.15 \
  --json

cargo run -p taut-cli -- cosign /tmp/multi-skill.taut \
  --sig /tmp/signer1.sig \
  --sig /tmp/signer2.sig \
  --keys /tmp/release-keyring.txt \
  --threshold 2 \
  --require-distinct-signers \
  --json

cargo run -p taut-cli -- ci-init \
  --provider github \
  --bundle dist/workspace-ops.taut \
  --baseline releases/v1.taut \
  -o .github/workflows/taut.yml
```

Visualize per-turn token budgets and pruning savings (`taut trace-viz`), audit `int8` quantization SNR and dimension footprints (`taut quant-audit`), and build or verify air-gapped static registry indices (`taut registry-index`):

```bash
cargo run -p taut-cli -- trace-viz /tmp/trace.ndjson \
  --format html \
  -o /tmp/trace.html

cargo run -p taut-cli -- quant-audit /tmp/multi-skill.taut \
  --corpus /tmp/routing_eval.tsv \
  --dims 64,128,256 \
  --max-drift 0.10 \
  --json

cargo run -p taut-cli -- registry-index ./dist \
  -o ./dist/index.json \
  --strict
cargo run -p taut-cli -- registry-index ./dist \
  --verify ./dist/index.json \
  --strict
```

Generate structured release notes (`taut changelog`), audit prompt shards for token bloat and redundancy (`taut shard-audit`), and assert runtime trace SLAs in CI (`taut trace-assert`):

```bash
cargo run -p taut-cli -- changelog releases/v1.taut dist/workspace-ops.taut \
  --format markdown \
  --fail-on-breaking \
  -o CHANGELOG.md

cargo run -p taut-cli -- shard-audit dist/workspace-ops.taut \
  --max-shard-tokens 80 \
  --max-dup-ratio 0.75 \
  --strict \
  --json

cargo run -p taut-cli -- trace-assert /tmp/trace.ndjson \
  --max-prompt-tokens 400 \
  --max-steps 4 \
  --forbid-escape \
  --require-completed \
  --json
```

Compare execution traces for regressions (`taut trace-diff`), lint manifest trigger quality before compilation (`taut lint-triggers`), and cross-verify bundle digests across lockfile, registry index, and SBOM artifacts (`taut attest-verify`):

```bash
cargo run -p taut-cli -- trace-diff /tmp/base.ndjson /tmp/candidate.ndjson \
  --max-prompt-delta 20 \
  --fail-on-route-drift \
  --json

cargo run -p taut-cli -- lint-triggers \
  examples/multi-skill/incident_triage.taut.toml \
  examples/multi-skill/billing_refund.taut.toml \
  --min-triggers 1 \
  --max-overlap 0.40 \
  --strict

cargo run -p taut-cli -- attest-verify dist/workspace-ops.taut \
  --lock dist/workspace-ops.lock.toml \
  --index dist/index.json \
  --sbom dist/sbom.json \
  --json
```

Inspect section-level bundle byte footprints (`taut size-report`), export state-machine DAG diagrams (`taut graph-viz`), and lock golden routing/token snapshots in CI (`taut snapshot`):

```bash
cargo run -p taut-cli -- size-report dist/workspace-ops.taut \
  --budget-bytes 32768 \
  --top 5 \
  --json

cargo run -p taut-cli -- graph-viz dist/workspace-ops.taut \
  --format mermaid \
  -o docs/graph.mmd

cargo run -p taut-cli -- snapshot dist/workspace-ops.taut \
  --corpus /tmp/corpus.toml \
  --snapshot tests/golden.snap.json \
  --update
```

Verify drop-in upgrade safety (`taut upgrade-check`), measure per-node routing coverage (`taut coverage`), and compute a weighted 0–100 executive health grade (`taut scorecard`):

```bash
cargo run -p taut-cli -- upgrade-check dist/ops-v1.taut dist/ops-v2.taut \
  --max-size-growth-pct 25.0 \
  --json

cargo run -p taut-cli -- coverage dist/workspace-ops.taut \
  --corpus /tmp/corpus.toml \
  --min-node-coverage 1.0 \
  --json

cargo run -p taut-cli -- scorecard dist/workspace-ops.taut \
  --min-score 90 \
  --json
```

Audit register dataflow (`taut register-audit`), scan a directory of bundles for fleet health (`taut fleet-report`), and fingerprint canonical sections across releases (`taut fingerprint`):

```bash
cargo run -p taut-cli -- register-audit dist/workspace-ops.taut \
  --strict \
  --json

cargo run -p taut-cli -- fleet-report dist/ \
  --max-bytes 65536 \
  --json

cargo run -p taut-cli -- fingerprint dist/ops-v1.taut dist/ops-v2.taut \
  --json
```

Audit per-node escape policies (`taut escape-audit`), map reachable side-effect blast radius (`taut blast-radius`), and generate a self-contained Markdown spec card (`taut doc-gen`):

```bash
cargo run -p taut-cli -- escape-audit dist/workspace-ops.taut \
  --max-retries 3 \
  --min-confidence 0.5 \
  --json

cargo run -p taut-cli -- blast-radius dist/workspace-ops.taut \
  --max-irreversible 2 \
  --json

cargo run -p taut-cli -- doc-gen dist/workspace-ops.taut \
  -o dist/SPEC_CARD.md
```

Benchmark routing latency & footprint (`taut perf-gate`), audit transition edge priorities (`taut edge-audit`), and generate Markdown release notes between versions (`taut release-notes`):

```bash
cargo run -p taut-cli -- perf-gate dist/workspace-ops.taut \
  --corpus dist/corpus.toml \
  --max-p99-us 500 \
  --max-bundle-kb 64 \
  --json

cargo run -p taut-cli -- edge-audit dist/workspace-ops.taut \
  --strict \
  --json

cargo run -p taut-cli -- release-notes dist/ops-v1.taut dist/ops-v2.taut \
  -o dist/RELEASE_NOTES.md
```

Audit cross-bundle tool overlap (`taut tool-overlap`), quantify prompt shard deduplication savings (`taut shard-dedup`), and run a single-pass enterprise compliance gate (`taut compliance-gate`):

```bash
cargo run -p taut-cli -- tool-overlap dist/ops-v1.taut dist/ops-v2.taut \
  --fail-on-conflict \
  --json

cargo run -p taut-cli -- shard-dedup dist/ops-v1.taut dist/ops-v2.taut \
  --json

cargo run -p taut-cli -- compliance-gate dist/workspace-ops.taut \
  --max-shard-tokens 512 \
  --max-retries 3 \
  --json
```

Audit quantized routing vector separation (`taut vector-audit`), map worst-case per-turn active token budgets (`taut token-map`), and export self-contained health badges (`taut badge`):

```bash
cargo run -p taut-cli -- vector-audit dist/workspace-ops.taut \
  --min-separation 0.05 \
  --json

cargo run -p taut-cli -- token-map dist/workspace-ops.taut \
  --max-turn-tokens 2048 \
  --json

cargo run -p taut-cli -- badge dist/workspace-ops.taut \
  --format svg \
  -o dist/taut-badge.svg
```

Audit unreachable nodes and orphan tools (`taut orphan-audit`), verify byte-for-byte reproducible builds (`taut repro-check`), and export node-by-tool incidence matrices (`taut matrix`):

```bash
cargo run -p taut-cli -- orphan-audit dist/workspace-ops.taut \
  --strict \
  --json

cargo run -p taut-cli -- repro-check dist/build1.taut dist/build2.taut \
  --json

cargo run -p taut-cli -- matrix dist/workspace-ops.taut \
  --format markdown
```

Inspect routing confidence distributions (`taut confidence-hist`), score attached tool side-effect risk (`taut risk-report`), and scan bundles for accidental secrets before release (`taut secret-scan`):

```bash
cargo run -p taut-cli -- confidence-hist dist/workspace-ops.taut \
  --bins 5 \
  --json

cargo run -p taut-cli -- risk-report dist/workspace-ops.taut \
  --max-risk-score 20 \
  --json

cargo run -p taut-cli -- secret-scan dist/workspace-ops.taut \
  --json
```

Inspect low-level binary headers (`taut header`), filter compiled skills (`taut skills`), and estimate deterministic compression savings (`taut compress-est`):

```bash
cargo run -p taut-cli -- header dist/workspace-ops.taut \
  --json

cargo run -p taut-cli -- skills dist/workspace-ops.taut \
  --filter billing \
  --json

cargo run -p taut-cli -- compress-est dist/workspace-ops.taut \
  --json
```

Inspect a single graph node (`taut node-info`), inspect one tool and its referencing nodes (`taut tool-info`), and print a one-line CI telemetry summary (`taut stats`):

```bash
cargo run -p taut-cli -- node-info dist/workspace-ops.taut \
  --node 1 \
  --json

cargo run -p taut-cli -- tool-info dist/workspace-ops.taut \
  --tool 1 \
  --json

cargo run -p taut-cli -- stats dist/workspace-ops.taut
```

Inspect one prompt shard (`taut shard-info`), compute or verify CRC32/FNV-1a integrity digests (`taut checksum`), and search across compiled prompts and schemas (`taut grep`):

```bash
cargo run -p taut-cli -- shard-info dist/workspace-ops.taut \
  --shard 1 \
  --json

cargo run -p taut-cli -- checksum dist/workspace-ops.taut \
  --json

cargo run -p taut-cli -- grep dist/workspace-ops.taut \
  refund --ignore-case --json
```

Find shortest directed transition paths (`taut path`), inspect vector-targeted entrypoints and reachability (`taut entrypoints`), and list terminal/escape sinks (`taut terminals`):

```bash
cargo run -p taut-cli -- path dist/workspace-ops.taut \
  --from 1 --to 1 --json

cargo run -p taut-cli -- entrypoints dist/workspace-ops.taut \
  --json

cargo run -p taut-cli -- terminals dist/workspace-ops.taut \
  --json
```

Detect directed cycles (`taut cycles`), profile entrypoint hop depth and diameter (`taut depth`), and audit node fan-in/fan-out degrees (`taut degree`):

```bash
cargo run -p taut-cli -- cycles dist/workspace-ops.taut \
  --json

cargo run -p taut-cli -- depth dist/workspace-ops.taut \
  --json

cargo run -p taut-cli -- degree dist/workspace-ops.taut \
  --max-out 16 --json
```

Analyze strongly connected components (`taut scc`), compute deterministic Kahn topological order and layers (`taut topo`), and report graph density and branching metrics (`taut density`):

```bash
cargo run -p taut-cli -- scc dist/workspace-ops.taut \
  --json

cargo run -p taut-cli -- topo dist/workspace-ops.taut \
  --json

cargo run -p taut-cli -- density dist/workspace-ops.taut \
  --json
```

Inspect node ancestor/descendant lineage (`taut lineage`), export directed transition edges (`taut edges`), and print a one-shot executive bundle summary (`taut summary`):

```bash
cargo run -p taut-cli -- lineage dist/workspace-ops.taut \
  --node 1 --json

cargo run -p taut-cli -- edges dist/workspace-ops.taut \
  --format csv

cargo run -p taut-cli -- summary dist/workspace-ops.taut \
  --json
```

Rank fan-in/fan-out node hotspots (`taut hotspots`), audit sink and dead-end nodes (`taut sinks`), and detect direct self-loops and mutual 2-cycles (`taut loops`):

```bash
cargo run -p taut-cli -- hotspots dist/workspace-ops.taut \
  --top 5 --json

cargo run -p taut-cli -- sinks dist/workspace-ops.taut \
  --fail-on-dead-end --json

cargo run -p taut-cli -- loops dist/workspace-ops.taut \
  --fail-on-loop --json
```

Benchmark local `int8` routing latency (p50/p99) and token-footprint reduction across 12 compiled skills:

```bash
cargo run -p taut-cli -- bench --skills 12 --iterations 200
cargo run -p taut-cli -- bench --skills 12 --iterations 200 --json
```

Merge two compiled `.taut` bundles with deterministic ID remapping and collision checks:

```bash
cargo run -p taut-cli -- merge bundle_a.taut bundle_b.taut -o merged.taut
```

## Verification Gates

Run the full local quality gate before opening a pull request:

```bash
cargo fmt --all -- --check
python3 -W error scripts/verify_repo.py
python3 -W error -m unittest discover -s tests -v
RUSTFLAGS="-D warnings" cargo clippy --workspace --all-targets -- -D warnings
RUSTFLAGS="-D warnings" cargo test --workspace --all-targets
```

## Documentation

- [`SPEC.md`](SPEC.md) — Binary `.taut` v1 format, compilation pipeline, and runtime execution contract
- [`ROADMAP.md`](ROADMAP.md) — Completed v0.1–v1.3 milestones and upcoming v1.4 roadmap
- [`CONTRIBUTING.md`](CONTRIBUTING.md) — Contribution workflow and non-negotiable quality gates
- [`examples/multi-skill/README.md`](examples/multi-skill/README.md) — Multi-skill reference walkthrough
