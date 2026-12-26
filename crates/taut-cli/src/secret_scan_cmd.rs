use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};

const SECRET_SCAN_USAGE: &str = "\
USAGE:
    taut secret-scan <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --json                     Emit deterministic JSON secret scan report
    -h, --help                 Print help information";

#[derive(Debug, Clone, PartialEq, Eq)]
struct SecretFinding {
    rule: &'static str,
    location: String,
}

#[derive(Debug, Clone)]
struct SecretScanReport {
    bundle_name: String,
    bundle_version: String,
    scanned_shards: usize,
    scanned_tools: usize,
    findings: Vec<SecretFinding>,
    passed: bool,
}

/// Executes `taut secret-scan <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_secret_scan(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(SECRET_SCAN_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut secret-scan'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut secret-scan'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
    }

    let path =
        bundle_path.ok_or_else(|| "taut secret-scan requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = scan_bundle(&bundle);
    let rendered = if json {
        render_json(&report)
    } else {
        render_text(&report)
    };

    if report.passed {
        Ok(rendered)
    } else {
        Err(rendered)
    }
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')
}

fn has_prefixed_token(haystack: &str, prefix: &str, min_tail_len: usize) -> bool {
    let bytes = haystack.as_bytes();
    let pbytes = prefix.as_bytes();
    if bytes.len() < pbytes.len() + min_tail_len {
        return false;
    }
    for i in 0..=(bytes.len() - pbytes.len()) {
        if &bytes[i..i + pbytes.len()] == pbytes {
            let mut tail = 0usize;
            for &b in &bytes[i + pbytes.len()..] {
                if is_token_char(b) {
                    tail += 1;
                    if tail >= min_tail_len {
                        return true;
                    }
                } else {
                    break;
                }
            }
        }
    }
    false
}

fn has_aws_key(haystack: &str) -> bool {
    let prefix = concat!("AK", "IA");
    let bytes = haystack.as_bytes();
    let pbytes = prefix.as_bytes();
    if bytes.len() < 20 {
        return false;
    }
    for i in 0..=(bytes.len() - 20) {
        if &bytes[i..i + 4] == pbytes
            && bytes[i + 4..i + 20]
                .iter()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            return true;
        }
    }
    false
}

fn has_bearer_token(haystack: &str) -> bool {
    let lower = haystack.to_ascii_lowercase();
    has_prefixed_token(&lower, "bearer ", 20)
}

fn scan_text(text: &str, location: &str, out: &mut Vec<SecretFinding>) {
    let gh_prefixes = [
        concat!("gh", "p_"),
        concat!("gh", "o_"),
        concat!("gh", "u_"),
        concat!("github_", "pat_"),
    ];
    if gh_prefixes
        .iter()
        .any(|prefix| has_prefixed_token(text, prefix, 16))
    {
        out.push(SecretFinding {
            rule: "github_token",
            location: location.to_string(),
        });
    }

    let pem_marker = concat!("-----BEGIN ", "PRIVATE KEY-----");
    let rsa_marker = concat!("-----BEGIN RSA ", "PRIVATE KEY-----");
    if text.contains(pem_marker) || text.contains(rsa_marker) {
        out.push(SecretFinding {
            rule: "private_key_pem",
            location: location.to_string(),
        });
    }

    if has_aws_key(text) {
        out.push(SecretFinding {
            rule: "aws_access_key",
            location: location.to_string(),
        });
    }

    if has_bearer_token(text) {
        out.push(SecretFinding {
            rule: "bearer_token",
            location: location.to_string(),
        });
    }

    if has_prefixed_token(text, concat!("s", "k-"), 20) {
        out.push(SecretFinding {
            rule: "generic_api_key",
            location: location.to_string(),
        });
    }
}

fn scan_bundle(bundle: &TautBundle) -> SecretScanReport {
    let mut findings = Vec::new();
    let meta = bundle.metadata();
    scan_text(&meta.bundle_name, "metadata.bundle_name", &mut findings);
    scan_text(
        &meta.bundle_version,
        "metadata.bundle_version",
        &mut findings,
    );
    for (idx, skill) in meta.skill_names.iter().enumerate() {
        scan_text(
            skill,
            &format!("metadata.skill_names[{idx}]"),
            &mut findings,
        );
    }

    for shard in bundle.shards().shards() {
        let loc = format!("shard_{}", shard.shard_id);
        scan_text(&shard.prompt, &loc, &mut findings);
    }

    for tool in bundle.tools().tools() {
        let name_loc = format!("tool_{}.name", tool.tool_id);
        let schema_loc = format!("tool_{}.compact_schema", tool.tool_id);
        scan_text(&tool.name, &name_loc, &mut findings);
        let schema_text = String::from_utf8_lossy(&tool.compact_schema);
        scan_text(&schema_text, &schema_loc, &mut findings);
    }

    let passed = findings.is_empty();
    SecretScanReport {
        bundle_name: meta.bundle_name.clone(),
        bundle_version: meta.bundle_version.clone(),
        scanned_shards: bundle.shards().shards().len(),
        scanned_tools: bundle.tools().tools().len(),
        findings,
        passed,
    }
}

fn render_text(r: &SecretScanReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "CLEAN" } else { "LEAK_DETECTED" };
    let _ = writeln!(
        out,
        "taut secret-scan: {} v{} | shards={} | tools={} | findings={} | idle_tokens={} | verdict={}",
        r.bundle_name,
        r.bundle_version,
        r.scanned_shards,
        r.scanned_tools,
        r.findings.len(),
        IDLE_CONTEXT_TOKENS,
        verdict
    );
    for f in &r.findings {
        let _ = writeln!(out, "  [LEAK] rule={} location={}", f.rule, f.location);
    }
    out.trim_end().to_string()
}

fn render_json(r: &SecretScanReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"scanned_shards\":{},\"scanned_tools\":{},\"finding_count\":{},\"idle_context_tokens\":{},\"passed\":{},\"findings\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.scanned_shards,
        r.scanned_tools,
        r.findings.len(),
        IDLE_CONTEXT_TOKENS,
        r.passed
    );
    for (idx, f) in r.findings.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"rule\":{},\"location\":{}}}",
            json_str(f.rule),
            json_str(&f.location)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_text_detects_synthetic_credentials_without_false_positives() {
        let mut clean = Vec::new();
        scan_text(
            "Check billing status and refund eligibility.",
            "shard_1",
            &mut clean,
        );
        assert!(clean.is_empty());

        let synthetic_bearer = format!("Authorization: Bearer {}", "a".repeat(24));
        let mut hits = Vec::new();
        scan_text(&synthetic_bearer, "shard_2", &mut hits);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].rule, "bearer_token");
    }
}
