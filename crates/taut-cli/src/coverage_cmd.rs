use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};
use taut_router::{QuantizedRouter, RouteDecision, RouterConfig};

const COVERAGE_USAGE: &str = "\
USAGE:
    taut coverage <BUNDLE.taut> --corpus <CORPUS> [OPTIONS]

OPTIONS:
    --corpus <FILE>            Query corpus file (TOML with query = \"...\" or plain lines)
    --min-node-coverage <F>    Minimum fraction [0.0..=1.0] of targetable nodes hit (default: 0.0)
    --json                     Emit deterministic JSON coverage report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct CoverageReport {
    bundle_name: String,
    queries_total: usize,
    queries_matched: usize,
    queries_unmatched: usize,
    targetable_nodes: usize,
    hit_nodes: usize,
    node_coverage: f64,
    dead_trigger_count: usize,
    per_node_hits: BTreeMap<u32, usize>,
    uncovered_nodes: Vec<u32>,
    min_node_coverage: f64,
    passed: bool,
}

/// Executes `taut coverage <BUNDLE.taut> --corpus <CORPUS> [OPTIONS]`.
pub fn cmd_coverage(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(COVERAGE_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut corpus_path: Option<PathBuf> = None;
    let mut min_node_coverage: f64 = 0.0;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--corpus" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --corpus".to_string())?;
                corpus_path = Some(PathBuf::from(val));
            }
            "--min-node-coverage" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --min-node-coverage".to_string())?;
                min_node_coverage = val
                    .parse::<f64>()
                    .map_err(|_| format!("invalid --min-node-coverage '{val}'"))?;
                if !(0.0..=1.0).contains(&min_node_coverage) {
                    return Err("--min-node-coverage must be in [0.0, 1.0]".to_string());
                }
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut coverage'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut coverage'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let bpath =
        bundle_path.ok_or_else(|| "taut coverage requires a <BUNDLE.taut> path".to_string())?;
    let cpath = corpus_path.ok_or_else(|| "taut coverage requires --corpus <FILE>".to_string())?;

    let raw = fs::read(&bpath)
        .map_err(|err| format!("failed to read bundle '{}': {err}", bpath.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", bpath.display()))?;

    let corpus_raw = fs::read_to_string(&cpath)
        .map_err(|err| format!("failed to read corpus '{}': {err}", cpath.display()))?;
    let queries = parse_corpus_queries(&corpus_raw);
    if queries.is_empty() {
        return Err(format!("no queries found in corpus '{}'", cpath.display()));
    }

    let report = compute_coverage(&bundle, &queries, min_node_coverage)?;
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

fn parse_corpus_queries(raw: &str) -> Vec<String> {
    let mut queries = Vec::new();
    let mut saw_toml_query = false;

    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with('[') {
            continue;
        }
        if let Some(rest) = t.strip_prefix("query") {
            let rest = rest.trim_start();
            if let Some(val) = rest.strip_prefix('=') {
                let val = val.trim();
                if val.starts_with('"') && val.ends_with('"') && val.len() >= 2 {
                    saw_toml_query = true;
                    queries.push(val[1..val.len() - 1].replace("\\\"", "\""));
                }
            }
        }
    }

    if !saw_toml_query {
        for line in raw.lines() {
            let t = line.trim();
            if !t.is_empty() && !t.starts_with('#') && !t.starts_with('[') && !t.contains('=') {
                queries.push(t.to_string());
            }
        }
    }

    queries
}

fn compute_coverage(
    bundle: &TautBundle,
    queries: &[String],
    min_node_coverage: f64,
) -> Result<CoverageReport, String> {
    let router = QuantizedRouter::from_bundle_with_config(bundle, RouterConfig::default())
        .map_err(|err| format!("failed to initialize local router: {err}"))?;

    let targetable: BTreeSet<u32> = bundle
        .vectors()
        .entries()
        .iter()
        .map(|v| v.target_node_id)
        .collect();

    let mut per_node_hits: BTreeMap<u32, usize> = targetable.iter().map(|&id| (id, 0)).collect();
    let mut queries_matched = 0usize;
    let mut queries_unmatched = 0usize;

    for q in queries {
        let trace = router
            .route_hierarchical_with_trace(q, 3)
            .map_err(|err| format!("routing failed for query '{q}': {err}"))?;
        match trace.final_decision {
            RouteDecision::Matched { target_node_id, .. } => {
                queries_matched += 1;
                *per_node_hits.entry(target_node_id).or_insert(0) += 1;
            }
            _ => {
                queries_unmatched += 1;
            }
        }
    }

    let uncovered_nodes: Vec<u32> = targetable
        .iter()
        .copied()
        .filter(|id| per_node_hits.get(id).copied().unwrap_or(0) == 0)
        .collect();
    let hit_nodes = targetable.len().saturating_sub(uncovered_nodes.len());
    let node_coverage = if targetable.is_empty() {
        1.0
    } else {
        hit_nodes as f64 / targetable.len() as f64
    };
    let uncovered_set: BTreeSet<u32> = uncovered_nodes.iter().copied().collect();
    let dead_trigger_count = bundle
        .vectors()
        .entries()
        .iter()
        .filter(|v| uncovered_set.contains(&v.target_node_id))
        .count();

    let passed = node_coverage + 1e-9 >= min_node_coverage;

    Ok(CoverageReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        queries_total: queries.len(),
        queries_matched,
        queries_unmatched,
        targetable_nodes: targetable.len(),
        hit_nodes,
        node_coverage,
        dead_trigger_count,
        per_node_hits,
        uncovered_nodes,
        min_node_coverage,
        passed,
    })
}

fn render_text(r: &CoverageReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "taut coverage: {} | queries={}/{} matched | nodes={}/{} ({:.1}%) | dead_triggers={} | verdict={}",
        r.bundle_name,
        r.queries_matched,
        r.queries_total,
        r.hit_nodes,
        r.targetable_nodes,
        r.node_coverage * 100.0,
        r.dead_trigger_count,
        verdict
    );
    for (nid, hits) in &r.per_node_hits {
        let _ = writeln!(out, "  node_{nid}: {hits} hit(s)");
    }
    if !r.uncovered_nodes.is_empty() {
        let list: Vec<String> = r
            .uncovered_nodes
            .iter()
            .map(|id| format!("node_{id}"))
            .collect();
        let _ = writeln!(out, "  uncovered nodes: {}", list.join(", "));
    }
    if !r.passed {
        let _ = writeln!(
            out,
            "  FAIL: node coverage {:.1}% is below --min-node-coverage {:.1}%",
            r.node_coverage * 100.0,
            r.min_node_coverage * 100.0
        );
    }
    out.trim_end().to_string()
}

fn render_json(r: &CoverageReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"queries_total\":{},\"queries_matched\":{},\"queries_unmatched\":{},\"targetable_nodes\":{},\"hit_nodes\":{},\"node_coverage\":{:.4},\"dead_trigger_count\":{},\"idle_context_tokens\":{},\"passed\":{},\"uncovered_nodes\":[",
        json_str(&r.bundle_name),
        r.queries_total,
        r.queries_matched,
        r.queries_unmatched,
        r.targetable_nodes,
        r.hit_nodes,
        r.node_coverage,
        r.dead_trigger_count,
        IDLE_CONTEXT_TOKENS,
        r.passed,
    );
    for (idx, nid) in r.uncovered_nodes.iter().enumerate() {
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
    fn parses_corpus_lines() {
        let qs = parse_corpus_queries("refund invoice\n# ignore\ncheck outage\n");
        assert_eq!(qs.len(), 2);
    }
}
