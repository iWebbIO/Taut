use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use taut_compiler::{estimate_token_count, parse_manifest, validate_manifest, CompileConfig};
use taut_format::{IDLE_CONTEXT_TOKENS, MAX_SHARD_TOKENS, MAX_TOOLS_PER_NODE};
use taut_runtime::estimate_tokens;

const MIGRATE_USAGE: &str = "\
USAGE:
    taut migrate <SKILL.md> [OPTIONS]

OPTIONS:
    --tools <FILE.json>    Optional legacy MCP/JSON tool-schema dump to include in token audit
    --name <SKILL_NAME>    Override inferred skill name (default: frontmatter name or file stem)
    --version <VER>        Skill version string (default: 0.1.0)
    -o, --out <FILE>       Write budget-compliant .taut.toml migration skeleton to FILE
    --force                Overwrite output file if it already exists
    --json                 Emit machine-readable JSON migration analysis report
    -h, --help             Print help information";

#[derive(Debug, Clone)]
pub struct MigrationReport {
    pub skill_name: String,
    pub version: String,
    pub source_skill_path: String,
    pub source_tools_path: Option<String>,
    pub output_path: Option<String>,
    pub legacy_skill_tokens: usize,
    pub legacy_tool_tokens: usize,
    pub legacy_idle_tokens: usize,
    pub taut_idle_tokens: usize,
    pub idle_tokens_saved: usize,
    pub idle_reduction_pct: f64,
    pub estimated_active_shard_tokens: usize,
    pub extracted_tools: Vec<String>,
    pub scoped_tools: Vec<String>,
    pub advisories: Vec<String>,
    pub generated_manifest: String,
}

pub fn cmd_migrate(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(MIGRATE_USAGE.to_string());
    }

    let mut skill_path: Option<PathBuf> = None;
    let mut tools_path: Option<PathBuf> = None;
    let mut name_override: Option<String> = None;
    let mut version = "0.1.0".to_string();
    let mut out_path: Option<PathBuf> = None;
    let mut force = false;
    let mut json_mode = false;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--tools" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --tools".to_string())?;
                tools_path = Some(PathBuf::from(val));
            }
            "--name" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --name".to_string())?;
                name_override = Some(val.clone());
            }
            "--version" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --version".to_string())?;
                version = val.clone();
            }
            "-o" | "--out" | "--output" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --out".to_string())?;
                out_path = Some(PathBuf::from(val));
            }
            "--force" => {
                force = true;
            }
            "--json" => {
                json_mode = true;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut migrate'"));
            }
            positional => {
                if skill_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{positional}' for 'taut migrate'"
                    ));
                }
                skill_path = Some(PathBuf::from(positional));
            }
        }
        idx += 1;
    }

    let s_path = skill_path.ok_or_else(|| {
        "taut migrate requires a <SKILL.md> path. Run 'taut migrate --help'.".to_string()
    })?;
    let skill_md = fs::read_to_string(&s_path)
        .map_err(|err| format!("failed to read '{}': {err}", s_path.display()))?;

    let tools_json = match &tools_path {
        Some(tp) => Some(
            fs::read_to_string(tp)
                .map_err(|err| format!("failed to read tools '{}': {err}", tp.display()))?,
        ),
        None => None,
    };

    let mut report = analyze_and_scaffold(
        &s_path,
        &skill_md,
        tools_path.as_deref(),
        tools_json.as_deref(),
        name_override.as_deref(),
        &version,
    )?;

    if let Some(dest) = out_path {
        if dest.exists() && !force {
            return Err(format!(
                "refusing to overwrite existing file '{}' (pass --force to overwrite)",
                dest.display()
            ));
        }
        if let Some(parent) = dest.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|err| {
                    format!("failed to create directory '{}': {err}", parent.display())
                })?;
            }
        }
        fs::write(&dest, report.generated_manifest.as_bytes())
            .map_err(|err| format!("failed to write '{}': {err}", dest.display()))?;
        report.output_path = Some(dest.to_string_lossy().replace('\\', "/"));
    }

    if json_mode {
        Ok(render_json(&report))
    } else {
        Ok(render_human(&report))
    }
}

