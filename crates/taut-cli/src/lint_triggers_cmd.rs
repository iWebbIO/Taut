use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_compiler::parse_manifest;

const LINT_TRIGGERS_USAGE: &str = "\
USAGE:
    taut lint-triggers <MANIFEST.taut.toml>... [OPTIONS]

OPTIONS:
    --min-triggers <N>         Minimum trigger exemplars required per skill (default: 2)
    --max-overlap <FLOAT>      Maximum cross-skill trigger vocabulary Jaccard overlap (default: 0.40)
    --strict                   Exit non-zero if any lint finding is reported
    --json                     Emit deterministic JSON trigger lint report
    -h, --help                 Print help information";

const STOP_WORDS: &[&str] = &[
    "the", "a", "an", "to", "for", "of", "in", "on", "is", "are", "please", "help", "me", "my",
    "i", "can", "you", "do", "it", "this", "that", "with", "and", "or", "be", "at", "by", "from",
];

#[derive(Debug, Clone)]
struct TriggerFinding {
    code: String,
    skill: String,
    message: String,
}

#[derive(Debug, Clone)]
struct TriggerLintReport {
    skills_checked: usize,
    total_triggers: usize,
    max_observed_overlap: f64,
    strict: bool,
    passed: bool,
    findings: Vec<TriggerFinding>,
}

/// Executes `taut lint-triggers <MANIFEST.taut.toml>... [OPTIONS]`.
pub fn cmd_lint_triggers(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(LINT_TRIGGERS_USAGE.to_string());
    }

    let mut manifests: Vec<PathBuf> = Vec::new();
    let mut min_triggers: usize = 2;
    let mut max_overlap: f64 = 0.40;
    let mut strict = false;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--min-triggers" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --min-triggers".to_string())?;
                min_triggers = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --min-triggers '{val}'"))?;
                if min_triggers == 0 {
                    return Err("--min-triggers must be >= 1".to_string());
                }
            }
            "--max-overlap" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-overlap".to_string())?;
                max_overlap = val
                    .parse::<f64>()
                    .map_err(|_| format!("invalid --max-overlap '{val}'"))?;
                if !(0.0..=1.0).contains(&max_overlap) {
                    return Err("--max-overlap must be in [0.0, 1.0]".to_string());
                }
            }
            "--strict" => strict = true,
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut lint-triggers'"));
            }
            pos => manifests.push(PathBuf::from(pos)),
        }
        i += 1;
    }

    if manifests.is_empty() {
        return Err(
            "taut lint-triggers requires at least one <MANIFEST.taut.toml> path".to_string(),
        );
    }

    let mut parsed = Vec::with_capacity(manifests.len());
    for path in &manifests {
        let raw = fs::read_to_string(path)
            .map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
        let manifest = parse_manifest(&raw)
            .map_err(|err| format!("failed to parse '{}': {err}", path.display()))?;
        parsed.push(manifest);
    }

    let report = lint_manifests(&parsed, min_triggers, max_overlap, strict);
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

fn is_stop_word(word: &str) -> bool {
    STOP_WORDS.contains(&word)
}

fn words_of(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
        .map(|w| w.to_ascii_lowercase())
        .collect()
}

fn content_vocab(triggers: &[String]) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    for t in triggers {
        for w in words_of(t) {
            if w.len() >= 2 && !is_stop_word(&w) {
                set.insert(w);
            }
        }
    }
    set
}

fn jaccard(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count();
    let union = a.union(b).count();
    if union == 0 {
        0.0
    } else {
        inter as f64 / union as f64
    }
}

