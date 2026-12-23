use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};

const SHARD_AUDIT_USAGE: &str = "\
USAGE:
    taut shard-audit <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --max-dup-ratio <FLOAT>    Maximum pairwise Jaccard word overlap before flagging (default: 0.75)
    --max-shard-tokens <N>     Maximum allowed token_count per shard (default: 80)
    --strict                   Exit non-zero if any audit finding is reported
    --json                     Emit deterministic JSON shard efficiency report
    -h, --help                 Print help information";

const BOILERPLATE_PHRASES: &[&str] = &[
    "you are a helpful",
    "please make sure to",
    "as an ai",
    "always remember to",
    "feel free to",
    "in order to",
    "be sure to",
];

#[derive(Debug, Clone)]
struct ShardFinding {
    code: String,
    shard_id: u32,
    message: String,
    recommendation: String,
}

#[derive(Debug, Clone)]
struct ShardAuditReport {
    bundle_name: String,
    bundle_version: String,
    shard_count: usize,
    total_shard_tokens: usize,
    max_observed_tokens: u16,
    max_observed_dup_ratio: f64,
    estimated_reducible_tokens: usize,
    strict: bool,
    passed: bool,
    findings: Vec<ShardFinding>,
}

/// Executes `taut shard-audit <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_shard_audit(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(SHARD_AUDIT_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut max_dup_ratio: f64 = 0.75;
    let mut max_shard_tokens: u16 = 80;
    let mut strict = false;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--max-dup-ratio" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-dup-ratio".to_string())?;
                max_dup_ratio = val
                    .parse::<f64>()
                    .map_err(|_| format!("invalid --max-dup-ratio '{val}'"))?;
                if !(0.0..=1.0).contains(&max_dup_ratio) {
                    return Err("--max-dup-ratio must be in [0.0, 1.0]".to_string());
                }
            }
            "--max-shard-tokens" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-shard-tokens".to_string())?;
                max_shard_tokens = val
                    .parse::<u16>()
                    .map_err(|_| format!("invalid --max-shard-tokens '{val}'"))?;
                if max_shard_tokens == 0 {
                    return Err("--max-shard-tokens must be >= 1".to_string());
                }
            }
            "--strict" => strict = true,
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut shard-audit'"));
            }
            positional => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{positional}' for 'taut shard-audit'"
                    ));
                }
                bundle_path = Some(PathBuf::from(positional));
            }
        }
        i += 1;
    }

    let bpath = bundle_path
        .ok_or_else(|| "taut shard-audit requires a <BUNDLE.taut> file path".to_string())?;
    let raw = fs::read(&bpath)
        .map_err(|err| format!("failed to read bundle '{}': {err}", bpath.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", bpath.display()))?;

    let report = audit_shards(&bundle, max_dup_ratio, max_shard_tokens, strict);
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

fn tokenize_words(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| w.len() >= 2)
        .map(|w| w.to_ascii_lowercase())
        .collect()
}

fn jaccard(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let inter = a.intersection(b).count();
    let union = a.union(b).count();
    if union == 0 {
        0.0
    } else {
        inter as f64 / union as f64
    }
}

fn extract_placeholders(prompt: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = prompt;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        if let Some(end) = after.find("}}") {
            let name = after[..end].trim();
            if !name.is_empty() {
                out.push(name.to_string());
            }
            rest = &after[end + 2..];
        } else {
            break;
        }
    }
    out
}

