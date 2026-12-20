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
| `crates/taut-format` | Binary `.taut` v1 container, header/section directory, IEEE CRC32 integrity checks, codecs for metadata, shards, tools, quantized vectors, and state graphs, plus deterministic corruption/truncation fuzz tests |
| `crates/taut-router` | Deterministic local feature encoder, symmetric `int8` quantization, and zero-token hierarchical quantized routing engine |
| `crates/taut-compiler` | `.taut.toml` manifest parser, static graph/budget/cycle validator, multi-skill namespace merger with collision detection, deterministic `.taut` binary emitter, and adversarial manifest fuzz tests |
| `crates/taut-runtime` | Deterministic `StateMachineExecutor`, typed `RegisterStore`, `JitContextAssembler`, `ContextPruner`, bounded `EscapeController`, and NDJSON `ExecutionTrace` |
| `crates/taut-cli` | Single binary (`taut`) implementing `compile`, `merge`, `inspect`, `route`, `run`, `bench`, and `dump` |

## Quickstart

Compile the 3-skill reference example (`examples/multi-skill/`) into a single `.taut` bundle:

```bash
cargo run -p taut-cli -- compile \
  examples/multi-skill/incident_triage.taut.toml \
  examples/multi-skill/billing_refund.taut.toml \
  examples/multi-skill/git_release.taut.toml \
  -o /tmp/multi-skill.taut \
  --name workspace-ops \
  --version 0.2.0
```

Inspect CRC32 integrity, shard token budgets, tool scopes, and pairwise trigger collisions:

```bash
cargo run -p taut-cli -- inspect /tmp/multi-skill.taut
```

Disassemble a `.taut` bundle into a Markdown audit report, Mermaid flowchart, Graphviz DOT graph, or JSON inventory:

```bash
cargo run -p taut-cli -- dump /tmp/multi-skill.taut --format markdown
cargo run -p taut-cli -- dump /tmp/multi-skill.taut --format mermaid
cargo run -p taut-cli -- dump /tmp/multi-skill.taut --format dot --out /tmp/multi-skill.dot
```

Run zero-token local routing diagnostics:

```bash
cargo run -p taut-cli -- route /tmp/multi-skill.taut \
  --query "investigate production database outage and check cluster error logs"
```

Execute the deterministic harness with NDJSON trace output and legacy `SKILL.md`/MCP token-savings comparison:

```bash
cargo run -p taut-cli -- run /tmp/multi-skill.taut \
  --query "refund customer billing invoice and reverse duplicate stripe charge" \
  --trace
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
- [`ROADMAP.md`](ROADMAP.md) — Completed v0.1/v0.2 milestones and upcoming v0.3 roadmap
- [`CONTRIBUTING.md`](CONTRIBUTING.md) — Contribution workflow and non-negotiable quality gates
- [`examples/multi-skill/README.md`](examples/multi-skill/README.md) — Multi-skill reference walkthrough
