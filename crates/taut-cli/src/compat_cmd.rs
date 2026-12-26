use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{SideEffectClass, TautBundle, ToolRecord, IDLE_CONTEXT_TOKENS};

const COMPAT_USAGE: &str = "\
USAGE:
    taut compat <OLD.taut> <NEW.taut> [OPTIONS]

OPTIONS:
    --strict                Fail on compatibility warnings in addition to breaking changes
    --allow-skill-removal   Downgrade removed skills from breaking errors to warnings
    --json                  Emit machine-readable JSON compatibility report
    -h, --help              Print help information";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompatSeverity {
    Breaking,
    Warning,
}

impl CompatSeverity {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Breaking => "breaking",
            Self::Warning => "warning",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompatFinding {
    pub severity: CompatSeverity,
    pub code: &'static str,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CompatOptions {
    pub strict: bool,
    pub allow_skill_removal: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompatReport {
    pub compatible: bool,
    pub strict: bool,
    pub old_bundle: String,
    pub old_version: String,
    pub new_bundle: String,
    pub new_version: String,
    pub idle_context_tokens: usize,
    pub added_skills: Vec<String>,
    pub added_tools: Vec<String>,
    pub breaking_count: usize,
    pub warning_count: usize,
    pub findings: Vec<CompatFinding>,
}

/// Executes `taut compat <OLD.taut> <NEW.taut> [OPTIONS]`.
pub fn cmd_compat(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(COMPAT_USAGE.to_string());
    }

    let mut positionals: Vec<PathBuf> = Vec::new();
    let mut opts = CompatOptions::default();
    let mut json_mode = false;

    for arg in args {
        match arg.as_str() {
            "--strict" => opts.strict = true,
            "--allow-skill-removal" => opts.allow_skill_removal = true,
            "--json" => json_mode = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut compat'"));
            }
            path => positionals.push(PathBuf::from(path)),
        }
    }

    if positionals.len() != 2 {
        return Err(
            "taut compat requires exactly two bundle paths: <OLD.taut> <NEW.taut>".to_string(),
        );
    }

    let old_raw = fs::read(&positionals[0]).map_err(|err| {
        format!(
            "failed to read old bundle '{}': {err}",
            positionals[0].display()
        )
    })?;
    let new_raw = fs::read(&positionals[1]).map_err(|err| {
        format!(
            "failed to read new bundle '{}': {err}",
            positionals[1].display()
        )
    })?;

    let old_bundle = TautBundle::decode(&old_raw)
        .map_err(|err| format!("invalid old bundle '{}': {err}", positionals[0].display()))?;
    let new_bundle = TautBundle::decode(&new_raw)
        .map_err(|err| format!("invalid new bundle '{}': {err}", positionals[1].display()))?;

    let report = check_compatibility(&old_bundle, &new_bundle, opts);
    let rendered = if json_mode {
        render_json(&report)
    } else {
        render_human(&report)
    };

    if report.compatible {
        Ok(rendered)
    } else {
        Err(rendered)
    }
}

