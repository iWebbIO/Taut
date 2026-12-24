use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{SideEffectClass, TautBundle, IDLE_CONTEXT_TOKENS};

const TOOL_OVERLAP_USAGE: &str = "\
USAGE:
    taut tool-overlap <BUNDLE_A.taut> <BUNDLE_B.taut>... [OPTIONS]

OPTIONS:
    --fail-on-conflict         Exit non-zero if any shared tool has schema or side-effect divergence
    --json                     Emit deterministic JSON tool overlap report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct ToolOccurrence {
    bundle: String,
    side_effect: SideEffectClass,
    schema: Vec<u8>,
}

#[derive(Debug, Clone)]
struct OverlapEntry {
    tool_name: String,
    bundles: Vec<String>,
    schema_conflict: bool,
    side_effect_conflict: bool,
}

#[derive(Debug, Clone)]
struct ToolOverlapReport {
    bundle_count: usize,
    unique_tools: usize,
    shared_tools: usize,
    conflict_count: usize,
    fail_on_conflict: bool,
    passed: bool,
    overlaps: Vec<OverlapEntry>,
}

/// Executes `taut tool-overlap <BUNDLE_A.taut> <BUNDLE_B.taut>... [OPTIONS]`.
pub fn cmd_tool_overlap(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(TOOL_OVERLAP_USAGE.to_string());
    }

    let mut bundle_paths: Vec<PathBuf> = Vec::new();
    let mut fail_on_conflict = false;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--fail-on-conflict" => fail_on_conflict = true,
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut tool-overlap'"));
            }
            pos => bundle_paths.push(PathBuf::from(pos)),
        }
    }

    if bundle_paths.len() < 2 {
        return Err("taut tool-overlap requires at least two <BUNDLE.taut> paths".to_string());
    }

    let mut by_tool: BTreeMap<String, Vec<ToolOccurrence>> = BTreeMap::new();
    for path in &bundle_paths {
        let raw =
            fs::read(path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
        let bundle = TautBundle::decode(&raw)
            .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;
        let label = format!(
            "{}@{}",
            bundle.metadata().bundle_name,
            bundle.metadata().bundle_version
        );
        for t in bundle.tools().tools() {
            by_tool
                .entry(t.name.clone())
                .or_default()
                .push(ToolOccurrence {
                    bundle: label.clone(),
                    side_effect: t.side_effect_class,
                    schema: t.compact_schema.clone(),
                });
        }
    }

    let unique_tools = by_tool.len();
    let mut overlaps = Vec::new();
    let mut conflict_count = 0usize;

    for (tool_name, occs) in by_tool {
        if occs.len() < 2 {
            continue;
        }
        let bundles: Vec<String> = occs.iter().map(|o| o.bundle.clone()).collect();
        let schemas: BTreeSet<&[u8]> = occs.iter().map(|o| o.schema.as_slice()).collect();
        let effects: BTreeSet<u8> = occs.iter().map(|o| o.side_effect as u8).collect();
        let schema_conflict = schemas.len() > 1;
        let side_effect_conflict = effects.len() > 1;
        if schema_conflict || side_effect_conflict {
            conflict_count += 1;
        }
        overlaps.push(OverlapEntry {
            tool_name,
            bundles,
            schema_conflict,
            side_effect_conflict,
        });
    }

    let shared_tools = overlaps.len();
    let passed = !fail_on_conflict || conflict_count == 0;
    let report = ToolOverlapReport {
        bundle_count: bundle_paths.len(),
        unique_tools,
        shared_tools,
        conflict_count,
        fail_on_conflict,
        passed,
        overlaps,
    };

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

fn render_text(r: &ToolOverlapReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "taut tool-overlap: bundles={} | unique_tools={} | shared_tools={} | conflicts={} | fail_on_conflict={} | verdict={}",
        r.bundle_count,
        r.unique_tools,
        r.shared_tools,
        r.conflict_count,
        r.fail_on_conflict,
        verdict
    );
    if r.overlaps.is_empty() {
        out.push_str("  no overlapping tool names across bundles");
    } else {
        for o in &r.overlaps {
            let status = if o.schema_conflict || o.side_effect_conflict {
                "CONFLICT"
            } else {
                "IDENTICAL"
            };
            let _ = writeln!(
                out,
                "  [{}] {} (bundles: {}) schema_conflict={} side_effect_conflict={}",
                status,
                o.tool_name,
                o.bundles.join(", "),
                o.schema_conflict,
                o.side_effect_conflict
            );
        }
    }
    out.trim_end().to_string()
}

fn render_json(r: &ToolOverlapReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_count\":{},\"unique_tools\":{},\"shared_tools\":{},\"conflict_count\":{},\"fail_on_conflict\":{},\"idle_context_tokens\":{},\"passed\":{},\"overlaps\":[",
        r.bundle_count,
        r.unique_tools,
        r.shared_tools,
        r.conflict_count,
        r.fail_on_conflict,
        IDLE_CONTEXT_TOKENS,
        r.passed,
    );
    for (idx, o) in r.overlaps.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"tool_name\":{},\"schema_conflict\":{},\"side_effect_conflict\":{},\"bundles\":[",
            json_str(&o.tool_name),
            o.schema_conflict,
            o.side_effect_conflict,
        );
        for (bidx, b) in o.bundles.iter().enumerate() {
            if bidx > 0 {
                out.push(',');
            }
            out.push_str(&json_str(b));
        }
        out.push_str("]}");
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
    fn json_str_escapes_quotes() {
        assert_eq!(json_str("a\"b"), "\"a\\\"b\"");
    }
}
