use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_compiler::{optimize_bundle, OptimizeConfig};
use taut_format::{
    crc32, TautBundle, DEFAULT_COLLISION_THRESHOLD, IDLE_CONTEXT_TOKENS, MAX_SHARD_TOKENS,
    MAX_TOOLS_PER_NODE,
};
use taut_router::{local_routing_llm_tokens, quantized_dot_slices};

use crate::sign_cmd::{default_sig_path, load_hmac_key, BundleSignature};

const DOCTOR_USAGE: &str = "\
USAGE:
    taut doctor <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --sig <FILE>                 Detached .taut.sig file path (default: <BUNDLE.taut>.sig)
    --hmac-key-file <FILE>       Verify detached HMAC-SHA256 signature using key file
    --hmac-key-env <VAR>         Verify detached HMAC-SHA256 signature using env var
    --collision-threshold <F>    Pairwise trigger collision threshold in 0.0..=1.0 (default: 0.92)
    --max-bundle-bytes <N>       Fail if the .taut bundle exceeds N bytes
    --strict                     Treat warnings (dead code, non-zero timestamp) as failures
    --json                       Emit machine-readable JSON health report
    -h, --help                   Print help information";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus {
    Pass,
    Warn,
    Fail,
}

impl CheckStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Warn => "warn",
            Self::Fail => "fail",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorCheck {
    pub name: &'static str,
    pub status: CheckStatus,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DoctorOptions {
    pub collision_threshold: f32,
    pub max_bundle_bytes: Option<usize>,
    pub strict: bool,
}

impl Default for DoctorOptions {
    fn default() -> Self {
        Self {
            collision_threshold: DEFAULT_COLLISION_THRESHOLD,
            max_bundle_bytes: None,
            strict: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorReport {
    pub healthy: bool,
    pub strict: bool,
    pub bundle_name: String,
    pub bundle_version: String,
    pub bundle_bytes: usize,
    pub file_crc32: u32,
    pub idle_context_tokens: usize,
    pub routing_llm_tokens: usize,
    pub pass_count: usize,
    pub warn_count: usize,
    pub fail_count: usize,
    pub checks: Vec<DoctorCheck>,
}

/// Executes `taut doctor <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_doctor(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(DOCTOR_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut sig_path: Option<PathBuf> = None;
    let mut hmac_key_file: Option<PathBuf> = None;
    let mut hmac_key_env: Option<String> = None;
    let mut opts = DoctorOptions::default();
    let mut json_mode = false;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--sig" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --sig".to_string())?;
                sig_path = Some(PathBuf::from(val));
            }
            "--hmac-key-file" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --hmac-key-file".to_string())?;
                hmac_key_file = Some(PathBuf::from(val));
            }
            "--hmac-key-env" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --hmac-key-env".to_string())?;
                hmac_key_env = Some(val.clone());
            }
            "--collision-threshold" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --collision-threshold".to_string())?;
                opts.collision_threshold = parse_unit_f32("--collision-threshold", val)?;
            }
            "--max-bundle-bytes" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --max-bundle-bytes".to_string())?;
                let bytes = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --max-bundle-bytes '{val}'"))?;
                opts.max_bundle_bytes = Some(bytes);
            }
            "--strict" => opts.strict = true,
            "--json" => json_mode = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut doctor'"));
            }
            positional => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{positional}' for 'taut doctor'"
                    ));
                }
                bundle_path = Some(PathBuf::from(positional));
            }
        }
        idx += 1;
    }

    let bpath = bundle_path.ok_or_else(|| {
        "taut doctor requires a <BUNDLE.taut> path. Run 'taut doctor --help'.".to_string()
    })?;

    let raw = fs::read(&bpath)
        .map_err(|err| format!("failed to read bundle '{}': {err}", bpath.display()))?;
    let bundle = TautBundle::decode(&raw).map_err(|err| {
        format!(
            "CRC32/integrity verification failed for '{}': {err}",
            bpath.display()
        )
    })?;

    let sig_check = if sig_path.is_some() || hmac_key_file.is_some() || hmac_key_env.is_some() {
        let key_bytes = load_hmac_key(hmac_key_file.as_deref(), hmac_key_env.as_deref())?;
        let spath = sig_path.unwrap_or_else(|| default_sig_path(&bpath));
        let res = fs::read_to_string(&spath)
            .map_err(|err| format!("failed to read signature '{}': {err}", spath.display()))
            .and_then(|txt| BundleSignature::parse_toml(&txt))
            .and_then(|sig| {
                sig.verify(&bundle, &raw, &key_bytes)?;
                Ok(format!(
                    "valid HMAC-SHA256 signature (key_id='{}', signer='{}')",
                    sig.key_id, sig.signer
                ))
            });
        Some(res)
    } else {
        None
    };

    let report = run_doctor(&bundle, &raw, opts, sig_check);
    let rendered = if json_mode {
        render_json(&report)
    } else {
        render_human(&report)
    };

    if report.healthy {
        Ok(rendered)
    } else {
        Err(rendered)
    }
}

