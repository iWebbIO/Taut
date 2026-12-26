use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};

const SIZE_REPORT_USAGE: &str = "\
USAGE:
    taut size-report <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --budget-bytes <N>         Fail if total bundle byte size exceeds N
    --top <N>                  Number of heaviest shards/tools to list (default: 5)
    --json                     Emit deterministic JSON size forensics report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct SectionSize {
    name: &'static str,
    bytes: usize,
    pct: f64,
}

#[derive(Debug, Clone)]
struct HeavyShard {
    id: u32,
    bytes: usize,
    tokens: u16,
}

#[derive(Debug, Clone)]
struct HeavyTool {
    id: u32,
    name: String,
    bytes: usize,
}

#[derive(Debug, Clone)]
struct SizeReport {
    bundle_name: String,
    bundle_version: String,
    total_bytes: usize,
    budget_bytes: Option<usize>,
    sections: Vec<SectionSize>,
    top_shards: Vec<HeavyShard>,
    top_tools: Vec<HeavyTool>,
    passed: bool,
    failure: Option<String>,
}

/// Executes `taut size-report <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_size_report(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(SIZE_REPORT_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut budget_bytes: Option<usize> = None;
    let mut top: usize = 5;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--budget-bytes" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --budget-bytes".to_string())?;
                budget_bytes = Some(
                    val.parse::<usize>()
                        .map_err(|_| format!("invalid --budget-bytes '{val}'"))?,
                );
            }
            "--top" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --top".to_string())?;
                top = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --top '{val}'"))?;
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut size-report'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut size-report'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path =
        bundle_path.ok_or_else(|| "taut size-report requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = analyze_bundle_size(&bundle, raw.len(), budget_bytes, top)?;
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

fn analyze_bundle_size(
    bundle: &TautBundle,
    total_bytes: usize,
    budget_bytes: Option<usize>,
    top: usize,
) -> Result<SizeReport, String> {
    let meta_bytes = bundle
        .metadata()
        .encode()
        .map_err(|e| format!("metadata encode error: {e}"))?
        .len();
    let shards_bytes = bundle
        .shards()
        .encode()
        .map_err(|e| format!("shards encode error: {e}"))?
        .len();
    let tools_bytes = bundle
        .tools()
        .encode()
        .map_err(|e| format!("tools encode error: {e}"))?
        .len();
    let vectors_bytes = bundle
        .vectors()
        .encode()
        .map_err(|e| format!("vectors encode error: {e}"))?
        .len();
    let graph_bytes = bundle
        .graph()
        .encode()
        .map_err(|e| format!("graph encode error: {e}"))?
        .len();
    let payload_sum = meta_bytes + shards_bytes + tools_bytes + vectors_bytes + graph_bytes;
    let container_bytes = total_bytes.saturating_sub(payload_sum);

    let pct_of = |b: usize| -> f64 {
        if total_bytes == 0 {
            0.0
        } else {
            (b as f64 / total_bytes as f64) * 100.0
        }
    };

    let sections = vec![
        SectionSize {
            name: "container_header_dir",
            bytes: container_bytes,
            pct: pct_of(container_bytes),
        },
        SectionSize {
            name: "metadata",
            bytes: meta_bytes,
            pct: pct_of(meta_bytes),
        },
        SectionSize {
            name: "shards",
            bytes: shards_bytes,
            pct: pct_of(shards_bytes),
        },
        SectionSize {
            name: "tools",
            bytes: tools_bytes,
            pct: pct_of(tools_bytes),
        },
        SectionSize {
            name: "vectors",
            bytes: vectors_bytes,
            pct: pct_of(vectors_bytes),
        },
        SectionSize {
            name: "graph",
            bytes: graph_bytes,
            pct: pct_of(graph_bytes),
        },
    ];

    let mut top_shards: Vec<HeavyShard> = bundle
        .shards()
        .shards()
        .iter()
        .map(|s| HeavyShard {
            id: s.shard_id,
            bytes: s.prompt.len(),
            tokens: s.token_count,
        })
        .collect();
    top_shards.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.id.cmp(&b.id)));
    top_shards.truncate(top);

    let mut top_tools: Vec<HeavyTool> = bundle
        .tools()
        .tools()
        .iter()
        .map(|t| HeavyTool {
            id: t.tool_id,
            name: t.name.clone(),
            bytes: t.name.len() + t.compact_schema.len(),
        })
        .collect();
    top_tools.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.id.cmp(&b.id)));
    top_tools.truncate(top);

    let failure = budget_bytes.and_then(|lim| {
        if total_bytes > lim {
            Some(format!(
                "bundle size {total_bytes} B exceeds --budget-bytes {lim} B"
            ))
        } else {
            None
        }
    });

    Ok(SizeReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_bytes,
        budget_bytes,
        sections,
        top_shards,
        top_tools,
        passed: failure.is_none(),
        failure,
    })
}

fn render_text(r: &SizeReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "taut size-report: {} v{} | total={} B | idle_context_tokens={} | verdict={}",
        r.bundle_name, r.bundle_version, r.total_bytes, IDLE_CONTEXT_TOKENS, verdict
    );
    for s in &r.sections {
        let _ = writeln!(
            out,
            "  section {:20} {:>7} B ({:>5.1}%)",
            s.name, s.bytes, s.pct
        );
    }
    if !r.top_shards.is_empty() {
        let _ = writeln!(out, "  heaviest shards:");
        for sh in &r.top_shards {
            let _ = writeln!(
                out,
                "    shard#{}: {} B ({} tok)",
                sh.id, sh.bytes, sh.tokens
            );
        }
    }
    if !r.top_tools.is_empty() {
        let _ = writeln!(out, "  heaviest tools:");
        for tl in &r.top_tools {
            let _ = writeln!(out, "    tool#{} ({}): {} B", tl.id, tl.name, tl.bytes);
        }
    }
    if let Some(f) = &r.failure {
        let _ = writeln!(out, "  FAIL: {f}");
    }
    out.trim_end().to_string()
}

fn render_json(r: &SizeReport) -> String {
    let mut out = String::new();
    let budget = match r.budget_bytes {
        Some(b) => b.to_string(),
        None => "null".to_string(),
    };
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"total_bytes\":{},\"budget_bytes\":{},\"idle_context_tokens\":{},\"passed\":{},\"sections\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.total_bytes,
        budget,
        IDLE_CONTEXT_TOKENS,
        r.passed,
    );
    for (idx, s) in r.sections.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"name\":{},\"bytes\":{},\"pct\":{:.2}}}",
            json_str(s.name),
            s.bytes,
            s.pct
        );
    }
    out.push_str("],\"top_shards\":[");
    for (idx, sh) in r.top_shards.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"id\":{},\"bytes\":{},\"tokens\":{}}}",
            sh.id, sh.bytes, sh.tokens
        );
    }
    out.push_str("],\"top_tools\":[");
    for (idx, tl) in r.top_tools.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"id\":{},\"name\":{},\"bytes\":{}}}",
            tl.id,
            json_str(&tl.name),
            tl.bytes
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
    fn usage_mentions_budget_bytes() {
        assert!(TRACE_HINT_OK());
    }

    #[allow(non_snake_case)]
    fn TRACE_HINT_OK() -> bool {
        SIZE_REPORT_USAGE.contains("--budget-bytes")
    }
}
