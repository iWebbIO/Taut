use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{SideEffectClass, TautBundle, IDLE_CONTEXT_TOKENS};

const UPGRADE_CHECK_USAGE: &str = "\
USAGE:
    taut upgrade-check <OLD.taut> <NEW.taut> [OPTIONS]

OPTIONS:
    --allow-removed-tools      Permit removing tools present in OLD.taut
    --max-size-growth-pct <F>  Maximum allowed byte size growth percentage (default: 25.0)
    --json                     Emit deterministic JSON upgrade report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct UpgradeIssue {
    code: String,
    message: String,
}

#[derive(Debug, Clone)]
struct UpgradeReport {
    old_name: String,
    old_version: String,
    new_name: String,
    new_version: String,
    old_bytes: usize,
    new_bytes: usize,
    size_growth_pct: f64,
    added_tools: Vec<String>,
    removed_tools: Vec<String>,
    issues: Vec<UpgradeIssue>,
    passed: bool,
}

/// Executes `taut upgrade-check <OLD.taut> <NEW.taut> [OPTIONS]`.
pub fn cmd_upgrade_check(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(UPGRADE_CHECK_USAGE.to_string());
    }

    let mut old_path: Option<PathBuf> = None;
    let mut new_path: Option<PathBuf> = None;
    let mut allow_removed_tools = false;
    let mut max_size_growth_pct: f64 = 25.0;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--allow-removed-tools" => allow_removed_tools = true,
            "--max-size-growth-pct" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-size-growth-pct".to_string())?;
                max_size_growth_pct = val
                    .parse::<f64>()
                    .map_err(|_| format!("invalid --max-size-growth-pct '{val}'"))?;
                if max_size_growth_pct < 0.0 {
                    return Err("--max-size-growth-pct must be >= 0.0".to_string());
                }
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut upgrade-check'"));
            }
            pos => {
                if old_path.is_none() {
                    old_path = Some(PathBuf::from(pos));
                } else if new_path.is_none() {
                    new_path = Some(PathBuf::from(pos));
                } else {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut upgrade-check'"
                    ));
                }
            }
        }
        i += 1;
    }

    let opath = old_path.ok_or_else(|| {
        "taut upgrade-check requires <OLD.taut> and <NEW.taut> arguments".to_string()
    })?;
    let npath = new_path
        .ok_or_else(|| "taut upgrade-check requires a second <NEW.taut> argument".to_string())?;

    let old_raw =
        fs::read(&opath).map_err(|err| format!("failed to read '{}': {err}", opath.display()))?;
    let new_raw =
        fs::read(&npath).map_err(|err| format!("failed to read '{}': {err}", npath.display()))?;

    let old_bundle = TautBundle::decode(&old_raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", opath.display()))?;
    let new_bundle = TautBundle::decode(&new_raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", npath.display()))?;

    let report = check_upgrade(
        &old_bundle,
        old_raw.len(),
        &new_bundle,
        new_raw.len(),
        allow_removed_tools,
        max_size_growth_pct,
    );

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

fn side_effect_rank(cls: SideEffectClass) -> u8 {
    match cls {
        SideEffectClass::ReadOnly => 0,
        SideEffectClass::IdempotentWrite => 1,
        SideEffectClass::StateMutating => 2,
        SideEffectClass::ExternalIrreversible => 3,
    }
}

fn check_upgrade(
    old: &TautBundle,
    old_bytes: usize,
    new: &TautBundle,
    new_bytes: usize,
    allow_removed_tools: bool,
    max_size_growth_pct: f64,
) -> UpgradeReport {
    let mut issues: Vec<UpgradeIssue> = Vec::new();
    let old_sum = old.summary();
    let new_sum = new.summary();

    if old_sum.bundle_name != new_sum.bundle_name {
        issues.push(UpgradeIssue {
            code: "BUNDLE_NAME_CHANGED".to_string(),
            message: format!(
                "bundle_name changed from '{}' to '{}'",
                old_sum.bundle_name, new_sum.bundle_name
            ),
        });
    }

    if old_sum.vector_dim != new_sum.vector_dim {
        issues.push(UpgradeIssue {
            code: "VECTOR_DIM_CHANGED".to_string(),
            message: format!(
                "vector_dim changed from {} to {}",
                old_sum.vector_dim, new_sum.vector_dim
            ),
        });
    }

    let entry_exists = new
        .graph()
        .nodes()
        .iter()
        .any(|n| n.node_id == new_sum.entry_node_id);
    if !entry_exists {
        issues.push(UpgradeIssue {
            code: "ENTRY_NODE_MISSING".to_string(),
            message: format!(
                "entry_node_id {} not found in NEW bundle graph",
                new_sum.entry_node_id
            ),
        });
    }

    let old_tools: BTreeMap<&str, SideEffectClass> = old
        .tools()
        .tools()
        .iter()
        .map(|t| (t.name.as_str(), t.side_effect_class))
        .collect();
    let new_tools: BTreeMap<&str, SideEffectClass> = new
        .tools()
        .tools()
        .iter()
        .map(|t| (t.name.as_str(), t.side_effect_class))
        .collect();

    let mut added_tools = Vec::new();
    let mut removed_tools = Vec::new();

    for (name, old_cls) in &old_tools {
        match new_tools.get(name) {
            None => {
                removed_tools.push((*name).to_string());
                if !allow_removed_tools {
                    issues.push(UpgradeIssue {
                        code: "TOOL_REMOVED".to_string(),
                        message: format!(
                            "tool '{name}' was removed (pass --allow-removed-tools to permit)"
                        ),
                    });
                }
            }
            Some(new_cls) => {
                if side_effect_rank(*new_cls) > side_effect_rank(*old_cls) {
                    issues.push(UpgradeIssue {
                        code: "TOOL_SIDE_EFFECT_ESCALATED".to_string(),
                        message: format!(
                            "tool '{name}' side-effect class escalated from {old_cls:?} to {new_cls:?}"
                        ),
                    });
                }
            }
        }
    }

    for name in new_tools.keys() {
        if !old_tools.contains_key(name) {
            added_tools.push((*name).to_string());
        }
    }

    let size_growth_pct = if old_bytes == 0 {
        0.0
    } else {
        ((new_bytes as f64 - old_bytes as f64) / old_bytes as f64) * 100.0
    };
    if size_growth_pct > max_size_growth_pct {
        issues.push(UpgradeIssue {
            code: "SIZE_GROWTH_EXCEEDED".to_string(),
            message: format!(
                "bundle size grew by {:.1}% ({old_bytes} B -> {new_bytes} B), exceeding --max-size-growth-pct {:.1}%",
                size_growth_pct, max_size_growth_pct
            ),
        });
    }

    UpgradeReport {
        old_name: old_sum.bundle_name,
        old_version: old_sum.bundle_version,
        new_name: new_sum.bundle_name,
        new_version: new_sum.bundle_version,
        old_bytes,
        new_bytes,
        size_growth_pct,
        added_tools,
        removed_tools,
        passed: issues.is_empty(),
        issues,
    }
}

fn render_text(r: &UpgradeReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "taut upgrade-check: {} v{} -> {} v{} | bytes={} -> {} ({:+.1}%) | issues={} | verdict={}",
        r.old_name,
        r.old_version,
        r.new_name,
        r.new_version,
        r.old_bytes,
        r.new_bytes,
        r.size_growth_pct,
        r.issues.len(),
        verdict
    );
    if !r.added_tools.is_empty() {
        let _ = writeln!(out, "  added tools: {}", r.added_tools.join(", "));
    }
    if !r.removed_tools.is_empty() {
        let _ = writeln!(out, "  removed tools: {}", r.removed_tools.join(", "));
    }
    if r.issues.is_empty() {
        out.push_str("  drop-in upgrade compatibility verified");
    } else {
        for iss in &r.issues {
            let _ = writeln!(out, "  [{}] {}", iss.code, iss.message);
        }
    }
    out.trim_end().to_string()
}

fn render_json(r: &UpgradeReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"old_name\":{},\"old_version\":{},\"new_name\":{},\"new_version\":{},\"old_bytes\":{},\"new_bytes\":{},\"size_growth_pct\":{:.2},\"idle_context_tokens\":{},\"passed\":{},\"issues\":[",
        json_str(&r.old_name),
        json_str(&r.old_version),
        json_str(&r.new_name),
        json_str(&r.new_version),
        r.old_bytes,
        r.new_bytes,
        r.size_growth_pct,
        IDLE_CONTEXT_TOKENS,
        r.passed,
    );
    for (idx, iss) in r.issues.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"code\":{},\"message\":{}}}",
            json_str(&iss.code),
            json_str(&iss.message),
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
    fn side_effect_rank_is_monotonic() {
        assert!(
            side_effect_rank(SideEffectClass::ReadOnly)
                < side_effect_rank(SideEffectClass::IdempotentWrite)
        );
        assert!(
            side_effect_rank(SideEffectClass::IdempotentWrite)
                < side_effect_rank(SideEffectClass::StateMutating)
        );
        assert!(
            side_effect_rank(SideEffectClass::StateMutating)
                < side_effect_rank(SideEffectClass::ExternalIrreversible)
        );
    }
}