pub fn analyze_and_scaffold(
    skill_path: &Path,
    skill_md: &str,
    tools_path: Option<&Path>,
    tools_json: Option<&str>,
    name_override: Option<&str>,
    version: &str,
) -> Result<MigrationReport, String> {
    if version.is_empty() || version.chars().any(char::is_whitespace) {
        return Err("--version must be non-empty and contain no whitespace".to_string());
    }

    let (fm_name, fm_desc, body) = parse_frontmatter(skill_md);
    let first_heading = extract_first_heading(body);

    let raw_name = name_override
        .map(str::to_string)
        .or(fm_name)
        .or_else(|| {
            skill_path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "migrated_skill".to_string());
    let skill_name = sanitize_identifier(&raw_name, "migrated_skill");

    let legacy_skill_tokens = estimate_tokens(skill_md);
    let legacy_tool_tokens = tools_json.map(estimate_tokens).unwrap_or(0);
    let legacy_idle_tokens = legacy_skill_tokens.saturating_add(legacy_tool_tokens);
    let taut_idle_tokens = IDLE_CONTEXT_TOKENS;
    let idle_tokens_saved = legacy_idle_tokens.saturating_sub(taut_idle_tokens);
    let idle_reduction_pct = if legacy_idle_tokens == 0 {
        0.0
    } else {
        (idle_tokens_saved as f64 / legacy_idle_tokens as f64) * 100.0
    };

    let extracted_tools = tools_json.map(extract_json_tool_names).unwrap_or_default();

    let mut advisories = Vec::new();
    if legacy_skill_tokens > MAX_SHARD_TOKENS as usize {
        advisories.push(format!(
            "legacy SKILL.md ({legacy_skill_tokens} tokens) exceeds the {MAX_SHARD_TOKENS}-token micro-prompt shard cap; split multi-step instructions across state nodes"
        ));
    }
    if extracted_tools.len() > MAX_TOOLS_PER_NODE {
        advisories.push(format!(
            "legacy tool dump defines {} tools (exceeds max {} tools/node); entry node scopes the first {} tools—split remaining tools into downstream nodes",
            extracted_tools.len(),
            MAX_TOOLS_PER_NODE,
            MAX_TOOLS_PER_NODE
        ));
    }

    let scoped_tools: Vec<String> = if extracted_tools.is_empty() {
        vec![format!("run_{skill_name}")]
    } else {
        extracted_tools
            .iter()
            .take(MAX_TOOLS_PER_NODE)
            .cloned()
            .collect()
    };

    let human_topic = skill_name.replace('_', " ");
    let raw_trigger = fm_desc
        .or(first_heading)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("run {human_topic} workflow and return concise result"));
    let trigger_phrase = compact_trigger(&raw_trigger);

    let shard_prompt = format!(
        "Handle {human_topic} requests using only the scoped tools bound to this node. Write compact structured status and summary registers, and immediately drop verbose raw tool outputs on state transition."
    );
    let shard_tokens = usize::from(estimate_token_count(&shard_prompt).clamp(30, MAX_SHARD_TOKENS));

    let mut manifest = String::new();
    let _ = writeln!(manifest, "[skill]");
    let _ = writeln!(manifest, "name = \"{}\"", escape_toml(&skill_name));
    let _ = writeln!(manifest, "version = \"{}\"", escape_toml(version));
    let _ = writeln!(manifest, "entry_node = \"execute_task\"");
    let _ = writeln!(manifest);
    let _ = writeln!(manifest, "[[triggers]]");
    let _ = writeln!(manifest, "phrase = \"{}\"", escape_toml(&trigger_phrase));
    let _ = writeln!(manifest, "target_node = \"execute_task\"");
    let _ = writeln!(manifest, "min_confidence = 0.55");
    let _ = writeln!(manifest, "priority = 10");
    let _ = writeln!(manifest);
    let _ = writeln!(manifest, "[[shards]]");
    let _ = writeln!(manifest, "id = \"execute_shard\"");
    let _ = writeln!(manifest, "tokens = {shard_tokens}");
    let _ = writeln!(manifest, "prompt = \"{}\"", escape_toml(&shard_prompt));

    for tool_name in &scoped_tools {
        let _ = writeln!(manifest);
        let _ = writeln!(manifest, "[[tools]]");
        let _ = writeln!(manifest, "name = \"{}\"", escape_toml(tool_name));
        let _ = writeln!(manifest, "side_effect = \"read_only\"");
        let _ = writeln!(
            manifest,
            "schema = '{{\"type\":\"object\",\"properties\":{{\"input\":{{\"type\":\"string\"}}}},\"required\":[\"input\"]}}'"
        );
    }

    let tools_list = scoped_tools
        .iter()
        .map(|t| format!("\"{}\"", escape_toml(t)))
        .collect::<Vec<_>>()
        .join(", ");

    let _ = writeln!(manifest);
    let _ = writeln!(manifest, "[[nodes]]");
    let _ = writeln!(manifest, "id = \"execute_task\"");
    let _ = writeln!(manifest, "shard = \"execute_shard\"");
    let _ = writeln!(manifest, "tools = [{tools_list}]");
    let _ = writeln!(manifest, "register_writes = [\"status\", \"summary\"]");
    let _ = writeln!(manifest, "max_retries = 1");
    let _ = writeln!(manifest, "min_confidence = 0.65");
    let _ = writeln!(manifest, "escape_action = \"escalate_to_llm\"");
    let _ = writeln!(manifest);
    let _ = writeln!(manifest, "[[nodes.transitions]]");
    let _ = writeln!(manifest, "priority = 1");
    let _ = writeln!(manifest, "condition = \"tool_success\"");
    let _ = writeln!(manifest, "target = \"terminal\"");

    // Self-verify generated skeleton against the compiler parser & strict validator.
    let parsed = parse_manifest(&manifest)
        .map_err(|err| format!("internal migration template parse error: {err}"))?;
    let report_check = validate_manifest(&parsed, &CompileConfig::default());
    if report_check.error_count() > 0 || report_check.warning_count() > 0 {
        return Err(format!(
            "internal migration template validation failed: {:?}",
            report_check.diagnostics
        ));
    }

    Ok(MigrationReport {
        skill_name,
        version: version.to_string(),
        source_skill_path: skill_path.to_string_lossy().replace('\\', "/"),
        source_tools_path: tools_path.map(|p| p.to_string_lossy().replace('\\', "/")),
        output_path: None,
        legacy_skill_tokens,
        legacy_tool_tokens,
        legacy_idle_tokens,
        taut_idle_tokens,
        idle_tokens_saved,
        idle_reduction_pct,
        estimated_active_shard_tokens: shard_tokens,
        extracted_tools,
        scoped_tools,
        advisories,
        generated_manifest: manifest,
    })
}

