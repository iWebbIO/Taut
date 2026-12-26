use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};

use crate::sign_cmd::BundleSignature;

const COSIGN_USAGE: &str = "\
USAGE:
    taut cosign <BUNDLE.taut> --sig <FILE>... --keys <FILE> [OPTIONS]

OPTIONS:
    --sig <FILE>                 Detached .taut.sig file to verify (repeatable, required)
    --keys <FILE>                Keyring file: 'key_id = secret' or 'key_id<TAB>active|grace|revoked<TAB>secret'
    --threshold <N>              Minimum distinct valid keys required for quorum (default: 1)
    --allow-key-id <ID>          Restrict accepted key IDs to an explicit allowlist (repeatable)
    --require-distinct-signers   Require each counted signature to come from a distinct signer identity
    --reject-grace               Reject keys marked 'grace' (rotation window) instead of warning
    --json                       Emit deterministic JSON quorum verification report
    -h, --help                   Print help information";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyStatus {
    Active,
    Grace,
    Revoked,
}

impl KeyStatus {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Grace => "grace",
            Self::Revoked => "revoked",
        }
    }
}

#[derive(Debug, Clone)]
struct KeyEntry {
    status: KeyStatus,
    secret: Vec<u8>,
}

#[derive(Debug, Clone)]
struct SigCheckResult {
    sig_file: String,
    key_id: String,
    signer: String,
    key_status: String,
    valid: bool,
    counted: bool,
    reason: String,
}

#[derive(Debug, Clone)]
struct CosignReport {
    bundle_name: String,
    bundle_version: String,
    threshold: usize,
    total_signatures: usize,
    valid_signatures: usize,
    quorum_count: usize,
    passed: bool,
    warnings: Vec<String>,
    results: Vec<SigCheckResult>,
}