fn lint_manifests(
    manifests: &[taut_compiler::SkillManifest],
    min_triggers: usize,
    max_overlap: f64,
    strict: bool,
) -> TriggerLintReport {
    let mut findings: Vec<TriggerFinding> = Vec::new();
    let mut total_triggers = 0usize;
    let mut skill_vocabs: Vec<(String, BTreeSet<String>)> = Vec::with_capacity(manifests.len());

    for m in manifests {
        total_triggers += m.triggers.len();
        if m.triggers.len() < min_triggers {
            findings.push(TriggerFinding {
                code: "TRIGGER_SPARSE".to_string(),
                skill: m.skill.name.clone(),
                message: format!(
                    "skill '{}' has {} trigger(s), below --min-triggers {}",
                    m.skill.name,
                    m.triggers.len(),
                    min_triggers
                ),
            });
        }

        let mut seen: BTreeSet<String> = BTreeSet::new();
        for tspec in &m.triggers {
            let trig = tspec.phrase.as_str();
            let norm = words_of(trig).join(" ");
            if !seen.insert(norm) {
                findings.push(TriggerFinding {
                    code: "TRIGGER_DUPLICATE".to_string(),
                    skill: m.skill.name.clone(),
                    message: format!(
                        "duplicate trigger exemplar '{trig}' in skill '{}'",
                        m.skill.name
                    ),
                });
            }

            let ws = words_of(trig);
            let content_count = ws
                .iter()
                .filter(|w| w.len() >= 2 && !is_stop_word(w))
                .count();
            let stop_ratio = if ws.is_empty() {
                1.0
            } else {
                (ws.len() - content_count) as f64 / ws.len() as f64
            };
            if content_count < 2 || stop_ratio > 0.60 {
                findings.push(TriggerFinding {
                    code: "TRIGGER_STOPWORD_HEAVY".to_string(),
                    skill: m.skill.name.clone(),
                    message: format!(
                        "trigger '{trig}' has only {content_count} distinctive token(s) ({:.0}% stop-word ratio)",
                        stop_ratio * 100.0
                    ),
                });
            }
        }

        skill_vocabs.push((
            m.skill.name.clone(),
            content_vocab(
                &m.triggers
                    .iter()
                    .map(|t| t.phrase.clone())
                    .collect::<Vec<_>>(),
            ),
        ));
    }

    let mut max_observed_overlap = 0.0f64;
    for i in 0..skill_vocabs.len() {
        for j in (i + 1)..skill_vocabs.len() {
            let sim = jaccard(&skill_vocabs[i].1, &skill_vocabs[j].1);
            if sim > max_observed_overlap {
                max_observed_overlap = sim;
            }
            if sim > max_overlap {
                findings.push(TriggerFinding {
                    code: "TRIGGER_CROSS_SKILL_COLLISION".to_string(),
                    skill: skill_vocabs[i].0.clone(),
                    message: format!(
                        "skills '{}' and '{}' share {:.2} trigger vocabulary overlap (limit {:.2})",
                        skill_vocabs[i].0, skill_vocabs[j].0, sim, max_overlap
                    ),
                });
            }
        }
    }

    let passed = if strict { findings.is_empty() } else { true };
    TriggerLintReport {
        skills_checked: manifests.len(),
        total_triggers,
        max_observed_overlap,
        strict,
        passed,
        findings,
    }
}

fn render_text(r: &TriggerLintReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "taut lint-triggers: skills={} | triggers={} | max_overlap={:.2} | findings={} | verdict={}",
        r.skills_checked,
        r.total_triggers,
        r.max_observed_overlap,
        r.findings.len(),
        verdict
    );
    if r.findings.is_empty() {
        out.push_str("  all manifest trigger sets passed quality and separation checks");
    } else {
        for f in &r.findings {
            let _ = writeln!(out, "  [{}] {}: {}", f.code, f.skill, f.message);
        }
    }
    out.trim_end().to_string()
}

fn render_json(r: &TriggerLintReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"skills_checked\":{},\"total_triggers\":{},\"max_observed_overlap\":{:.4},\"strict\":{},\"passed\":{},\"findings\":[",
        r.skills_checked, r.total_triggers, r.max_observed_overlap, r.strict, r.passed,
    );
    for (idx, f) in r.findings.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"code\":{},\"skill\":{},\"message\":{}}}",
            json_str(&f.code),
            json_str(&f.skill),
            json_str(&f.message),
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
    fn content_vocab_filters_stop_words() {
        let v = content_vocab(&[
            "please help me refund the stripe invoice".to_string(),
            "do it for billing".to_string(),
        ]);
        assert!(v.contains("refund"));
        assert!(v.contains("stripe"));
        assert!(v.contains("billing"));
        assert!(!v.contains("please"));
        assert!(!v.contains("the"));
    }
}
