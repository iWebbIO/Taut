use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};

const FLEET_REPORT_USAGE: &str = "\
USAGE:
    taut fleet-report <DIR_OR_BUNDLE...> [OPTIONS]

OPTIONS:
    --max-bytes <N>            Maximum allowed byte size per bundle in the fleet
    --max-shard-tokens <N>     Maximum allowed max_shard_tokens per bundle in the fleet
    --json                     Emit deterministic JSON fleet matrix
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct FleetEntry {
    path: String,
    bundle_name: String,
    bundle_version: String,
    bytes: usize,
    nodes: usize,
    tools: usize,
    max_shard_tokens: u16,
    idle_context_tokens: usize,
    passed: bool,
    reason: Option<String>,
}

#[derive(Debug, Clone)]
struct FleetReport {
    entries: Vec<FleetEntry>,
    total_bytes: usize,
    total_nodes: usize,
    total_tools: usize,
    all_zero_idle: bool,
    passed: bool,
}

/// Executes `taut fleet-report <DIR_OR_BUNDLE...> [OPTIONS]`.
pub fn cmd_fleet_report(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(FLEET_REPORT_USAGE.to_string());
    }

    let mut inputs: Vec<PathBuf> = Vec::new();
    let mut max_bytes: Option<usize> = None;
    let mut max_shard_tokens: Option<u16> = None;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--max-bytes" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-bytes".to_string())?;
                max_bytes = Some(
                    val.parse::<usize>()
                        .map_err(|_| format!("invalid --max-bytes '{val}'"))?,
                );
            }
            "--max-shard-tokens" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-shard-tokens".to_string())?;
                max_shard_tokens = Some(
                    val.parse::<u16>()
                        .map_err(|_| format!("invalid --max-shard-tokens '{val}'"))?,
                );
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut fleet-report'"));
            }
            pos => inputs.push(PathBuf::from(pos)),
        }
        i += 1;
    }

    if inputs.is_empty() {
        return Err(
            "taut fleet-report requires at least one directory or .taut bundle".to_string(),
        );
    }

    let mut bundle_files: Vec<PathBuf> = Vec::new();
    for p in &inputs {
        collect_taut_files(p, &mut bundle_files)?;
    }
    bundle_files.sort();
    bundle_files.dedup();

    if bundle_files.is_empty() {
        return Err("no .taut bundles found in the provided paths".to_string());
    }

    let mut entries = Vec::with_capacity(bundle_files.len());
    let mut total_bytes = 0usize;
    let mut total_nodes = 0usize;
    let mut total_tools = 0usize;
    let mut all_zero_idle = true;
    let mut fleet_passed = true;

    for bp in &bundle_files {
        let raw =
            fs::read(bp).map_err(|err| format!("failed to read '{}': {err}", bp.display()))?;
        let bundle = TautBundle::decode(&raw)
            .map_err(|err| format!("invalid bundle '{}': {err}", bp.display()))?;
        let sum = bundle.summary();

        let mut reasons = Vec::new();
        if sum.idle_context_tokens != 0 || IDLE_CONTEXT_TOKENS != 0 {
            all_zero_idle = false;
            reasons.push(format!("idle_context_tokens={}", sum.idle_context_tokens));
        }
        if let Some(lim) = max_bytes {
            if raw.len() > lim {
                reasons.push(format!("bytes {} > --max-bytes {lim}", raw.len()));
            }
        }
        if let Some(lim) = max_shard_tokens {
            if sum.max_shard_tokens > lim {
                reasons.push(format!(
                    "max_shard_tokens {} > --max-shard-tokens {lim}",
                    sum.max_shard_tokens
                ));
            }
        }

        let entry_passed = reasons.is_empty();
        if !entry_passed {
            fleet_passed = false;
        }
        total_bytes += raw.len();
        total_nodes += sum.node_count;
        total_tools += sum.tool_count;

        entries.push(FleetEntry {
            path: bp.display().to_string(),
            bundle_name: sum.bundle_name,
            bundle_version: sum.bundle_version,
            bytes: raw.len(),
            nodes: sum.node_count,
            tools: sum.tool_count,
            max_shard_tokens: sum.max_shard_tokens,
            idle_context_tokens: sum.idle_context_tokens,
            passed: entry_passed,
            reason: if reasons.is_empty() {
                None
            } else {
                Some(reasons.join("; "))
            },
        });
    }

    let report = FleetReport {
        entries,
        total_bytes,
        total_nodes,
        total_tools,
        all_zero_idle,
        passed: fleet_passed,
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

fn collect_taut_files(path: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    if path.is_file() {
        out.push(path.to_path_buf());
        return Ok(());
    }
    if path.is_dir() {
        let rd = fs::read_dir(path)
            .map_err(|err| format!("failed to read dir '{}': {err}", path.display()))?;
        for entry in rd {
            let entry = entry.map_err(|err| format!("dir entry error: {err}"))?;
            let p = entry.path();
            if p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("taut") {
                out.push(p);
            }
        }
        return Ok(());
    }
    Err(format!("path '{}' does not exist", path.display()))
}

fn render_text(r: &FleetReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "taut fleet-report: bundles={} | total_bytes={} | total_nodes={} | total_tools={} | all_zero_idle={} | verdict={}",
        r.entries.len(),
        r.total_bytes,
        r.total_nodes,
        r.total_tools,
        r.all_zero_idle,
        verdict
    );
    for e in &r.entries {
        let status = if e.passed { "OK" } else { "FAIL" };
        let _ = writeln!(
            out,
            "  [{status}] {} v{} | {} B | nodes={} tools={} max_tok={} idle={}",
            e.bundle_name,
            e.bundle_version,
            e.bytes,
            e.nodes,
            e.tools,
            e.max_shard_tokens,
            e.idle_context_tokens
        );
        if let Some(reason) = &e.reason {
            let _ = writeln!(out, "       reason: {reason}");
        }
    }
    out.trim_end().to_string()
}

fn render_json(r: &FleetReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_count\":{},\"total_bytes\":{},\"total_nodes\":{},\"total_tools\":{},\"all_zero_idle\":{},\"passed\":{},\"bundles\":[",
        r.entries.len(),
        r.total_bytes,
        r.total_nodes,
        r.total_tools,
        r.all_zero_idle,
        r.passed,
    );
    for (idx, e) in r.entries.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"path\":{},\"bundle_name\":{},\"bundle_version\":{},\"bytes\":{},\"nodes\":{},\"tools\":{},\"max_shard_tokens\":{},\"idle_context_tokens\":{},\"passed\":{}}}",
            json_str(&e.path),
            json_str(&e.bundle_name),
            json_str(&e.bundle_version),
            e.bytes,
            e.nodes,
            e.tools,
            e.max_shard_tokens,
            e.idle_context_tokens,
            e.passed,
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
    fn json_str_escapes_quotes() {
        assert_eq!(json_str("a\"b"), "\"a\\\"b\"");
    }
}