/// Runs the unified CI health suite on a decoded `.taut` bundle.
pub fn run_doctor(
    bundle: &TautBundle,
    raw: &[u8],
    opts: DoctorOptions,
    sig_check: Option<Result<String, String>>,
) -> DoctorReport {
    let mut checks = Vec::new();
    let file_crc32 = crc32(raw);

    // 1. CRC32 & container integrity (already verified by TautBundle::decode).
    checks.push(DoctorCheck {
        name: "crc32_integrity",
        status: CheckStatus::Pass,
        detail: format!(
            "section and file IEEE CRC32 verified (0x{file_crc32:08x}, {} bytes)",
            raw.len()
        ),
    });

    // 2. Zero idle context & zero-token local routing invariants.
    let idle = IDLE_CONTEXT_TOKENS;
    let routing = local_routing_llm_tokens();
    checks.push(DoctorCheck {
        name: "zero_idle_invariant",
        status: if idle == 0 && routing == 0 {
            CheckStatus::Pass
        } else {
            CheckStatus::Fail
        },
        detail: format!("idle_context_tokens={idle}, local_routing_llm_tokens={routing}"),
    });

    // 3. Shard token budgets.
    let max_shard = bundle
        .shards()
        .shards()
        .iter()
        .map(|s| s.token_count)
        .max()
        .unwrap_or(0);
    let min_shard = bundle
        .shards()
        .shards()
        .iter()
        .map(|s| s.token_count)
        .min()
        .unwrap_or(0);
    checks.push(DoctorCheck {
        name: "shard_token_budgets",
        status: if max_shard <= MAX_SHARD_TOKENS {
            CheckStatus::Pass
        } else {
            CheckStatus::Fail
        },
        detail: format!(
            "{} shards within budget (min={min_shard}, max={max_shard}, cap={MAX_SHARD_TOKENS} tokens)",
            bundle.shards().shards().len()
        ),
    });

    // 4. Per-node scoped tool cap.
    let max_tools = bundle
        .graph()
        .nodes()
        .iter()
        .map(|n| n.tool_ids.len())
        .max()
        .unwrap_or(0);
    checks.push(DoctorCheck {
        name: "tool_scope_cap",
        status: if max_tools <= MAX_TOOLS_PER_NODE {
            CheckStatus::Pass
        } else {
            CheckStatus::Fail
        },
        detail: format!(
            "{} nodes checked (max {max_tools} tools/node, cap={MAX_TOOLS_PER_NODE})",
            bundle.graph().nodes().len()
        ),
    });

    // 5. Pairwise root trigger collision audit.
    let root_vecs: Vec<_> = bundle
        .vectors()
        .entries()
        .iter()
        .filter(|v| v.scope_node_id.is_none())
        .collect();
    let mut collisions = 0usize;
    let mut max_sim: f32 = 0.0;
    for i in 0..root_vecs.len() {
        for j in (i + 1)..root_vecs.len() {
            let a = root_vecs[i];
            let b = root_vecs[j];
            if a.target_node_id == b.target_node_id || a.priority != b.priority {
                continue;
            }
            if let Ok(sim) = quantized_dot_slices(&a.values, a.scale, &b.values, b.scale) {
                if sim > max_sim {
                    max_sim = sim;
                }
                if sim > opts.collision_threshold {
                    collisions += 1;
                }
            }
        }
    }
    checks.push(DoctorCheck {
        name: "trigger_collisions",
        status: if collisions == 0 {
            CheckStatus::Pass
        } else {
            CheckStatus::Fail
        },
        detail: format!(
            "{collisions} colliding root pairs above {:.2} (max pairwise similarity {:.4})",
            opts.collision_threshold, max_sim
        ),
    });

    // 6. Dead-code optimization headroom.
    match optimize_bundle(bundle, &OptimizeConfig::default()) {
        Ok(opt) => {
            let reclaimable = raw.len().saturating_sub(opt.stats.bytes_after);
            if reclaimable == 0 {
                checks.push(DoctorCheck {
                    name: "dead_code_headroom",
                    status: CheckStatus::Pass,
                    detail: "0 reclaimable bytes (bundle is fully pruned)".to_string(),
                });
            } else {
                checks.push(DoctorCheck {
                    name: "dead_code_headroom",
                    status: CheckStatus::Warn,
                    detail: format!(
                        "{reclaimable} reclaimable bytes (dead_nodes={}, unused_shards={}, unused_tools={}, dup_vectors={}); run 'taut optimize'",
                        opt.stats.nodes_removed,
                        opt.stats.shards_removed,
                        opt.stats.tools_removed,
                        opt.stats.vectors_removed
                    ),
                });
            }
        }
        Err(err) => {
            checks.push(DoctorCheck {
                name: "dead_code_headroom",
                status: CheckStatus::Warn,
                detail: format!("could not evaluate optimization headroom: {err}"),
            });
        }
    }

    // 7. Reproducible build timestamp check.
    let ts = bundle.metadata().compiled_at_epoch_secs;
    checks.push(DoctorCheck {
        name: "reproducibility",
        status: if ts == 0 {
            CheckStatus::Pass
        } else {
            CheckStatus::Warn
        },
        detail: if ts == 0 {
            "deterministic reproducible build (compiled_at_epoch_secs=0)".to_string()
        } else {
            format!("non-zero compiled_at_epoch_secs={ts} (pass --reproducible when compiling)")
        },
    });

    // 8. Optional bundle size cap.
    if let Some(cap) = opts.max_bundle_bytes {
        checks.push(DoctorCheck {
            name: "bundle_size_cap",
            status: if raw.len() <= cap {
                CheckStatus::Pass
            } else {
                CheckStatus::Fail
            },
            detail: format!("{} bytes vs --max-bundle-bytes {cap}", raw.len()),
        });
    }

    // 9. Optional HMAC-SHA256 provenance signature.
    if let Some(res) = sig_check {
        match res {
            Ok(detail) => checks.push(DoctorCheck {
                name: "hmac_signature",
                status: CheckStatus::Pass,
                detail,
            }),
            Err(detail) => checks.push(DoctorCheck {
                name: "hmac_signature",
                status: CheckStatus::Fail,
                detail,
            }),
        }
    }

    let pass_count = checks
        .iter()
        .filter(|c| c.status == CheckStatus::Pass)
        .count();
    let warn_count = checks
        .iter()
        .filter(|c| c.status == CheckStatus::Warn)
        .count();
    let fail_count = checks
        .iter()
        .filter(|c| c.status == CheckStatus::Fail)
        .count();
    let healthy = fail_count == 0 && (!opts.strict || warn_count == 0);

    DoctorReport {
        healthy,
        strict: opts.strict,
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        bundle_bytes: raw.len(),
        file_crc32,
        idle_context_tokens: idle,
        routing_llm_tokens: routing,
        pass_count,
        warn_count,
        fail_count,
        checks,
    }
}

