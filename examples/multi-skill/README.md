# Multi-Skill Reference Example

This example demonstrates compiling three independent skills (`incident_triage`, `billing_refund`, and `git_release`) into a single CRC32-verified `.taut` bundle with **0 idle context tokens**, **0 LLM routing tokens**, strict per-node tool scoping (`<= 3` tools), and immediate pruning of raw intermediate tool outputs across state transitions.

## Quickstart

Compile all three skill manifests into a single `.taut` bundle:

```bash
cargo run -p taut-cli -- compile \
  examples/multi-skill/incident_triage.taut.toml \
  examples/multi-skill/billing_refund.taut.toml \
  examples/multi-skill/git_release.taut.toml \
  -o /tmp/multi-skill.taut \
  --name workspace-ops \
  --version 0.1.0
```

Inspect bundle integrity, shard token budgets, tool scopes, and pairwise trigger collisions:

```bash
cargo run -p taut-cli -- inspect /tmp/multi-skill.taut
```

Test zero-token local routing diagnostics:

```bash
cargo run -p taut-cli -- route /tmp/multi-skill.taut \
  --query "investigate production database outage and check cluster error logs"
```

Run the deterministic harness with NDJSON execution tracing and legacy `SKILL.md`/MCP token-savings comparison:

```bash
cargo run -p taut-cli -- run /tmp/multi-skill.taut \
  --query "refund customer billing invoice and reverse duplicate stripe charge" \
  --trace
```