fn parse_frontmatter(md: &str) -> (Option<String>, Option<String>, &str) {
    let trimmed = md.trim_start_matches('\u{feff}');
    if !trimmed.starts_with("---") {
        return (None, None, md);
    }
    let Some(rest) = trimmed.strip_prefix("---") else {
        return (None, None, md);
    };
    let rest = rest
        .strip_prefix("\r\n")
        .or_else(|| rest.strip_prefix('\n'))
        .unwrap_or(rest);
    let mut name = None;
    let mut description = None;
    let mut offset = 0usize;

    for line in rest.split_inclusive('\n') {
        let stripped = line.trim();
        offset += line.len();
        if stripped == "---" {
            return (name, description, &rest[offset..]);
        }
        if let Some((k, v)) = stripped.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().trim_matches('"').trim_matches('\'').to_string();
            if val.is_empty() {
                continue;
            }
            if key == "name" && name.is_none() {
                name = Some(val);
            } else if key == "description" && description.is_none() {
                description = Some(val);
            }
        }
    }

    (None, None, md)
}

fn extract_first_heading(body: &str) -> Option<String> {
    for line in body.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix('#') {
            let title = rest.trim_start_matches('#').trim();
            if !title.is_empty() {
                return Some(title.to_string());
            }
        }
    }
    None
}

