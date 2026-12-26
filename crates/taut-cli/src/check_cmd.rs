use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_compiler::{
    merge_manifests, parse_manifest, validate_manifest, CompileConfig, DiagnosticSeverity,
    MergeError,
};
use taut_format::IDLE_CONTEXT_TOKENS;

const CHECK_USAGE: &str = "\
USAGE:
    taut check <MANIFEST>... [--strict] [--json] [--vector-dim <DIM>] [--collision-threshold <FLOAT>]

OPTIONS:
    --strict                       Treat validation warnings as errors (non-zero exit)
    --json                         Emit machine-readable JSON diagnostics for CI pipelines
    --vector-dim <DIM>             Vector dimension for trigger collision checks (default: 128)
    --collision-threshold <FLOAT>  Cosine threshold for trigger collision checks (default: 0.92)
    -h, --help                     Print help information";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckDiagnostic {
    pub severity: &'static str,
    pub code: String,
    pub file: String,
    pub line: usize,
    pub subject: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CheckReport {
    pub files_checked: usize,
    pub skills_checked: Vec<String>,
    pub strict: bool,
    pub vector_dim: u16,
    pub collision_threshold: f32,
    pub error_count: usize,
    pub warning_count: usize,
    pub passed: bool,
    pub diagnostics: Vec<CheckDiagnostic>,
}

pub fn cmd_check(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(CHECK_USAGE.to_string());
    }

    let mut strict = false;
    let mut json_mode = false;
    let mut config = CompileConfig::default();
    let mut paths: Vec<PathBuf> = Vec::new();

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--strict" => strict = true,
            "--json" => json_mode = true,
            "--vector-dim" => {
                idx += 1;
                let value = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --vector-dim".to_string())?;
                let dim: u16 = value
                    .parse()
                    .map_err(|_| format!("invalid --vector-dim '{value}' (expected u16)"))?;
                if dim == 0 {
                    return Err("--vector-dim must be greater than 0".to_string());
                }
                config.vector_dim = dim;
            }
            "--collision-threshold" => {
                idx += 1;
                let value = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --collision-threshold".to_string())?;
                let thresh: f32 = value.parse().map_err(|_| {
                    format!("invalid --collision-threshold '{value}' (expected f32)")
                })?;
                if !thresh.is_finite() || !(0.0..=1.0).contains(&thresh) {
                    return Err(
                        "--collision-threshold must be a finite float in 0.0..=1.0".to_string()
                    );
                }
                config.collision_threshold = thresh;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut check'"));
            }
            positional => paths.push(PathBuf::from(positional)),
        }
        idx += 1;
    }

    if paths.is_empty() {
        return Err(
            "taut check requires at least one <MANIFEST> path. Run 'taut check --help'."
                .to_string(),
        );
    }

    let mut sources: Vec<(String, String)> = Vec::with_capacity(paths.len());
    let mut io_diagnostics = Vec::new();
    for path in &paths {
        let label = path.display().to_string();
        match fs::read_to_string(path) {
            Ok(content) => sources.push((label, content)),
            Err(err) => io_diagnostics.push(CheckDiagnostic {
                severity: "error",
                code: "IoError".to_string(),
                file: label,
                line: 0,
                subject: "file".to_string(),
                message: format!("failed to read manifest: {err}"),
            }),
        }
    }

    let mut report = check_manifest_sources(&sources, config, strict);
    if !io_diagnostics.is_empty() {
        report.files_checked += io_diagnostics.len();
        report.error_count += io_diagnostics.len();
        report.passed = false;
        let mut combined = io_diagnostics;
        combined.extend(report.diagnostics);
        report.diagnostics = combined;
    }

    let rendered = if json_mode {
        render_json(&report)
    } else {
        render_human(&report)
    };

    if report.passed {
        Ok(rendered)
    } else {
        Err(rendered)
    }
}