/// Evaluates contract compatibility between an older `.taut` bundle and an upgraded `.taut` bundle.
pub fn check_compatibility(
    old: &TautBundle,
    new: &TautBundle,
    opts: CompatOptions,
) -> CompatReport {
    let mut findings: Vec<CompatFinding> = Vec::new();

    // 1. Skills removed / added.
    let old_skills: BTreeSet<&str> = old
        .metadata()
        .skill_names
        .iter()
        .map(String::as_str)
        .collect();
    let new_skills: BTreeSet<&str> = new
        .metadata()
        .skill_names
        .iter()
        .map(String::as_str)
        .collect();

    for skill in old_skills.difference(&new_skills) {
        if opts.allow_skill_removal {
            findings.push(CompatFinding {
                severity: CompatSeverity::Warning,
                code: "removed_skill_allowed",
                detail: format!("skill '{skill}' was removed (allowed by --allow-skill-removal)"),
            });
        } else {
            findings.push(CompatFinding {
                severity: CompatSeverity::Breaking,
                code: "removed_skill",
                detail: format!("skill '{skill}' was removed in new bundle"),
            });
        }
    }
    let added_skills: Vec<String> = new_skills
        .difference(&old_skills)
        .map(|s| (*s).to_string())
        .collect();

    // 2. Tools removed, side-effect escalations, and schema changes.
    let old_tools: BTreeMap<&str, &ToolRecord> = old
        .tools()
        .tools()
        .iter()
        .map(|t| (t.name.as_str(), t))
        .collect();
    let new_tools: BTreeMap<&str, &ToolRecord> = new
        .tools()
        .tools()
        .iter()
        .map(|t| (t.name.as_str(), t))
        .collect();

    for (&name, old_tool) in &old_tools {
        match new_tools.get(name) {
            None => {
                findings.push(CompatFinding {
                    severity: CompatSeverity::Breaking,
                    code: "removed_tool",
                    detail: format!("tool '{name}' was removed or renamed in new bundle"),
                });
            }
            Some(new_tool) => {
                if side_effect_rank(new_tool.side_effect_class)
                    > side_effect_rank(old_tool.side_effect_class)
                {
                    findings.push(CompatFinding {
                        severity: CompatSeverity::Breaking,
                        code: "escalated_side_effect",
                        detail: format!(
                            "tool '{name}' escalated side-effect class from {} to {}",
                            side_effect_label(old_tool.side_effect_class),
                            side_effect_label(new_tool.side_effect_class)
                        ),
                    });
                }
                if old_tool.compact_schema != new_tool.compact_schema {
                    findings.push(CompatFinding {
                        severity: CompatSeverity::Warning,
                        code: "tool_schema_changed",
                        detail: format!("tool '{name}' compact schema changed"),
                    });
                }
            }
        }
    }
    let added_tools: Vec<String> = new_tools
        .keys()
        .filter(|name| !old_tools.contains_key(*name))
        .map(|s| (*s).to_string())
        .collect();

    // 3. Vector dimension compatibility.
    let old_dim = old.vectors().vector_dim();
    let new_dim = new.vectors().vector_dim();
    if old_dim != new_dim {
        findings.push(CompatFinding {
            severity: CompatSeverity::Breaking,
            code: "vector_dim_changed",
            detail: format!("routing vector dimension changed from {old_dim} to {new_dim}"),
        });
    }

    // 4. Root routing targets check.
    let old_roots: BTreeSet<u32> = old
        .vectors()
        .entries()
        .iter()
        .filter(|v| v.scope_node_id.is_none())
        .map(|v| v.target_node_id)
        .collect();
    let new_roots: BTreeSet<u32> = new
        .vectors()
        .entries()
        .iter()
        .filter(|v| v.scope_node_id.is_none())
        .map(|v| v.target_node_id)
        .collect();

    if new_roots.len() < old_roots.len() {
        findings.push(CompatFinding {
            severity: CompatSeverity::Breaking,
            code: "dropped_root_target",
            detail: format!(
                "root routing targets decreased from {} to {}",
                old_roots.len(),
                new_roots.len()
            ),
        });
    } else if !old_roots.is_subset(&new_roots) {
        let shifted: Vec<u32> = old_roots.difference(&new_roots).copied().collect();
        findings.push(CompatFinding {
            severity: CompatSeverity::Warning,
            code: "root_target_renumbered",
            detail: format!(
                "root routing target node IDs shifted (previous IDs {:?} no longer root targets)",
                shifted
            ),
        });
    }

    // 5. Max shard token budget warning.
    let old_max_tok = old
        .shards()
        .shards()
        .iter()
        .map(|s| s.token_count)
        .max()
        .unwrap_or(0);
    let new_max_tok = new
        .shards()
        .shards()
        .iter()
        .map(|s| s.token_count)
        .max()
        .unwrap_or(0);
    if new_max_tok > old_max_tok {
        findings.push(CompatFinding {
            severity: CompatSeverity::Warning,
            code: "shard_budget_increased",
            detail: format!(
                "maximum shard token budget increased from {old_max_tok} to {new_max_tok} tokens"
            ),
        });
    }

    let breaking_count = findings
        .iter()
        .filter(|f| f.severity == CompatSeverity::Breaking)
        .count();
    let warning_count = findings
        .iter()
        .filter(|f| f.severity == CompatSeverity::Warning)
        .count();
    let compatible = breaking_count == 0 && (!opts.strict || warning_count == 0);

    CompatReport {
        compatible,
        strict: opts.strict,
        old_bundle: old.metadata().bundle_name.clone(),
        old_version: old.metadata().bundle_version.clone(),
        new_bundle: new.metadata().bundle_name.clone(),
        new_version: new.metadata().bundle_version.clone(),
        idle_context_tokens: IDLE_CONTEXT_TOKENS,
        added_skills,
        added_tools,
        breaking_count,
        warning_count,
        findings,
    }
}

const fn side_effect_rank(class: SideEffectClass) -> u8 {
    match class {
        SideEffectClass::ReadOnly => 0,
        SideEffectClass::IdempotentWrite => 1,
        SideEffectClass::StateMutating => 2,
        SideEffectClass::ExternalIrreversible => 3,
    }
}

const fn side_effect_label(class: SideEffectClass) -> &'static str {
    match class {
        SideEffectClass::ReadOnly => "read_only",
        SideEffectClass::IdempotentWrite => "idempotent_write",
        SideEffectClass::StateMutating => "state_mutating",
        SideEffectClass::ExternalIrreversible => "external_irreversible",
    }
}