/// Executes `taut cosign <BUNDLE.taut> --sig <FILE>... --keys <FILE> [OPTIONS]`.
pub fn cmd_cosign(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(COSIGN_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut sig_paths: Vec<PathBuf> = Vec::new();
    let mut keys_path: Option<PathBuf> = None;
    let mut threshold: usize = 1;
    let mut allow_key_ids: BTreeSet<String> = BTreeSet::new();
    let mut require_distinct_signers = false;
    let mut reject_grace = false;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--sig" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --sig".to_string())?;
                sig_paths.push(PathBuf::from(val));
            }
            "--keys" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --keys".to_string())?;
                keys_path = Some(PathBuf::from(val));
            }
            "--threshold" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --threshold".to_string())?;
                threshold = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --threshold '{val}'"))?;
                if threshold == 0 {
                    return Err("--threshold must be >= 1".to_string());
                }
            }
            "--allow-key-id" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --allow-key-id".to_string())?;
                allow_key_ids.insert(val.clone());
            }
            "--require-distinct-signers" => require_distinct_signers = true,
            "--reject-grace" => reject_grace = true,
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut cosign'"));
            }
            positional => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{positional}' for 'taut cosign'"
                    ));
                }
                bundle_path = Some(PathBuf::from(positional));
            }
        }
        i += 1;
    }

    let bpath =
        bundle_path.ok_or_else(|| "taut cosign requires a <BUNDLE.taut> file path".to_string())?;
    if sig_paths.is_empty() {
        return Err("taut cosign requires at least one --sig <FILE>".to_string());
    }
    let kpath = keys_path.ok_or_else(|| "taut cosign requires --keys <FILE>".to_string())?;

    let raw_bundle = fs::read(&bpath)
        .map_err(|err| format!("failed to read bundle '{}': {err}", bpath.display()))?;
    let bundle = TautBundle::decode(&raw_bundle)
        .map_err(|err| format!("invalid bundle '{}': {err}", bpath.display()))?;

    let raw_keys = fs::read_to_string(&kpath)
        .map_err(|err| format!("failed to read keyring '{}': {err}", kpath.display()))?;
    let keyring = parse_keyring(&raw_keys)?;

    let mut counted_key_ids: BTreeSet<String> = BTreeSet::new();
    let mut counted_signers: BTreeSet<String> = BTreeSet::new();
    let mut valid_signatures = 0usize;
    let mut warnings: Vec<String> = Vec::new();
    let mut results: Vec<SigCheckResult> = Vec::with_capacity(sig_paths.len());

    for spath in &sig_paths {
        let sig_label = spath
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("signature.sig")
            .to_string();

        let sig_text = match fs::read_to_string(spath) {
            Ok(t) => t,
            Err(err) => {
                results.push(SigCheckResult {
                    sig_file: sig_label,
                    key_id: String::new(),
                    signer: String::new(),
                    key_status: "unknown".to_string(),
                    valid: false,
                    counted: false,
                    reason: format!("failed to read signature file: {err}"),
                });
                continue;
            }
        };

        let sig = match BundleSignature::parse_toml(&sig_text) {
            Ok(s) => s,
            Err(err) => {
                results.push(SigCheckResult {
                    sig_file: sig_label,
                    key_id: String::new(),
                    signer: String::new(),
                    key_status: "unknown".to_string(),
                    valid: false,
                    counted: false,
                    reason: format!("malformed signature envelope: {err}"),
                });
                continue;
            }
        };

        if !allow_key_ids.is_empty() && !allow_key_ids.contains(&sig.key_id) {
            results.push(SigCheckResult {
                sig_file: sig_label,
                key_id: sig.key_id,
                signer: sig.signer,
                key_status: "disallowed".to_string(),
                valid: false,
                counted: false,
                reason: "key_id not in --allow-key-id allowlist".to_string(),
            });
            continue;
        }

        let Some(kentry) = keyring.get(&sig.key_id) else {
            results.push(SigCheckResult {
                sig_file: sig_label,
                key_id: sig.key_id,
                signer: sig.signer,
                key_status: "missing".to_string(),
                valid: false,
                counted: false,
                reason: "key_id not found in keyring".to_string(),
            });
            continue;
        };

        if kentry.status == KeyStatus::Revoked {
            results.push(SigCheckResult {
                sig_file: sig_label,
                key_id: sig.key_id,
                signer: sig.signer,
                key_status: kentry.status.as_str().to_string(),
                valid: false,
                counted: false,
                reason: "key_id is revoked".to_string(),
            });
            continue;
        }

        if kentry.status == KeyStatus::Grace && reject_grace {
            results.push(SigCheckResult {
                sig_file: sig_label,
                key_id: sig.key_id,
                signer: sig.signer,
                key_status: kentry.status.as_str().to_string(),
                valid: false,
                counted: false,
                reason: "key_id is in grace rotation window and --reject-grace is set".to_string(),
            });
            continue;
        }

        if let Err(err) = sig.verify(&bundle, &raw_bundle, &kentry.secret) {
            results.push(SigCheckResult {
                sig_file: sig_label,
                key_id: sig.key_id,
                signer: sig.signer,
                key_status: kentry.status.as_str().to_string(),
                valid: false,
                counted: false,
                reason: err,
            });
            continue;
        }

        valid_signatures += 1;
        if kentry.status == KeyStatus::Grace {
            warnings.push(format!(
                "key_id '{}' (signer '{}') is in grace rotation window",
                sig.key_id, sig.signer
            ));
        }

        if counted_key_ids.contains(&sig.key_id) {
            results.push(SigCheckResult {
                sig_file: sig_label,
                key_id: sig.key_id,
                signer: sig.signer,
                key_status: kentry.status.as_str().to_string(),
                valid: true,
                counted: false,
                reason: "duplicate key_id already counted toward quorum".to_string(),
            });
            continue;
        }

        if require_distinct_signers && counted_signers.contains(&sig.signer) {
            results.push(SigCheckResult {
                sig_file: sig_label,
                key_id: sig.key_id,
                signer: sig.signer,
                key_status: kentry.status.as_str().to_string(),
                valid: true,
                counted: false,
                reason: "duplicate signer already counted under --require-distinct-signers"
                    .to_string(),
            });
            continue;
        }

        counted_key_ids.insert(sig.key_id.clone());
        counted_signers.insert(sig.signer.clone());
        results.push(SigCheckResult {
            sig_file: sig_label,
            key_id: sig.key_id,
            signer: sig.signer,
            key_status: kentry.status.as_str().to_string(),
            valid: true,
            counted: true,
            reason: "verified".to_string(),
        });
    }

    let quorum_count = counted_key_ids.len();
    let passed = quorum_count >= threshold;

    let report = CosignReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        threshold,
        total_signatures: sig_paths.len(),
        valid_signatures,
        quorum_count,
        passed,
        warnings,
        results,
    };

    let rendered = if json {
        render_json(&report)
    } else {
        render_text(&report)
    };

    if passed {
        Ok(rendered)
    } else {
        Err(rendered)
    }
}