fn audit_shards(
    bundle: &TautBundle,
    max_dup_ratio: f64,
    max_shard_tokens: u16,
    strict: bool,
) -> ShardAuditReport {
    let shards = bundle.shards().shards();
    let mut shard_readers: BTreeMap<u32, BTreeSet<String>> = BTreeMap::new();
    let mut referenced_shards: BTreeSet<u32> = BTreeSet::new();

    for node in bundle.graph().nodes() {
        referenced_shards.insert(node.shard_id);
        let entry = shard_readers.entry(node.shard_id).or_default();
        for reg in &node.register_reads {
            entry.insert(reg.clone());
        }
    }

    let mut findings: Vec<ShardFinding> = Vec::new();
    let mut total_shard_tokens = 0usize;
    let mut max_observed_tokens = 0u16;
    let mut estimated_reducible_tokens = 0usize;
    let mut word_sets: Vec<(u32, BTreeSet<String>)> = Vec::with_capacity(shards.len());

    for shard in shards {
        total_shard_tokens += shard.token_count as usize;
        max_observed_tokens = max_observed_tokens.max(shard.token_count);

        if !referenced_shards.contains(&shard.shard_id) {
            estimated_reducible_tokens += shard.token_count as usize;
            findings.push(ShardFinding {
                code: "SHARD_UNREFERENCED".to_string(),
                shard_id: shard.shard_id,
                message: format!(
                    "shard#{} ({} tokens) is not referenced by any graph node",
                    shard.shard_id, shard.token_count
                ),
                recommendation: "run `taut optimize` to prune unreferenced shards".to_string(),
            });
        }

        if shard.token_count > max_shard_tokens {
            let excess = (shard.token_count - max_shard_tokens) as usize;
            estimated_reducible_tokens += excess;
            findings.push(ShardFinding {
                code: "SHARD_OVERSIZED".to_string(),
                shard_id: shard.shard_id,
                message: format!(
                    "shard#{} has {} tokens (limit {})",
                    shard.shard_id, shard.token_count, max_shard_tokens
                ),
                recommendation: format!(
                    "trim shard#{} by at least {excess} tokens into terse imperative instructions",
                    shard.shard_id
                ),
            });
        }

        let lower = shard.prompt.to_ascii_lowercase();
        for &phrase in BOILERPLATE_PHRASES {
            if lower.contains(phrase) {
                let phrase_tokens = phrase.split_whitespace().count();
                estimated_reducible_tokens += phrase_tokens;
                findings.push(ShardFinding {
                    code: "SHARD_BOILERPLATE".to_string(),
                    shard_id: shard.shard_id,
                    message: format!("shard#{} contains filler phrase '{phrase}'", shard.shard_id),
                    recommendation: format!(
                        "remove '{phrase}' to save ~{phrase_tokens} active prompt tokens"
                    ),
                });
            }
        }

        let allowed_reads = shard_readers.get(&shard.shard_id);
        for placeholder in extract_placeholders(&shard.prompt) {
            let declared = allowed_reads
                .map(|set| set.contains(&placeholder))
                .unwrap_or(false);
            if !declared {
                findings.push(ShardFinding {
                    code: "SHARD_UNDECLARED_REGISTER".to_string(),
                    shard_id: shard.shard_id,
                    message: format!(
                        "shard#{} references '{{{{{placeholder}}}}}' not declared in node register_reads",
                        shard.shard_id
                    ),
                    recommendation: format!(
                        "declare '{placeholder}' in register_reads or remove the unused placeholder"
                    ),
                });
            }
        }

        word_sets.push((shard.shard_id, tokenize_words(&shard.prompt)));
    }

    let mut max_observed_dup_ratio = 0.0f64;
    for i in 0..word_sets.len() {
        for j in (i + 1)..word_sets.len() {
            let sim = jaccard(&word_sets[i].1, &word_sets[j].1);
            if sim > max_observed_dup_ratio {
                max_observed_dup_ratio = sim;
            }
            if sim > max_dup_ratio {
                findings.push(ShardFinding {
                    code: "SHARD_NEAR_DUPLICATE".to_string(),
                    shard_id: word_sets[i].0,
                    message: format!(
                        "shard#{} and shard#{} have {:.2} Jaccard overlap (limit {:.2})",
                        word_sets[i].0, word_sets[j].0, sim, max_dup_ratio
                    ),
                    recommendation: format!(
                        "consolidate shared wording or reuse shard#{} via `taut optimize`",
                        word_sets[i].0
                    ),
                });
            }
        }
    }

    let passed = if strict { findings.is_empty() } else { true };

    ShardAuditReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        shard_count: shards.len(),
        total_shard_tokens,
        max_observed_tokens,
        max_observed_dup_ratio,
        estimated_reducible_tokens,
        strict,
        passed,
        findings,
    }
}

fn render_text(r: &ShardAuditReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "taut shard-audit: {} v{} | shards={} | total_tokens={} | max_shard={} | max_dup={:.2} | reducible~={}tok | verdict={}",
        r.bundle_name,
        r.bundle_version,
        r.shard_count,
        r.total_shard_tokens,
        r.max_observed_tokens,
        r.max_observed_dup_ratio,
        r.estimated_reducible_tokens,
        verdict
    );
    if r.findings.is_empty() {
        out.push_str("  no shard efficiency issues detected");
    } else {
        for f in &r.findings {
            let _ = writeln!(
                out,
                "  [{}] shard#{}: {} -> {}",
                f.code, f.shard_id, f.message, f.recommendation
            );
        }
    }
    out.trim_end().to_string()
}

fn render_json(r: &ShardAuditReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"shard_count\":{},\"total_shard_tokens\":{},\"max_observed_tokens\":{},\"max_observed_dup_ratio\":{:.4},\"estimated_reducible_tokens\":{},\"idle_context_tokens\":{},\"strict\":{},\"passed\":{},\"findings\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.shard_count,
        r.total_shard_tokens,
        r.max_observed_tokens,
        r.max_observed_dup_ratio,
        r.estimated_reducible_tokens,
        IDLE_CONTEXT_TOKENS,
        r.strict,
        r.passed,
    );
    for (idx, f) in r.findings.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"code\":{},\"shard_id\":{},\"message\":{},\"recommendation\":{}}}",
            json_str(&f.code),
            f.shard_id,
            json_str(&f.message),
            json_str(&f.recommendation),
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
    fn extract_placeholders_finds_mustache_registers() {
        let found = extract_placeholders("Refund {{invoice_id}} for {{customer_id}}.");
        assert_eq!(found, vec!["invoice_id", "customer_id"]);
    }

    #[test]
    fn jaccard_detects_identical_and_disjoint_sets() {
        let a = tokenize_words("inspect database cluster logs");
        let b = tokenize_words("inspect database cluster logs");
        let c = tokenize_words("refund stripe billing invoice");
        assert!((jaccard(&a, &b) - 1.0).abs() < 1e-6);
        assert!(jaccard(&a, &c) < 0.01);
    }
}
