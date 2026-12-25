use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{SideEffectClass, TautBundle, IDLE_CONTEXT_TOKENS};

const TOOL_INFO_USAGE: &str = "\
USAGE:
    taut tool-info <BUNDLE.taut> --tool <NAME_OR_ID> [OPTIONS]

OPTIONS:
    --tool <NAME_OR_ID>        Tool name or numeric tool_id to inspect
    --json                     Emit deterministic JSON single-tool report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct ToolInfoReport {
    bundle_name: String,
    bundle_version: String,
    tool_id: u32,
    name: String,
    side_effect: &'static str,
    flags: u16,
    compact_schema_bytes: usize,
    compact_schema: String,
    referencing_nodes: Vec<u32>,
}

/// Executes `taut tool-info <BUNDLE.taut> --tool <NAME_OR_ID> [OPTIONS]`.
pub fn cmd_tool_info(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(TOOL_INFO_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut query: Option<String> = None;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--tool" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --tool".to_string())?;
                query = Some(val.clone());
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut tool-info'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut tool-info'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path =
        bundle_path.ok_or_else(|| "taut tool-info requires a <BUNDLE.taut> path".to_string())?;
    let target = query.ok_or_else(|| "taut tool-info requires --tool <NAME_OR_ID>".to_string())?;

    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_tool_info(&bundle, &target)?;
    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn class_label(class: SideEffectClass) -> &'static str {
    match class {
        SideEffectClass::ReadOnly => "read_only",
        SideEffectClass::IdempotentWrite => "idempotent_write",
        SideEffectClass::StateMutating => "state_mutating",
        SideEffectClass::ExternalIrreversible => "external_irreversible",
    }
}

fn build_tool_info(bundle: &TautBundle, query: &str) -> Result<ToolInfoReport, String> {
    let parsed_id = query.parse::<u32>().ok();
    let tool = bundle
        .tools()
        .tools()
        .iter()
        .find(|t| t.name == query || parsed_id == Some(t.tool_id))
        .ok_or_else(|| format!("tool '{query}' not found in bundle"))?;

    let mut referencing_nodes: Vec<u32> = bundle
        .graph()
        .nodes()
        .iter()
        .filter(|n| n.tool_ids.contains(&tool.tool_id))
        .map(|n| n.node_id)
        .collect();
    referencing_nodes.sort_unstable();
    referencing_nodes.dedup();

    Ok(ToolInfoReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        tool_id: tool.tool_id,
        name: tool.name.clone(),
        side_effect: class_label(tool.side_effect_class),
        flags: tool.flags,
        compact_schema_bytes: tool.compact_schema.len(),
        compact_schema: String::from_utf8_lossy(&tool.compact_schema).to_string(),
        referencing_nodes,
    })
}

fn render_text(r: &ToolInfoReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "taut tool-info: {} v{} | tool=[{}] {} | side_effect={} | flags={} | schema_bytes={} | nodes={:?} | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.tool_id,
        r.name,
        r.side_effect,
        r.flags,
        r.compact_schema_bytes,
        r.referencing_nodes,
        IDLE_CONTEXT_TOKENS
    );
    let _ = writeln!(out, "  schema: {}", r.compact_schema);
    out.trim_end().to_string()
}

fn render_json(r: &ToolInfoReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"tool_id\":{},\"name\":{},\"side_effect\":{},\"flags\":{},\"compact_schema_bytes\":{},\"compact_schema\":{},\"idle_context_tokens\":{},\"referencing_nodes\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.tool_id,
        json_str(&r.name),
        json_str(r.side_effect),
        r.flags,
        r.compact_schema_bytes,
        json_str(&r.compact_schema),
        IDLE_CONTEXT_TOKENS
    );
    for (idx, nid) in r.referencing_nodes.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{nid}");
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
    fn class_label_maps_read_only() {
        assert_eq!(class_label(SideEffectClass::ReadOnly), "read_only");
    }
}
