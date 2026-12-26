use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS, MAX_TOOLS_PER_NODE};

const SCORECARD_USAGE: &str = "\
USAGE:
    taut scorecard <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --min-score <N>            Minimum health score (0..=100) required to pass (default: 80)
    --json                     Emit deterministic JSON health scorecard
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct DimensionScore {
    name: &'static str,
    earned: u32,
    possible: u32,
    detail: String,
}

#[derive(Debug, Clone)]
struct ScorecardReport {
    bundle_name: String,
    bundle_version: String,
    total_score: u32,
    grade: &'static str,
    min_score: u32,
    passed: bool,
    dimensions: Vec<DimensionScore>,
}

/// Executes `taut scorecard <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_scorecard(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(SCORECARD_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut min_score: u32 = 80;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--min-score" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --min-score".to_string())?;
                min_score = val
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --min-score '{val}'"))?;
                if min_score > 100 {
                    return Err("--min-score must be in 0..=100".to_string());
                }
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut scorecard'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut scorecard'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path =
        bundle_path.ok_or_else(|| "taut scorecard requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = score_bundle(&bundle, min_score);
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

fn grade_for(score: u32) -> &'static str {
    match score {
        90..=100 => "A",
        80..=89 => "B",
        70..=79 => "C",
        60..=69 => "D",
        _ => "F",
    }
}

fn score_bundle(bundle: &TautBundle, min_score: u32) -> ScorecardReport {
    let sum = bundle.summary();
    let mut dims = Vec::with_capacity(6);

    // 1. Integrity (20 pts)
    let integrity_ok = bundle.validate().is_ok();
    dims.push(DimensionScore {
        name: "integrity",
        earned: if integrity_ok { 20 } else { 0 },
        possible: 20,
        detail: if integrity_ok {
            "CRC32 decode and cross-section invariants verified".to_string()
        } else {
            "bundle validation failed".to_string()
        },
    });

    // 2. Zero-idle compliance (20 pts)
    let zero_idle_ok = sum.idle_context_tokens == 0 && IDLE_CONTEXT_TOKENS == 0;
    dims.push(DimensionScore {
        name: "zero_idle",
        earned: if zero_idle_ok { 20 } else { 0 },
        possible: 20,
        detail: format!("idle_context_tokens={}", sum.idle_context_tokens),
    });

    // 3. Token efficiency (20 pts)
    let tok_pts = if sum.max_shard_tokens <= 300 {
        20
    } else if sum.max_shard_tokens <= 450 {
        15
    } else if sum.max_shard_tokens <= 512 {
        10
    } else {
        0
    };
    dims.push(DimensionScore {
        name: "token_efficiency",
        earned: tok_pts,
        possible: 20,
        detail: format!("max_shard_tokens={}", sum.max_shard_tokens),
    });

    // 4. Graph hygiene (15 pts)
    let entry_ok = bundle
        .graph()
        .nodes()
        .iter()
        .any(|n| n.node_id == sum.entry_node_id);
    let tools_capped = sum.max_tools_per_node <= MAX_TOOLS_PER_NODE;
    let non_empty_graph = !bundle.graph().nodes().is_empty();
    let graph_pts = if entry_ok && tools_capped && non_empty_graph {
        15
    } else if non_empty_graph {
        8
    } else {
        0
    };
    dims.push(DimensionScore {
        name: "graph_hygiene",
        earned: graph_pts,
        possible: 15,
        detail: format!(
            "nodes={}, max_tools_per_node={}, entry_ok={entry_ok}",
            sum.node_count, sum.max_tools_per_node
        ),
    });

    // 5. Schema strictness (15 pts)
    let mut seen_names = BTreeSet::new();
    let mut bad_schemas = 0usize;
    let mut dup_names = 0usize;
    for t in bundle.tools().tools() {
        if !seen_names.insert(t.name.as_str()) {
            dup_names += 1;
        }
        let ok_schema = std::str::from_utf8(&t.compact_schema)
            .map(|s| {
                let st = s.trim();
                !st.is_empty() && st.starts_with('{') && st.ends_with('}')
            })
            .unwrap_or(false);
        if !ok_schema {
            bad_schemas += 1;
        }
    }
    let schema_pts = if bad_schemas == 0 && dup_names == 0 {
        15
    } else if bad_schemas <= 1 && dup_names == 0 {
        10
    } else {
        0
    };
    dims.push(DimensionScore {
        name: "schema_strictness",
        earned: schema_pts,
        possible: 15,
        detail: format!(
            "tools={}, bad_schemas={bad_schemas}, duplicate_names={dup_names}",
            sum.tool_count
        ),
    });

    // 6. Quantization quality (10 pts)
    let vecs = bundle.vectors().entries();
    let zero_vecs = vecs
        .iter()
        .filter(|v| v.values.iter().all(|&b| b == 0))
        .count();
    let quant_pts = if !vecs.is_empty() && sum.vector_dim >= 32 && zero_vecs == 0 {
        10
    } else if !vecs.is_empty() && zero_vecs == 0 {
        6
    } else {
        0
    };
    dims.push(DimensionScore {
        name: "quantization_quality",
        earned: quant_pts,
        possible: 10,
        detail: format!(
            "vectors={}, dim={}, zero_vectors={zero_vecs}",
            vecs.len(),
            sum.vector_dim
        ),
    });

    let total_score: u32 = dims.iter().map(|d| d.earned).sum();
    ScorecardReport {
        bundle_name: sum.bundle_name,
        bundle_version: sum.bundle_version,
        total_score,
        grade: grade_for(total_score),
        min_score,
        passed: total_score >= min_score,
        dimensions: dims,
    }
}

fn render_text(r: &ScorecardReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "taut scorecard: {} v{} | score={}/100 (grade {}) | min={} | verdict={}",
        r.bundle_name, r.bundle_version, r.total_score, r.grade, r.min_score, verdict
    );
    for d in &r.dimensions {
        let _ = writeln!(
            out,
            "  {:20} {:>2}/{:<2}  {}",
            d.name, d.earned, d.possible, d.detail
        );
    }
    out.trim_end().to_string()
}

fn render_json(r: &ScorecardReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"total_score\":{},\"grade\":{},\"min_score\":{},\"idle_context_tokens\":{},\"passed\":{},\"dimensions\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.total_score,
        json_str(r.grade),
        r.min_score,
        IDLE_CONTEXT_TOKENS,
        r.passed,
    );
    for (idx, d) in r.dimensions.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"name\":{},\"earned\":{},\"possible\":{},\"detail\":{}}}",
            json_str(d.name),
            d.earned,
            d.possible,
            json_str(&d.detail),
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
    fn grade_boundaries_are_consistent() {
        assert_eq!(grade_for(100), "A");
        assert_eq!(grade_for(90), "A");
        assert_eq!(grade_for(85), "B");
        assert_eq!(grade_for(72), "C");
        assert_eq!(grade_for(61), "D");
        assert_eq!(grade_for(40), "F");
    }
}