pub fn check_manifest_sources(
    sources: &[(String, String)],
    config: CompileConfig,
    strict: bool,
) -> CheckReport {
    let mut diagnostics = Vec::new();
    let mut parsed_manifests = Vec::new();
    let mut skills_checked = Vec::new();
    let mut error_count = 0usize;
    let mut warning_count = 0usize;

    for (file, content) in sources {
        match parse_manifest(content) {
            Ok(manifest) => {
                skills_checked.push(manifest.skill.name.clone());
                let validation = validate_manifest(&manifest, &config);
                for diag in validation.diagnostics {
                    let sev = match diag.severity {
                        DiagnosticSeverity::Error => {
                            error_count += 1;
                            "error"
                        }
                        DiagnosticSeverity::Warning => {
                            warning_count += 1;
                            "warning"
                        }
                    };
                    diagnostics.push(CheckDiagnostic {
                        severity: sev,
                        code: format!("{:?}", diag.code),
                        file: file.clone(),
                        line: diag.line,
                        subject: diag.subject,
                        message: diag.message,
                    });
                }
                parsed_manifests.push(manifest);
            }
            Err(err) => {
                error_count += 1;
                diagnostics.push(CheckDiagnostic {
                    severity: "error",
                    code: "ParseError".to_string(),
                    file: file.clone(),
                    line: err.line,
                    subject: "manifest".to_string(),
                    message: err.message,
                });
            }
        }
    }

    // Run multi-skill merge & collision audit only when all manifests parsed and passed static errors.
    if error_count == 0 && !parsed_manifests.is_empty() {
        if let Err(merge_err) = merge_manifests(&parsed_manifests, &config) {
            error_count += 1;
            let code = match &merge_err {
                MergeError::TriggerCollisions(_) => "TriggerCollision",
                MergeError::DuplicateSkillName { .. } => "DuplicateSkillName",
                MergeError::MergedNodeExceedsToolLimit { .. } => "MergedNodeExceedsToolLimit",
                _ => "MergeError",
            };
            diagnostics.push(CheckDiagnostic {
                severity: "error",
                code: code.to_string(),
                file: "<merge>".to_string(),
                line: 0,
                subject: "multi-skill-merge".to_string(),
                message: merge_err.to_string(),
            });
        }
    }

    let passed = error_count == 0 && (!strict || warning_count == 0);

    CheckReport {
        files_checked: sources.len(),
        skills_checked,
        strict,
        vector_dim: config.vector_dim,
        collision_threshold: config.collision_threshold,
        error_count,
        warning_count,
        passed,
        diagnostics,
    }
}

fn render_human(r: &CheckReport) -> String {
    let mut out = String::new();
    let status = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "TAUT CHECK: {status} ({} file(s), {} skill(s), {} error(s), {} warning(s), strict={})",
        r.files_checked,
        r.skills_checked.len(),
        r.error_count,
        r.warning_count,
        r.strict
    );
    let _ = writeln!(
        out,
        "Config: vector_dim={}d, collision_threshold={:.2}, idle_context_tokens={}",
        r.vector_dim, r.collision_threshold, IDLE_CONTEXT_TOKENS
    );

    if r.diagnostics.is_empty() {
        let _ = writeln!(
            out,
            "Diagnostics: none (all static invariants and collision checks clean)"
        );
    } else {
        let _ = writeln!(out, "Diagnostics:");
        for d in &r.diagnostics {
            let loc = if d.line > 0 {
                format!("{}:{}", d.file, d.line)
            } else {
                d.file.clone()
            };
            let _ = writeln!(
                out,
                "  [{}] {} ({}) [{}]: {}",
                d.severity.to_ascii_uppercase(),
                d.code,
                loc,
                d.subject,
                d.message
            );
        }
    }

    out.trim_end().to_string()
}

