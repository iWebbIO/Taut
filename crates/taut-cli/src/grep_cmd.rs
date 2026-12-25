use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};

const GREP_USAGE: &str = "\
USAGE:
    taut grep <BUNDLE.taut> <PATTERN> [OPTIONS]

OPTIONS:
    -i, --ignore-case          Perform case-insensitive substring matching
    --json                     Emit deterministic JSON search results
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct GrepMatch {
    scope: &'static str,
    target_id: String,
    snippet: String,
}

#[derive(Debug, Clone)]
struct GrepReport {
    bundle_name: String,
    bundle_version: String,
    pattern: String,
    ignore_case: bool,
    matches: Vec<GrepMatch>,
}

/// Executes `taut grep <BUNDLE.taut> <PATTERN> [OPTIONS]`.
pub fn cmd_grep(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(GREP_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut pattern: Option<String> = None;
    let mut ignore_case = false;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "-i" | "--ignore-case" => ignore_case = true,
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut grep'"));
            }
            pos => {
                if bundle_path.is_none() {
                    bundle_path = Some(PathBuf::from(pos));
                } else if pattern.is_none() {
                    pattern = Some(pos.to_string());
                } else {
                    return Err(format!("unexpected extra argument '{pos}' for 'taut grep'"));
                }
            }
        }
    }

    let path = bundle_path.ok_or_else(|| "taut grep requires a <BUNDLE.taut> path".to_string())?;
    let pat = pattern.ok_or_else(|| "taut grep requires a <PATTERN> argument".to_string())?;
    if pat.is_empty() {
        return Err("taut grep pattern must not be empty".to_string());
    }

    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = run_grep(&bundle, &pat, ignore_case);
    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn contains_match(haystack: &str, needle: &str, ignore_case: bool) -> bool {
    if ignore_case {
        haystack
            .to_ascii_lowercase()
            .contains(&needle.to_ascii_lowercase())
    } else {
        haystack.contains(needle)
    }
}

fn run_grep(bundle: &TautBundle, pattern: &str, ignore_case: bool) -> GrepReport {
    let mut matches = Vec::new();

    for skill in &bundle.metadata().skill_names {
        if contains_match(skill, pattern, ignore_case) {
            matches.push(GrepMatch {
                scope: "skill",
                target_id: skill.clone(),
                snippet: skill.clone(),
            });
        }
    }

    for shard in bundle.shards().shards() {
        if contains_match(&shard.prompt, pattern, ignore_case) {
            matches.push(GrepMatch {
                scope: "shard",
                target_id: shard.shard_id.to_string(),
                snippet: shard.prompt.clone(),
            });
        }
    }

    for tool in bundle.tools().tools() {
        if contains_match(&tool.name, pattern, ignore_case) {
            matches.push(GrepMatch {
                scope: "tool_name",
                target_id: tool.tool_id.to_string(),
                snippet: tool.name.clone(),
            });
        }
        let schema = String::from_utf8_lossy(&tool.compact_schema);
        if contains_match(&schema, pattern, ignore_case) {
            matches.push(GrepMatch {
                scope: "tool_schema",
                target_id: tool.tool_id.to_string(),
                snippet: schema.into_owned(),
            });
        }
    }

    GrepReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        pattern: pattern.to_string(),
        ignore_case,
        matches,
    }
}

fn render_text(r: &GrepReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "taut grep: {} v{} | pattern='{}' | ignore_case={} | matches={} | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.pattern,
        r.ignore_case,
        r.matches.len(),
        IDLE_CONTEXT_TOKENS
    );
    for m in &r.matches {
        let _ = writeln!(out, "  - [{}:{}] {}", m.scope, m.target_id, m.snippet);
    }
    out.trim_end().to_string()
}

fn render_json(r: &GrepReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"pattern\":{},\"ignore_case\":{},\"match_count\":{},\"idle_context_tokens\":{},\"matches\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        json_str(&r.pattern),
        r.ignore_case,
        r.matches.len(),
        IDLE_CONTEXT_TOKENS
    );
    for (idx, m) in r.matches.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"scope\":{},\"target_id\":{},\"snippet\":{}}}",
            json_str(m.scope),
            json_str(&m.target_id),
            json_str(&m.snippet)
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
    fn contains_match_respects_ignore_case() {
        assert!(!contains_match("Refund", "refund", false));
        assert!(contains_match("Refund", "refund", true));
    }
}
