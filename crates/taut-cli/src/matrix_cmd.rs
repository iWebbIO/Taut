use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};

const MATRIX_USAGE: &str = "\
USAGE:
    taut matrix <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --format <markdown|csv|json>  Output matrix format (default: markdown)
    -h, --help                    Print help information";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MatrixFormat {
    Markdown,
    Csv,
    Json,
}

#[derive(Debug, Clone)]
struct MatrixRow {
    node_id: u32,
    shard_id: u32,
    shard_tokens: u16,
    transitions_out: usize,
    tool_flags: Vec<bool>,
}

#[derive(Debug, Clone)]
struct MatrixReport {
    bundle_name: String,
    bundle_version: String,
    tool_names: Vec<String>,
    rows: Vec<MatrixRow>,
}

/// Executes `taut matrix <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_matrix(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(MATRIX_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut format = MatrixFormat::Markdown;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--format" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --format".to_string())?;
                format = match val.as_str() {
                    "markdown" | "md" => MatrixFormat::Markdown,
                    "csv" => MatrixFormat::Csv,
                    "json" => MatrixFormat::Json,
                    other => {
                        return Err(format!(
                            "unsupported --format '{other}' (expected markdown, csv, or json)"
                        ));
                    }
                };
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut matrix'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut matrix'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path =
        bundle_path.ok_or_else(|| "taut matrix requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_matrix(&bundle);
    Ok(match format {
        MatrixFormat::Markdown => render_markdown(&report),
        MatrixFormat::Csv => render_csv(&report),
        MatrixFormat::Json => render_json(&report),
    })
}

fn build_matrix(bundle: &TautBundle) -> MatrixReport {
    let shard_tokens: BTreeMap<u32, u16> = bundle
        .shards()
        .shards()
        .iter()
        .map(|s| (s.shard_id, s.token_count))
        .collect();

    let mut sorted_tools: Vec<(u32, String)> = bundle
        .tools()
        .tools()
        .iter()
        .map(|t| (t.tool_id, t.name.clone()))
        .collect();
    sorted_tools.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));

    let tool_ids: Vec<u32> = sorted_tools.iter().map(|(id, _)| *id).collect();
    let tool_names: Vec<String> = sorted_tools.into_iter().map(|(_, name)| name).collect();

    let mut rows = Vec::new();
    for node in bundle.graph().nodes() {
        let attached: BTreeSet<u32> = node.tool_ids.iter().copied().collect();
        let tool_flags = tool_ids.iter().map(|id| attached.contains(id)).collect();
        rows.push(MatrixRow {
            node_id: node.node_id,
            shard_id: node.shard_id,
            shard_tokens: *shard_tokens.get(&node.shard_id).unwrap_or(&0),
            transitions_out: node.transitions.len(),
            tool_flags,
        });
    }

    MatrixReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        tool_names,
        rows,
    }
}

fn render_markdown(r: &MatrixReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# Incidence Matrix: {} v{} (idle_context_tokens: {})\n",
        r.bundle_name, r.bundle_version, IDLE_CONTEXT_TOKENS
    );
    out.push_str("| Node | Shard | Tokens | Out |");
    for name in &r.tool_names {
        let _ = write!(out, " `{name}` |");
    }
    out.push('\n');
    out.push_str("| --- | --- | ---: | ---: |");
    for _ in &r.tool_names {
        out.push_str(" :---: |");
    }
    out.push('\n');

    for row in &r.rows {
        let _ = write!(
            out,
            "| node_{} | shard_{} | {} | {} |",
            row.node_id, row.shard_id, row.shard_tokens, row.transitions_out
        );
        for &has in &row.tool_flags {
            out.push_str(if has { " X |" } else { " - |" });
        }
        out.push('\n');
    }
    out.trim_end().to_string()
}

fn render_csv(r: &MatrixReport) -> String {
    let mut out = String::from("node_id,shard_id,shard_tokens,transitions_out");
    for name in &r.tool_names {
        let _ = write!(out, ",{name}");
    }
    out.push('\n');
    for row in &r.rows {
        let _ = write!(
            out,
            "{},{},{},{}",
            row.node_id, row.shard_id, row.shard_tokens, row.transitions_out
        );
        for &has in &row.tool_flags {
            out.push_str(if has { ",1" } else { ",0" });
        }
        out.push('\n');
    }
    out.trim_end().to_string()
}

fn render_json(r: &MatrixReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"idle_context_tokens\":{},\"tools\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        IDLE_CONTEXT_TOKENS
    );
    for (idx, name) in r.tool_names.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&json_str(name));
    }
    out.push_str("],\"rows\":[");
    for (idx, row) in r.rows.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"node_id\":{},\"shard_id\":{},\"shard_tokens\":{},\"transitions_out\":{},\"tool_flags\":[",
            row.node_id, row.shard_id, row.shard_tokens, row.transitions_out
        );
        for (fidx, &flag) in row.tool_flags.iter().enumerate() {
            if fidx > 0 {
                out.push(',');
            }
            out.push_str(if flag { "true" } else { "false" });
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
