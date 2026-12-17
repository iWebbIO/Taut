# Contributing to Taut

Taut is built on strict architectural and engineering discipline so the compiler, `.taut` format, and runtime harness remain fast, deterministic, and free of context bloat.

## Core Guardrails

1. **Zero Idle Context Overhead**: Never introduce designs that preload full skill prose or unfiltered MCP tool catalogs into LLM context.
2. **Deterministic Harness Loop**: Control flow belongs in the state machine. LLM calls are stateless co-processor invocations scoped to a single active node (30–80 token micro-prompt shard, 1–3 valid tools) with immediate pruning on transition.
3. **Zero-Dependency Core**: Core crates (`taut-format`, `taut-router`, `taut-compiler`, `taut-runtime`) must rely only on the Rust standard library unless an explicit RFC justifies a dependency.
4. **Memory Safety**: Every Rust crate must declare `#![forbid(unsafe_code)]`.
5. **Strict Warnings-as-Errors**: Zero compiler warnings, zero Clippy warnings, and clean formatting are mandatory for every PR.

## Atomic 1-Hour Milestone Workflow

Every contribution should deliver **one atomic, review-ready milestone** from `ROADMAP.md`:

1. **Check for collisions first**: Inspect recent commits on `main`, open PRs, and active branches before starting work. Do not duplicate an in-flight milestone.
2. **Pick the highest-priority unblocked item**: Reference the milestone ID (e.g., `M1.1`) in your branch name, commit message, and PR description.
3. **Use clean topic branches**: Name branches `<type>/<unique-slug>` (for example, `feat/m1-1-bundle-header-codec` or `chore/bootstrap-foundation`).
4. **Ship tests with every change**: Every feature or bug fix must include unit and/or integration tests verifying both happy paths and failure/edge cases.
5. **Keep PRs focused**: Avoid mixing unrelated refactors with milestone implementation.

## Required Automated Verification Gates

Before opening a pull request, run all applicable checks locally and include the exact commands and results in your PR description:

### Repository Integrity & Hygiene (Always Required)

```bash
python3 scripts/verify_repo.py
python3 -m unittest discover -s tests -v
```

### Rust Workspace Gates (Required once `Cargo.toml` exists)

```bash
cargo fmt --all -- --check
RUSTFLAGS="-D warnings" cargo clippy --workspace --all-targets -- -D warnings
RUSTFLAGS="-D warnings" cargo test --workspace --all-targets
```

## Commit & Security Hygiene

- Use [Conventional Commits](https://www.conventionalcommits.org/): `<type>(<scope>): <concise summary>`.
- Never commit secrets, personal access tokens, `.git/config` credentials, or temporary build artifacts.
- Keep pull requests targeting `main` with a clear `## Summary` and `## Verification` section.
