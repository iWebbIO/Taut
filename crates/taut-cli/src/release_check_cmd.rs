use std::fmt::Write as _;
use std::path::PathBuf;

use taut_format::IDLE_CONTEXT_TOKENS;
use taut_router::local_routing_llm_tokens;

use crate::audit_routing_cmd::cmd_audit_routing;
use crate::compat_cmd::cmd_compat;
use crate::doctor_cmd::cmd_doctor;
use crate::lock_cmd::cmd_lock;

const RELEASE_CHECK_USAGE: &str = "\
USAGE:
    taut release-check <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --lock <FILE>                 Verify taut.lock source and bundle SHA-256/CRC32 digests
    --baseline <OLD.taut>         Verify strict contract compatibility against a previous bundle
    --corpus <FILE>               Run zero-token routing accuracy audit against a TSV/JSONL corpus
    --min-accuracy <FLOAT>        Minimum routing accuracy in [0.0, 1.0] (with --corpus)
    --max-escape-rate <FLOAT>     Maximum escape-hatch rate in [0.0, 1.0] (with --corpus)
    --sig <FILE>                  Detached .taut.sig path for HMAC verification
    --hmac-key-file <FILE>        Verify detached HMAC-SHA256 signature using key file
    --hmac-key-env <VAR>          Verify detached HMAC-SHA256 signature using env var
    --collision-threshold <F>     Pairwise trigger collision threshold in 0.0..=1.0
    --max-bundle-bytes <N>        Fail if bundle size exceeds N bytes
    --strict                      Treat doctor warnings as failures
    --json                        Emit machine-readable JSON release-readiness report
    -h, --help                    Print help for release-check";

#[derive(Debug, Default)]
struct ReleaseCheckArgs {
    bundle: Option<PathBuf>,
    lock: Option<PathBuf>,
    baseline: Option<PathBuf>,
    corpus: Option<PathBuf>,
    min_accuracy: Option<String>,
    max_escape_rate: Option<String>,
    sig: Option<PathBuf>,
    hmac_key_file: Option<PathBuf>,
    hmac_key_env: Option<String>,
    collision_threshold: Option<String>,
    max_bundle_bytes: Option<String>,
    strict: bool,
    json: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GateStatus {
    Pass,
    Fail,
    Skip,
}

impl GateStatus {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Skip => "skip",
        }
    }
}

#[derive(Debug, Clone)]
struct GateOutcome {
    name: &'static str,
    status: GateStatus,
    detail: String,
}

