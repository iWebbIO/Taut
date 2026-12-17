#![forbid(unsafe_code)]
#![deny(warnings)]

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
    compile    Compile skill manifests into a single .taut bundle (Phase 5: M5.1)
    merge      Merge multiple .taut bundles with collision checks (Phase 5: M5.1)
    inspect    Inspect .taut bundle sections and token budgets (Phase 5: M5.1)
    route      Run zero-token local routing diagnostics (Phase 5: M5.2)
    run        Execute a .taut bundle via the deterministic harness (Phase 5: M5.2)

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
    let mut iter = args.into_iter();
    let _bin = iter.next();
    match iter.next().as_ref().map(AsRef::as_ref) {
        None | Some("-h") | Some("--help") | Some("help") => Ok(USAGE.to_string()),
        Some("-V") | Some("--version") | Some("version") => Ok(version_line()),
        Some(cmd @ ("compile" | "merge" | "inspect" | "route" | "run")) => Err(format!(
            "command '{cmd}' is scheduled for Phase 5 (see ROADMAP.md)"
        )),
        Some(other) => Err(format!(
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
    fn scheduled_subcommand_reports_roadmap_status() {
        let err = dispatch(["taut", "compile"]).expect_err("unimplemented command must fail");
        assert!(err.contains("Phase 5"));
    }
}
