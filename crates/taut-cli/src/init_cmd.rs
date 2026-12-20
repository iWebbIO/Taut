use std::fs;
use std::path::PathBuf;

use taut_compiler::{parse_manifest, validate_manifest, CompileConfig};

const INIT_USAGE: &str = "\
USAGE:
    taut init <SKILL_NAME> [--template <single|workflow>] [-o, --output <FILE>] [--version <VER>] [--trigger <PHRASE>] [--force]

OPTIONS:
    --template <KIND>    Starter template: single (default) or workflow (2-node register handoff)
    -o, --output <FILE>  Write generated .taut.toml to FILE instead of stdout
    --version <VER>      Skill version string (default: 0.1.0)
    --trigger <PHRASE>   Primary local-routing trigger phrase
    --force              Overwrite output file if it already exists
    -h, --help           Print help information";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScaffoldTemplate {
    Single,
    Workflow,
}

impl ScaffoldTemplate {
    fn parse(raw: &str) -> Result<Self, String> {
        match raw.to_ascii_lowercase().as_str() {
            "single" => Ok(Self::Single),
            "workflow" | "multi" => Ok(Self::Workflow),
            other => Err(format!(
                "unsupported template '{other}'. Expected 'single' or 'workflow'"
            )),
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::Single => "single",
            Self::Workflow => "workflow",
        }
    }
}

pub fn cmd_init(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(INIT_USAGE.to_string());
    }

    let mut skill_name: Option<String> = None;
    let mut template = ScaffoldTemplate::Single;
    let mut output_path: Option<PathBuf> = None;
    let mut version = "0.1.0".to_string();
    let mut trigger_phrase: Option<String> = None;
    let mut force = false;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--template" | "-t" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --template".to_string())?;
                template = ScaffoldTemplate::parse(val)?;
            }
            "-o" | "--output" | "--out" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --output".to_string())?;
                output_path = Some(PathBuf::from(val));
            }
            "--version" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --version".to_string())?;
                version = val.clone();
            }
            "--trigger" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --trigger".to_string())?;
                trigger_phrase = Some(val.clone());
            }
            "--force" => {
                force = true;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut init'"));
            }
            positional => {
                if skill_name.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{positional}' for 'taut init'"
                    ));
                }
                skill_name = Some(positional.to_string());
            }
        }
        idx += 1;
    }

    let name = skill_name
        .ok_or_else(|| "taut init requires a <SKILL_NAME>. Run 'taut init --help'.".to_string())?;
    let manifest = scaffold_manifest(&name, &version, template, trigger_phrase.as_deref())?;

    if let Some(dest) = output_path {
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
        fs::write(&dest, manifest.as_bytes())
            .map_err(|err| format!("failed to write '{}': {err}", dest.display()))?;
        Ok(format!(
            "scaffolded {} skill manifest '{}' ({} bytes) at {}",
            template.as_str(),
            name,
            manifest.len(),
            dest.display()
        ))
    } else {
        Ok(manifest)
    }
}

pub fn scaffold_manifest(
    skill_name: &str,
    version: &str,
    template: ScaffoldTemplate,
    trigger_phrase: Option<&str>,
) -> Result<String, String> {
    validate_skill_name(skill_name)?;
    if version.is_empty() || version.chars().any(char::is_whitespace) {
        return Err("skill --version must be non-empty and contain no whitespace".to_string());
    }

    let human_topic = skill_name.replace(['_', '-'], " ");
    let trigger = match trigger_phrase {
        Some(p) if !p.trim().is_empty() => p.trim().to_string(),
        Some(_) => return Err("--trigger phrase must not be empty".to_string()),
        None => format!("run {human_topic} workflow and inspect live status"),
    };
    let escaped_trigger = escape_toml_string(&trigger);
    let tool_prefix = skill_name.replace('-', "_");

    let content = match template {
        ScaffoldTemplate::Single => format!(
            r#"[skill]
name = "{skill_name}"
version = "{version}"
entry_node = "execute_task"

[[triggers]]
phrase = "{escaped_trigger}"
target_node = "execute_task"
min_confidence = 0.55
priority = 10

[[shards]]
id = "execute_shard"
tokens = 36
prompt = "Execute the scoped read tool for {human_topic}, extract only the summary and status registers, and discard verbose raw tool payloads immediately upon completion."

[[tools]]
name = "fetch_{tool_prefix}"
side_effect = "read_only"
schema = '{{"type":"object","properties":{{"target":{{"type":"string"}}}},"required":["target"]}}'

[[nodes]]
id = "execute_task"
shard = "execute_shard"
tools = ["fetch_{tool_prefix}"]
register_writes = ["status", "summary"]
max_retries = 1
min_confidence = 0.65
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "tool_success"
target = "terminal"
"#
        ),
        ScaffoldTemplate::Workflow => format!(
            r#"[skill]
name = "{skill_name}"
version = "{version}"
entry_node = "fetch_context"

[[triggers]]
phrase = "{escaped_trigger}"
target_node = "fetch_context"
min_confidence = 0.55
priority = 10

[[shards]]
id = "fetch_shard"
tokens = 36
prompt = "Call fetch_{tool_prefix} to inspect live state for {human_topic}. Write only compact status and item_id registers and drop raw intermediate payloads on transition."

[[shards]]
id = "summarize_shard"
tokens = 34
prompt = "Summarize the {human_topic} outcome concisely for the operator using only the declared status and item_id registers without repeating raw tool outputs."

[[tools]]
name = "fetch_{tool_prefix}"
side_effect = "read_only"
schema = '{{"type":"object","properties":{{"target":{{"type":"string"}}}},"required":["target"]}}'

[[nodes]]
id = "fetch_context"
shard = "fetch_shard"
tools = ["fetch_{tool_prefix}"]
register_writes = ["item_id", "status"]
max_retries = 1
min_confidence = 0.65
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "tool_success"
target = "node:summarize_result"

[[nodes]]
id = "summarize_result"
shard = "summarize_shard"
tools = []
register_reads = ["item_id", "status"]
max_retries = 0
min_confidence = 0.65
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#
        ),
    };

    // Self-verify the scaffolded manifest so generated templates are always strict-clean.
    let parsed =
        parse_manifest(&content).map_err(|err| format!("internal scaffold parse error: {err}"))?;
    let report = validate_manifest(&parsed, &CompileConfig::default());
    if !report.diagnostics.is_empty() {
        return Err(format!(
            "internal scaffold validation error: {} diagnostic(s)",
            report.diagnostics.len()
        ));
    }

    Ok(content)
}

fn validate_skill_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("skill name must not be empty".to_string());
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(format!(
            "invalid skill name '{name}': use ASCII letters, digits, '_' or '-'"
        ));
    }
    Ok(())
}

fn escape_toml_string(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace(['\n', '\r'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_and_workflow_templates_pass_strict_validation() {
        for tmpl in [ScaffoldTemplate::Single, ScaffoldTemplate::Workflow] {
            let src = scaffold_manifest("deploy_check", "0.2.0", tmpl, None)
                .expect("scaffold should succeed");
            let parsed = parse_manifest(&src).expect("parse");
            let report = validate_manifest(&parsed, &CompileConfig::default());
            assert!(
                report.diagnostics.is_empty(),
                "expected 0 diagnostics for {:?}, got {:?}",
                tmpl,
                report.diagnostics
            );
        }
    }

    #[test]
    fn rejects_invalid_skill_names() {
        let err = scaffold_manifest("bad name!", "0.1.0", ScaffoldTemplate::Single, None)
            .expect_err("invalid skill name must fail");
        assert!(err.contains("invalid skill name"));
    }
}
