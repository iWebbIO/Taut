use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};

const SKILLS_USAGE: &str = "\
USAGE:
    taut skills <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --filter <SUBSTR>          Filter listed skills by case-insensitive substring
    --json                     Emit deterministic JSON skill inventory report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct SkillsReport {
    bundle_name: String,
    bundle_version: String,
    total_skills: usize,
    matched_skills: Vec<String>,
    node_count: usize,
    shard_count: usize,
    tool_count: usize,
    vector_count: usize,
    total_shard_tokens: u64,
    max_shard_tokens: u16,
}

/// Executes `taut skills <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_skills(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(SKILLS_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut filter: Option<String> = None;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--filter" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --filter".to_string())?;
                filter = Some(val.to_ascii_lowercase());
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut skills'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut skills'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path =
        bundle_path.ok_or_else(|| "taut skills requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_skills_report(&bundle, filter.as_deref());
    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn build_skills_report(bundle: &TautBundle, filter: Option<&str>) -> SkillsReport {
    let mut all_skills = bundle.metadata().skill_names.clone();
    all_skills.sort();
    let total_skills = all_skills.len();

    let matched_skills = match filter {
        Some(needle) => all_skills
            .into_iter()
            .filter(|s| s.to_ascii_lowercase().contains(needle))
            .collect(),
        None => all_skills,
    };

    let mut total_shard_tokens = 0u64;
    let mut max_shard_tokens = 0u16;
    for s in bundle.shards().shards() {
        total_shard_tokens += u64::from(s.token_count);
        if s.token_count > max_shard_tokens {
            max_shard_tokens = s.token_count;
        }
    }

    SkillsReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_skills,
        matched_skills,
        node_count: bundle.graph().nodes().len(),
        shard_count: bundle.shards().shards().len(),
        tool_count: bundle.tools().tools().len(),
        vector_count: bundle.vectors().entries().len(),
        total_shard_tokens,
        max_shard_tokens,
    }
}

fn render_text(r: &SkillsReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "taut skills: {} v{} | skills={}/{} | nodes={} | shards={} | tools={} | vectors={} | shard_tokens={} (max={}) | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.matched_skills.len(),
        r.total_skills,
        r.node_count,
        r.shard_count,
        r.tool_count,
        r.vector_count,
        r.total_shard_tokens,
        r.max_shard_tokens,
        IDLE_CONTEXT_TOKENS
    );
    for name in &r.matched_skills {
        let _ = writeln!(out, "  - {name}");
    }
    out.trim_end().to_string()
}

fn render_json(r: &SkillsReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"total_skills\":{},\"matched_count\":{},\"node_count\":{},\"shard_count\":{},\"tool_count\":{},\"vector_count\":{},\"total_shard_tokens\":{},\"max_shard_tokens\":{},\"idle_context_tokens\":{},\"skills\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.total_skills,
        r.matched_skills.len(),
        r.node_count,
        r.shard_count,
        r.tool_count,
        r.vector_count,
        r.total_shard_tokens,
        r.max_shard_tokens,
        IDLE_CONTEXT_TOKENS
    );
    for (idx, name) in r.matched_skills.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&json_str(name));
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
    fn json_str_escapes_backslashes() {
        assert_eq!(json_str("a\\b"), "\"a\\\\b\"");
    }
}