fn render_json(r: &CheckReport) -> String {
    let skills = r
        .skills_checked
        .iter()
        .map(|s| format!("\"{}\"", escape_json(s)))
        .collect::<Vec<_>>()
        .join(",");

    let diags = r
        .diagnostics
        .iter()
        .map(|d| {
            format!(
                r#"{{"severity":"{}","code":"{}","file":"{}","line":{},"subject":"{}","message":"{}"}}"#,
                d.severity,
                escape_json(&d.code),
                escape_json(&d.file),
                d.line,
                escape_json(&d.subject),
                escape_json(&d.message)
            )
        })
        .collect::<Vec<_>>()
        .join(",");

    format!(
        r#"{{"passed":{},"strict":{},"files_checked":{},"skills_checked":[{}],"vector_dim":{},"collision_threshold":{:.2},"idle_context_tokens":{},"error_count":{},"warning_count":{},"diagnostics":[{}]}}"#,
        r.passed,
        r.strict,
        r.files_checked,
        skills,
        r.vector_dim,
        r.collision_threshold,
        IDLE_CONTEXT_TOKENS,
        r.error_count,
        r.warning_count,
        diags
    )
}

fn escape_json(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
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
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLEAN_SKILL: &str = r#"
[skill]
name = "lint_clean"
version = "0.1.0"
entry_node = "check"

[[shards]]
id = "s_check"
tokens = 36
prompt = "Inspect the target deployment health using the scoped status tool and extract only the required status register concisely without repeating raw logs or verbose JSON payloads back into context."

[[tools]]
name = "ops::status"
side_effect = "read_only"
schema = '{"type":"object"}'

[[nodes]]
id = "check"
shard = "s_check"
tools = ["ops::status"]
register_writes = ["status"]

max_retries = 1
min_confidence = 0.60
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "tool_success"
target = "terminal"

[[triggers]]
phrase = "check cluster deployment health and node status"
target_node = "check"
min_confidence = 0.55
priority = 10
"#;

    const WARN_SKILL: &str = r#"
[skill]
name = "lint_warn"
version = "0.1.0"
entry_node = "check"

[[shards]]
id = "s_check"
tokens = 36
prompt = "Inspect the target deployment health using the scoped status tool and extract only the required status register concisely without repeating raw logs or verbose JSON payloads back into context."

[[shards]]
id = "s_unused"
minimal_guard = true
prompt = "Unused guard shard."

[[tools]]
name = "ops::status"
side_effect = "read_only"
schema = '{"type":"object"}'

[[nodes]]
id = "check"
shard = "s_check"
tools = ["ops::status"]
register_writes = ["status"]

max_retries = 1
min_confidence = 0.60
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "tool_success"
target = "terminal"

[[triggers]]
phrase = "check cluster deployment health and node status"
target_node = "check"
min_confidence = 0.55
priority = 10
"#;

    #[test]
    fn clean_manifest_passes_check_and_renders_json() {
        let report = check_manifest_sources(
            &[("clean.taut.toml".to_string(), CLEAN_SKILL.to_string())],
            CompileConfig::default(),
            true,
        );
        assert!(report.passed);
        assert_eq!(report.error_count, 0);
        assert_eq!(report.warning_count, 0);
        let json = render_json(&report);
        assert!(json.contains(r#""passed":true"#));
        assert!(json.contains(r#""idle_context_tokens":0"#));
    }

    #[test]
    fn strict_mode_fails_on_warnings_while_default_passes() {
        let non_strict = check_manifest_sources(
            &[("warn.taut.toml".to_string(), WARN_SKILL.to_string())],
            CompileConfig::default(),
            false,
        );
        assert!(non_strict.passed);
        assert_eq!(non_strict.error_count, 0);
        assert!(non_strict.warning_count > 0);

        let strict = check_manifest_sources(
            &[("warn.taut.toml".to_string(), WARN_SKILL.to_string())],
            CompileConfig::default(),
            true,
        );
        assert!(!strict.passed);
        assert!(strict.warning_count > 0);
    }

    #[test]
    fn detects_cross_skill_trigger_collision() {
        let second = CLEAN_SKILL.replace("lint_clean", "lint_clone");
        let report = check_manifest_sources(
            &[
                ("a.taut.toml".to_string(), CLEAN_SKILL.to_string()),
                ("b.taut.toml".to_string(), second),
            ],
            CompileConfig::default(),
            false,
        );
        assert!(!report.passed);
        assert!(report.error_count >= 1);
        assert!(report
            .diagnostics
            .iter()
            .any(|d| d.code == "TriggerCollision"));
    }
}