fn parse_keyring(content: &str) -> Result<BTreeMap<String, KeyEntry>, String> {
    let mut map = BTreeMap::new();
    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        let (key_id, status, secret_str) = if trimmed.contains('\t') {
            let parts: Vec<&str> = trimmed.splitn(3, '\t').collect();
            if parts.len() != 3 {
                return Err(format!(
                    "keyring line {line_no}: expected 'key_id<TAB>status<TAB>secret'"
                ));
            }
            let status = match parts[1].trim().to_ascii_lowercase().as_str() {
                "active" => KeyStatus::Active,
                "grace" => KeyStatus::Grace,
                "revoked" => KeyStatus::Revoked,
                other => {
                    return Err(format!(
                        "keyring line {line_no}: invalid key status '{other}' (expected active, grace, or revoked)"
                    ));
                }
            };
            (parts[0].trim(), status, parts[2].trim())
        } else if let Some((k, v)) = trimmed.split_once('=') {
            (k.trim(), KeyStatus::Active, v.trim())
        } else {
            return Err(format!(
                "keyring line {line_no}: expected 'key_id = secret' or 'key_id<TAB>status<TAB>secret'"
            ));
        };

        if key_id.is_empty() {
            return Err(format!("keyring line {line_no}: key_id must not be empty"));
        }
        if secret_str.is_empty() && status != KeyStatus::Revoked {
            return Err(format!(
                "keyring line {line_no}: secret must not be empty for key '{key_id}'"
            ));
        }

        map.insert(
            key_id.to_string(),
            KeyEntry {
                status,
                secret: secret_str.as_bytes().to_vec(),
            },
        );
    }
    if map.is_empty() {
        return Err("keyring file contains no keys".to_string());
    }
    Ok(map)
}

fn render_text(r: &CosignReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "taut cosign: {} v{} | quorum={}/{} | valid={}/{} | verdict={}",
        r.bundle_name,
        r.bundle_version,
        r.quorum_count,
        r.threshold,
        r.valid_signatures,
        r.total_signatures,
        verdict
    );
    for res in &r.results {
        let tag = if res.counted {
            "COUNTED"
        } else if res.valid {
            "IGNORED"
        } else {
            "REJECTED"
        };
        let _ = writeln!(
            out,
            "  [{tag}] {} key_id='{}' signer='{}' status={} ({})",
            res.sig_file, res.key_id, res.signer, res.key_status, res.reason
        );
    }
    for w in &r.warnings {
        let _ = writeln!(out, "  warning: {w}");
    }
    out.trim_end().to_string()
}

fn render_json(r: &CosignReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"threshold\":{},\"total_signatures\":{},\"valid_signatures\":{},\"quorum_count\":{},\"passed\":{},\"idle_context_tokens\":{},\"warnings\":{},\"results\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.threshold,
        r.total_signatures,
        r.valid_signatures,
        r.quorum_count,
        r.passed,
        IDLE_CONTEXT_TOKENS,
        json_str_array(&r.warnings),
    );
    for (idx, res) in r.results.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"sig_file\":{},\"key_id\":{},\"signer\":{},\"key_status\":{},\"valid\":{},\"counted\":{},\"reason\":{}}}",
            json_str(&res.sig_file),
            json_str(&res.key_id),
            json_str(&res.signer),
            json_str(&res.key_status),
            res.valid,
            res.counted,
            json_str(&res.reason),
        );
    }
    out.push_str("]}");
    out
}

fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_str_array(items: &[String]) -> String {
    let mut out = String::from("[");
    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&json_str(item));
    }
    out.push(']');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_keyring_supports_active_grace_and_revoked() {
        let kr = parse_keyring(
            "# release keyring\n\
             key-a = alpha-secret\n\
             key-b\tgrace\tbeta-secret\n\
             key-c\trevoked\tgamma-secret\n",
        )
        .expect("parse keyring");
        assert_eq!(kr.len(), 3);
        assert_eq!(kr["key-a"].status, KeyStatus::Active);
        assert_eq!(kr["key-b"].status, KeyStatus::Grace);
        assert_eq!(kr["key-c"].status, KeyStatus::Revoked);
    }

    #[test]
    fn parse_keyring_rejects_invalid_status() {
        let err = parse_keyring("key-a\texpired\tsecret").expect_err("must fail");
        assert!(err.contains("invalid key status"));
    }
}