fn extract_json_tool_names(json_text: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut names = Vec::new();
    let bytes = json_text.as_bytes();
    let needle = b"\"name\"";
    let mut pos = 0;

    while pos + needle.len() < bytes.len() {
        if &bytes[pos..pos + needle.len()] == needle {
            let mut cur = pos + needle.len();
            while cur < bytes.len() && bytes[cur].is_ascii_whitespace() {
                cur += 1;
            }
            if cur < bytes.len() && bytes[cur] == b':' {
                cur += 1;
                while cur < bytes.len() && bytes[cur].is_ascii_whitespace() {
                    cur += 1;
                }
                if cur < bytes.len() && bytes[cur] == b'"' {
                    cur += 1;
                    let start = cur;
                    while cur < bytes.len() && bytes[cur] != b'"' {
                        if bytes[cur] == b'\\' && cur + 1 < bytes.len() {
                            cur += 2;
                        } else {
                            cur += 1;
                        }
                    }
                    if cur < bytes.len() {
                        if let Ok(raw) = std::str::from_utf8(&bytes[start..cur]) {
                            let clean = sanitize_identifier(raw, "");
                            if !clean.is_empty() && seen.insert(clean.clone()) {
                                names.push(clean);
                            }
                        }
                    }
                    pos = cur + 1;
                    continue;
                }
            }
        }
        pos += 1;
    }

    names
}

fn sanitize_identifier(raw: &str, fallback: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if !out.is_empty() && !prev_sep {
            out.push('_');
            prev_sep = true;
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        fallback.to_string()
    } else if trimmed.as_bytes()[0].is_ascii_digit() {
        format!("skill_{trimmed}")
    } else {
        trimmed
    }
}

fn compact_trigger(raw: &str) -> String {
    let words: Vec<&str> = raw.split_whitespace().take(18).collect();
    if words.is_empty() {
        "execute migrated skill workflow".to_string()
    } else {
        words.join(" ")
    }
}

fn render_human(report: &MigrationReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "TAUT MIGRATE ANALYSIS: {} v{}",
        report.skill_name, report.version
    );
    let _ = writeln!(out, "Source SKILL.md: {}", report.source_skill_path);
    if let Some(ref tp) = report.source_tools_path {
        let _ = writeln!(out, "Source tools JSON: {tp}");
    }
    if let Some(ref dest) = report.output_path {
        let _ = writeln!(out, "Scaffold written: {dest}");
    }
    let _ = writeln!(
        out,
        "Legacy idle footprint: {} tokens (SKILL.md: {} + tools: {}) -> Taut idle: {} tokens (saved {} tokens, {:.1}%)",
        report.legacy_idle_tokens,
        report.legacy_skill_tokens,
        report.legacy_tool_tokens,
        report.taut_idle_tokens,
        report.idle_tokens_saved,
        report.idle_reduction_pct
    );
    let _ = writeln!(
        out,
        "Active entry shard budget: {} tokens | Extracted tools: {} | Scoped in entry node: {}",
        report.estimated_active_shard_tokens,
        report.extracted_tools.len(),
        report.scoped_tools.join(", ")
    );
    if !report.advisories.is_empty() {
        let _ = writeln!(out, "Migration Advisories ({}):", report.advisories.len());
        for adv in &report.advisories {
            let _ = writeln!(out, "  - {adv}");
        }
    }
    out.trim_end().to_string()
}