fn render_human(r: &DoctorReport) -> String {
    let mut out = String::new();
    let verdict = if r.healthy { "HEALTHY" } else { "UNHEALTHY" };
    let _ = writeln!(
        out,
        "TAUT DOCTOR: {verdict} ({} v{}, {} bytes, CRC32 0x{:08x})",
        r.bundle_name, r.bundle_version, r.bundle_bytes, r.file_crc32
    );
    let _ = writeln!(
        out,
        "Checks: {} passed, {} warnings, {} failed (strict={}) | Idle: {} tokens | Routing: {} LLM tokens",
        r.pass_count,
        r.warn_count,
        r.fail_count,
        r.strict,
        r.idle_context_tokens,
        r.routing_llm_tokens
    );
    for c in &r.checks {
        let _ = writeln!(
            out,
            "  [{}] {}: {}",
            c.status.as_str().to_ascii_uppercase(),
            c.name,
            c.detail
        );
    }
    out.trim_end().to_string()
}

fn render_json(r: &DoctorReport) -> String {
    let checks: Vec<String> = r
        .checks
        .iter()
        .map(|c| {
            format!(
                "{{\"name\":\"{}\",\"status\":\"{}\",\"detail\":\"{}\"}}",
                c.name,
                c.status.as_str(),
                escape_json(&c.detail)
            )
        })
        .collect();
    format!(
        "{{\"healthy\":{},\"strict\":{},\"bundle_name\":\"{}\",\"bundle_version\":\"{}\",\
         \"bundle_bytes\":{},\"file_crc32\":\"0x{:08x}\",\"idle_context_tokens\":{},\
         \"routing_llm_tokens\":{},\"pass_count\":{},\"warn_count\":{},\"fail_count\":{},\
         \"checks\":[{}]}}",
        r.healthy,
        r.strict,
        escape_json(&r.bundle_name),
        escape_json(&r.bundle_version),
        r.bundle_bytes,
        r.file_crc32,
        r.idle_context_tokens,
        r.routing_llm_tokens,
        r.pass_count,
        r.warn_count,
        r.fail_count,
        checks.join(",")
    )
}