pub fn cmd_release_check(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(RELEASE_CHECK_USAGE.to_owned());
    }

    let opts = parse_args(args)?;
    let bundle_path = opts
        .bundle
        .as_ref()
        .ok_or_else(|| "missing <BUNDLE.taut> path. Run `taut release-check --help`.".to_owned())?;
    if (opts.min_accuracy.is_some() || opts.max_escape_rate.is_some()) && opts.corpus.is_none() {
        return Err(
            "`--min-accuracy` and `--max-escape-rate` require `--corpus <FILE>`".to_owned(),
        );
    }

    let bundle_str = bundle_path.display().to_string();
    let mut gates: Vec<GateOutcome> = Vec::with_capacity(4);

    // Gate 1: doctor (always enabled)
    let mut doctor_args = vec![bundle_str.clone()];
    if let Some(ref sig) = opts.sig {
        doctor_args.push("--sig".to_owned());
        doctor_args.push(sig.display().to_string());
    }
    if let Some(ref key_file) = opts.hmac_key_file {
        doctor_args.push("--hmac-key-file".to_owned());
        doctor_args.push(key_file.display().to_string());
    }
    if let Some(ref key_env) = opts.hmac_key_env {
        doctor_args.push("--hmac-key-env".to_owned());
        doctor_args.push(key_env.clone());
    }
    if let Some(ref thresh) = opts.collision_threshold {
        doctor_args.push("--collision-threshold".to_owned());
        doctor_args.push(thresh.clone());
    }
    if let Some(ref max_bytes) = opts.max_bundle_bytes {
        doctor_args.push("--max-bundle-bytes".to_owned());
        doctor_args.push(max_bytes.clone());
    }
    if opts.strict {
        doctor_args.push("--strict".to_owned());
    }
    gates.push(run_gate("doctor", cmd_doctor(&doctor_args)));

    // Gate 2: lockfile verification (optional)
    if let Some(ref lock_path) = opts.lock {
        let lock_args = vec![
            "--check".to_owned(),
            lock_path.display().to_string(),
            "--bundle".to_owned(),
            bundle_str.clone(),
        ];
        gates.push(run_gate("lock", cmd_lock(&lock_args)));
    } else {
        gates.push(GateOutcome {
            name: "lock",
            status: GateStatus::Skip,
            detail: "skipped (no --lock provided)".to_owned(),
        });
    }

    // Gate 3: strict contract compatibility vs baseline (optional)
    if let Some(ref baseline_path) = opts.baseline {
        let compat_args = vec![
            baseline_path.display().to_string(),
            bundle_str.clone(),
            "--strict".to_owned(),
        ];
        gates.push(run_gate("compat", cmd_compat(&compat_args)));
    } else {
        gates.push(GateOutcome {
            name: "compat",
            status: GateStatus::Skip,
            detail: "skipped (no --baseline provided)".to_owned(),
        });
    }

    // Gate 4: zero-token routing corpus audit (optional)
    if let Some(ref corpus_path) = opts.corpus {
        let mut audit_args = vec![
            bundle_str.clone(),
            "--corpus".to_owned(),
            corpus_path.display().to_string(),
        ];
        if let Some(ref acc) = opts.min_accuracy {
            audit_args.push("--min-accuracy".to_owned());
            audit_args.push(acc.clone());
        }
        if let Some(ref esc) = opts.max_escape_rate {
            audit_args.push("--max-escape-rate".to_owned());
            audit_args.push(esc.clone());
        }
        gates.push(run_gate("audit-routing", cmd_audit_routing(&audit_args)));
    } else {
        gates.push(GateOutcome {
            name: "audit-routing",
            status: GateStatus::Skip,
            detail: "skipped (no --corpus provided)".to_owned(),
        });
    }

    let gates_passed = gates
        .iter()
        .filter(|g| g.status == GateStatus::Pass)
        .count();
    let gates_failed = gates
        .iter()
        .filter(|g| g.status == GateStatus::Fail)
        .count();
    let gates_run = gates_passed + gates_failed;
    let passed = gates_failed == 0;

    let rendered = if opts.json {
        render_json(
            &bundle_str,
            passed,
            gates_run,
            gates_passed,
            gates_failed,
            &gates,
        )
    } else {
        render_text(
            &bundle_str,
            passed,
            gates_run,
            gates_passed,
            gates_failed,
            &gates,
        )
    };

    if passed {
        Ok(rendered)
    } else {
        Err(rendered)
    }
}

fn run_gate(name: &'static str, result: Result<String, String>) -> GateOutcome {
    match result {
        Ok(output) => GateOutcome {
            name,
            status: GateStatus::Pass,
            detail: first_summary_line(&output),
        },
        Err(err) => GateOutcome {
            name,
            status: GateStatus::Fail,
            detail: first_summary_line(&err),
        },
    }
}

fn first_summary_line(s: &str) -> String {
    s.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("ok")
        .to_owned()
}