fn render_human(r: &CompatReport) -> String {
    let mut out = String::new();
    let status = if r.compatible {
        "COMPATIBLE"
    } else {
        "INCOMPATIBLE"
    };
    let _ = writeln!(
        out,
        "TAUT COMPAT: {status} ({} v{} -> {} v{})",
        r.old_bundle, r.old_version, r.new_bundle, r.new_version
    );
    let _ = writeln!(
        out,
        "Summary: breaking={} | warnings={} | added_skills={} | added_tools={} | strict={} | idle_context_tokens={}",
        r.breaking_count,
        r.warning_count,
        r.added_skills.len(),
        r.added_tools.len(),
        r.strict,
        r.idle_context_tokens
    );
    if !r.added_skills.is_empty() {
        let _ = writeln!(out, "Added skills: {}", r.added_skills.join(", "));
    }
    if !r.added_tools.is_empty() {
        let _ = writeln!(out, "Added tools: {}", r.added_tools.join(", "));
    }
    if r.findings.is_empty() {
        let _ = writeln!(out, "Findings: none (zero breaking changes or warnings)");
    } else {
        let _ = writeln!(out, "Findings ({}):", r.findings.len());
        for f in &r.findings {
            let _ = writeln!(
                out,
                "  [{}] {}: {}",
                f.severity.as_str().to_ascii_uppercase(),
                f.code,
                f.detail
            );
        }
    }
    out.trim_end().to_string()
}

fn render_json(r: &CompatReport) -> String {
    let added_skills: Vec<String> = r
        .added_skills
        .iter()
        .map(|s| format!("\"{}\"", escape_json(s)))
        .collect();
    let added_tools: Vec<String> = r
        .added_tools
        .iter()
        .map(|t| format!("\"{}\"", escape_json(t)))
        .collect();
    let findings: Vec<String> = r
        .findings
        .iter()
        .map(|f| {
            format!(
                "{{\"severity\":\"{}\",\"code\":\"{}\",\"detail\":\"{}\"}}",
                f.severity.as_str(),
                f.code,
                escape_json(&f.detail)
            )
        })
        .collect();
    format!(
        "{{\"compatible\":{},\"strict\":{},\"old_bundle\":\"{}\",\"old_version\":\"{}\",\
         \"new_bundle\":\"{}\",\"new_version\":\"{}\",\"idle_context_tokens\":{},\
         \"breaking_count\":{},\"warning_count\":{},\"added_skills\":[{}],\
         \"added_tools\":[{}],\"findings\":[{}]}}",
        r.compatible,
        r.strict,
        escape_json(&r.old_bundle),
        escape_json(&r.old_version),
        escape_json(&r.new_bundle),
        escape_json(&r.new_version),
        r.idle_context_tokens,
        r.breaking_count,
        r.warning_count,
        added_skills.join(","),
        added_tools.join(","),
        findings.join(",")
    )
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
    fn identical_and_additive_bundles_are_compatible() {
        let billing = include_str!("../../../examples/multi-skill/billing_refund.taut.toml");
        let git = include_str!("../../../examples/multi-skill/git_release.taut.toml");

        let v1 = compile_sources(&[billing], &CompileOptions::new("ops", "1.0.0"))
            .expect("v1")
            .bundle;
        let v2 = compile_sources(&[billing, git], &CompileOptions::new("ops", "1.1.0"))
            .expect("v2")
            .bundle;

        let same = check_compatibility(
            &v1,
            &v1,
            CompatOptions {
                strict: true,
                ..Default::default()
            },
        );
        assert!(same.compatible);
        assert_eq!(same.breaking_count, 0);
        assert_eq!(same.warning_count, 0);

        let upgrade = check_compatibility(&v1, &v2, CompatOptions::default());
        assert!(upgrade.compatible);
        assert_eq!(upgrade.breaking_count, 0);
        assert_eq!(upgrade.added_skills, vec!["git_release".to_string()]);
    }

    #[test]
    fn catches_removed_skill_removed_tool_and_side_effect_escalation() {
        let billing = include_str!("../../../examples/multi-skill/billing_refund.taut.toml");
        let git = include_str!("../../../examples/multi-skill/git_release.taut.toml");
        let billing_escalated = billing.replace(
            "side_effect = \"read_only\"",
            "side_effect = \"external_irreversible\"",
        );

        let v1 = compile_sources(&[billing, git], &CompileOptions::new("ops", "1.0.0"))
            .expect("v1")
            .bundle;
        let v2 = compile_sources(&[&billing_escalated], &CompileOptions::new("ops", "2.0.0"))
            .expect("v2")
            .bundle;

        let report = check_compatibility(&v1, &v2, CompatOptions::default());
        assert!(!report.compatible);
        let codes: BTreeSet<&str> = report.findings.iter().map(|f| f.code).collect();
        assert!(codes.contains("removed_skill"));
        assert!(codes.contains("removed_tool"));
        assert!(codes.contains("escalated_side_effect"));
        assert!(codes.contains("dropped_root_target"));
    }
}