fn render_json(report: &MigrationReport) -> String {
    let tools_src = match &report.source_tools_path {
        Some(p) => format!("\"{}\"", escape_json(p)),
        None => "null".to_string(),
    };
    let out_file = match &report.output_path {
        Some(p) => format!("\"{}\"", escape_json(p)),
        None => "null".to_string(),
    };

    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"skill_name\":\"{}\",\"version\":\"{}\",\"source_skill\":\"{}\",\
         \"source_tools\":{},\"output\":{},\"legacy_skill_tokens\":{},\
         \"legacy_tool_tokens\":{},\"legacy_idle_tokens\":{},\"taut_idle_tokens\":{},\
         \"idle_tokens_saved\":{},\"idle_reduction_pct\":{:.2},\
         \"estimated_active_shard_tokens\":{},\"extracted_tools\":[",
        escape_json(&report.skill_name),
        escape_json(&report.version),
        escape_json(&report.source_skill_path),
        tools_src,
        out_file,
        report.legacy_skill_tokens,
        report.legacy_tool_tokens,
        report.legacy_idle_tokens,
        report.taut_idle_tokens,
        report.idle_tokens_saved,
        report.idle_reduction_pct,
        report.estimated_active_shard_tokens,
    );
    for (idx, tool) in report.extracted_tools.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "\"{}\"", escape_json(tool));
    }
    out.push_str("],\"scoped_tools\":[");
    for (idx, tool) in report.scoped_tools.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "\"{}\"", escape_json(tool));
    }
    out.push_str("],\"advisories\":[");
    for (idx, adv) in report.advisories.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "\"{}\"", escape_json(adv));
    }
    out.push_str("]}");
    out
}

fn escape_toml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn escape_json(s: &str) -> String {
    let mut escaped = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(escaped, "\\u{:04x}", c as u32);
            }
            c => escaped.push(c),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_frontmatter_extracts_tools_and_generates_strict_valid_manifest() {
        let skill_md = "\
---
name: Incident Responder
description: Investigate production cluster outages and summarize root cause
---

# Incident Responder

Follow this extensive runbook whenever alerts fire across staging or production clusters.
Verify pod logs, inspect database replication lag, check recent deploys, and capture a
compact root cause summary without dumping verbose JSON payloads into chat history.
";
        let tools_json = r#"[
            {"name": "fetch_cluster_logs", "description": "Read pod logs"},
            {"name": "check_db_lag", "description": "Check replication lag"},
            {"name": "list_recent_deploys", "description": "List recent releases"},
            {"name": "page_oncall", "description": "Notify oncall engineer"}
        ]"#;

        let report = analyze_and_scaffold(
            Path::new("SKILL.md"),
            skill_md,
            Some(Path::new("tools.json")),
            Some(tools_json),
            None,
            "0.2.0",
        )
        .expect("migrate analysis should succeed");

        assert_eq!(report.skill_name, "incident_responder");
        assert_eq!(report.taut_idle_tokens, 0);
        assert!(report.legacy_idle_tokens > 0);
        assert_eq!(report.idle_tokens_saved, report.legacy_idle_tokens);
        assert_eq!(report.extracted_tools.len(), 4);
        assert_eq!(report.scoped_tools.len(), 3);
        assert!(report
            .advisories
            .iter()
            .any(|a| a.contains("exceeds max 3 tools/node")));

        let parsed = parse_manifest(&report.generated_manifest).expect("manifest parses");
        let check = validate_manifest(&parsed, &CompileConfig::default());
        assert_eq!(check.error_count(), 0);
        assert_eq!(check.warning_count(), 0);
    }

    #[test]
    fn handles_plain_markdown_without_frontmatter_or_tools() {
        let skill_md = "# Release Checklist\n\nVerify changelog and tag release.\n";
        let report = analyze_and_scaffold(
            Path::new("release-checklist.md"),
            skill_md,
            None,
            None,
            None,
            "0.1.0",
        )
        .expect("plain markdown should migrate");

        assert_eq!(report.skill_name, "release_checklist");
        assert_eq!(report.scoped_tools, vec!["run_release_checklist"]);
        assert_eq!(report.taut_idle_tokens, 0);
    }
}