fn parse_args(args: &[String]) -> Result<ReleaseCheckArgs, String> {
    let mut opts = ReleaseCheckArgs::default();
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "--lock" => opts.lock = Some(PathBuf::from(next_val(args, &mut i, arg)?)),
            "--baseline" => opts.baseline = Some(PathBuf::from(next_val(args, &mut i, arg)?)),
            "--corpus" => opts.corpus = Some(PathBuf::from(next_val(args, &mut i, arg)?)),
            "--min-accuracy" => opts.min_accuracy = Some(next_val(args, &mut i, arg)?.to_owned()),
            "--max-escape-rate" => {
                opts.max_escape_rate = Some(next_val(args, &mut i, arg)?.to_owned())
            }
            "--sig" => opts.sig = Some(PathBuf::from(next_val(args, &mut i, arg)?)),
            "--hmac-key-file" => {
                opts.hmac_key_file = Some(PathBuf::from(next_val(args, &mut i, arg)?))
            }
            "--hmac-key-env" => opts.hmac_key_env = Some(next_val(args, &mut i, arg)?.to_owned()),
            "--collision-threshold" => {
                opts.collision_threshold = Some(next_val(args, &mut i, arg)?.to_owned())
            }
            "--max-bundle-bytes" => {
                opts.max_bundle_bytes = Some(next_val(args, &mut i, arg)?.to_owned())
            }
            "--strict" => opts.strict = true,
            "--json" => opts.json = true,
            other if other.starts_with('-') => {
                return Err(format!(
                    "unknown option '{other}' for `taut release-check`. Run `taut release-check --help`."
                ));
            }
            path => {
                if opts.bundle.is_some() {
                    return Err(format!(
                        "unexpected extra positional argument `{path}`. Expected single <BUNDLE.taut>."
                    ));
                }
                opts.bundle = Some(PathBuf::from(path));
            }
        }
        i += 1;
    }
    Ok(opts)
}

fn next_val<'a>(args: &'a [String], i: &mut usize, flag: &str) -> Result<&'a str, String> {
    *i += 1;
    args.get(*i)
        .map(String::as_str)
        .ok_or_else(|| format!("missing value for `{flag}`"))
}

fn render_text(
    bundle: &str,
    passed: bool,
    gates_run: usize,
    gates_passed: usize,
    gates_failed: usize,
    gates: &[GateOutcome],
) -> String {
    let mut out = String::new();
    let verdict = if passed { "READY" } else { "BLOCKED" };
    let _ = writeln!(out, "taut release-check: {verdict}");
    let _ = writeln!(out, "  bundle: {bundle}");
    let _ = writeln!(
        out,
        "  gates: {gates_passed}/{gates_run} passed, {gates_failed} failed"
    );
    let _ = writeln!(
        out,
        "  overhead: {IDLE_CONTEXT_TOKENS} idle tokens, {} routing LLM tokens",
        local_routing_llm_tokens()
    );
    for g in gates {
        let tag = match g.status {
            GateStatus::Pass => "PASS",
            GateStatus::Fail => "FAIL",
            GateStatus::Skip => "SKIP",
        };
        let _ = writeln!(out, "  [{tag}] {}: {}", g.name, g.detail);
    }
    out.trim_end_matches('\n').to_owned()
}

fn render_json(
    bundle: &str,
    passed: bool,
    gates_run: usize,
    gates_passed: usize,
    gates_failed: usize,
    gates: &[GateOutcome],
) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"passed\":{passed},\"bundle\":\"{}\",\"gates_run\":{gates_run},\"gates_passed\":{gates_passed},\"gates_failed\":{gates_failed},\"idle_context_tokens\":{IDLE_CONTEXT_TOKENS},\"routing_llm_tokens\":{},\"gates\":[",
        json_escape(bundle),
        local_routing_llm_tokens()
    );
    for (idx, g) in gates.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"name\":\"{}\",\"status\":\"{}\",\"detail\":\"{}\"}}",
            g.name,
            g.status.as_str(),
            json_escape(&g.detail)
        );
    }
    out.push_str("]}");
    out
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_check_rejects_accuracy_flag_without_corpus() {
        let err = cmd_release_check(&[
            "dummy.taut".to_owned(),
            "--min-accuracy".to_owned(),
            "0.95".to_owned(),
        ])
        .expect_err("must reject --min-accuracy without --corpus");
        assert!(err.contains("--corpus"));
    }
}