fn parse_unit_f32(flag: &str, raw: &str) -> Result<f32, String> {
    let val: f32 = raw
        .parse()
        .map_err(|_| format!("invalid {flag} '{raw}': expected float in 0.0..=1.0"))?;
    if !val.is_finite() || !(0.0..=1.0).contains(&val) {
        return Err(format!(
            "invalid {flag} '{raw}': must be finite and within 0.0..=1.0"
        ));
    }
    Ok(val)
}

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use taut_compiler::{compile_sources, CompileOptions};

    #[test]
    fn doctor_passes_all_core_checks_on_clean_bundle_and_enforces_size_cap() {
        let billing = include_str!("../../../examples/multi-skill/billing_refund.taut.toml");
        let git = include_str!("../../../examples/multi-skill/git_release.taut.toml");
        let incident = include_str!("../../../examples/multi-skill/incident_triage.taut.toml");
        let artifact = compile_sources(
            &[billing, git, incident],
            &CompileOptions::new("ops-suite", "0.8.0"),
        )
        .expect("compile");

        let ok = run_doctor(
            &artifact.bundle,
            &artifact.bytes,
            DoctorOptions {
                strict: true,
                ..Default::default()
            },
            None,
        );
        assert!(ok.healthy);
        assert_eq!(ok.fail_count, 0);
        assert_eq!(ok.warn_count, 0);
        assert_eq!(ok.pass_count, 7);

        let too_big = run_doctor(
            &artifact.bundle,
            &artifact.bytes,
            DoctorOptions {
                max_bundle_bytes: Some(16),
                ..Default::default()
            },
            None,
        );
        assert!(!too_big.healthy);
        assert_eq!(too_big.fail_count, 1);
    }
}
