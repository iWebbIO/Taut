use std::cmp::Ordering;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, VectorIndex, IDLE_CONTEXT_TOKENS};
use taut_router::RouterConfig;

use crate::audit_routing_cmd::{
    evaluate_corpus, parse_corpus, resolve_format, AuditThresholds, CorpusEntry, CorpusFormat,
};

const TUNE_ROUTER_USAGE: &str = "\
USAGE:
    taut tune-router <BUNDLE.taut> --corpus <FILE> [OPTIONS]

OPTIONS:
    -c, --corpus <FILE>         Path to labeled query corpus (TSV or JSONL, required)
    --format <auto|tsv|jsonl>   Corpus format (default: auto)
    --confidences <CSV>         Comma-separated candidate min_confidence grid in 0.0..=1.0
                                (default: 0.35,0.45,0.50,0.55,0.65,0.75)
    --margins <CSV>             Comma-separated candidate ambiguity_margin grid in 0.0..=1.0
                                (default: 0.00,0.03,0.05,0.10,0.15)
    --min-accuracy <FLOAT>      Minimum required accuracy in 0.0..=1.0 for qualifying configs
    --max-escape-rate <FLOAT>   Maximum allowed escape-hatch rate in 0.0..=1.0 for qualifying configs
    --top <N>                   Number of top-ranked configurations to display (default: 5)
    --json                      Emit machine-readable JSON sensitivity sweep report
    -h, --help                  Print help information";

const DEFAULT_CONFIDENCES: &[f32] = &[0.35, 0.45, 0.50, 0.55, 0.65, 0.75];
const DEFAULT_MARGINS: &[f32] = &[0.00, 0.03, 0.05, 0.10, 0.15];
const DEFAULT_TOP: usize = 5;

#[derive(Debug, Clone)]
struct SweepPoint {
    min_confidence: f32,
    ambiguity_margin: f32,
    accuracy: f64,
    escape_rate: f64,
    correct: usize,
    incorrect: usize,
    matched_count: usize,
    escape_count: usize,
    meets_constraints: bool,
}

#[derive(Debug, Clone)]
struct TuneRouterReport {
    bundle_name: String,
    bundle_version: String,
    total_queries: usize,
    grid_size: usize,
    qualifying_count: usize,
    baseline_accuracy: f64,
    baseline_escape_rate: f64,
    baseline_meets_constraints: bool,
    recommended: SweepPoint,
    top_candidates: Vec<SweepPoint>,
    constraints_requested: bool,
    passed: bool,
}

/// Executes `taut tune-router <BUNDLE.taut> --corpus <FILE> [OPTIONS]`.
pub fn cmd_tune_router(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(TUNE_ROUTER_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut corpus_path: Option<PathBuf> = None;
    let mut format = CorpusFormat::Auto;
    let mut confidences: Option<Vec<f32>> = None;
    let mut margins: Option<Vec<f32>> = None;
    let mut thresholds = AuditThresholds::default();
    let mut top = DEFAULT_TOP;
    let mut json_mode = false;

    let mut idx = 0usize;
    while idx < args.len() {
        match args[idx].as_str() {
            "-c" | "--corpus" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --corpus".to_string())?;
                corpus_path = Some(PathBuf::from(val));
            }
            "--format" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --format".to_string())?;
                format = match val.to_ascii_lowercase().as_str() {
                    "auto" => CorpusFormat::Auto,
                    "tsv" => CorpusFormat::Tsv,
                    "jsonl" | "ndjson" => CorpusFormat::Jsonl,
                    _ => {
                        return Err(format!(
                            "invalid --format '{val}' (expected auto, tsv, or jsonl)"
                        ));
                    }
                };
            }
            "--confidences" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --confidences".to_string())?;
                confidences = Some(parse_f32_grid("--confidences", val)?);
            }
            "--margins" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --margins".to_string())?;
                margins = Some(parse_f32_grid("--margins", val)?);
            }
            "--min-accuracy" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --min-accuracy".to_string())?;
                thresholds.min_accuracy = Some(parse_unit_f64("--min-accuracy", val)?);
            }
            "--max-escape-rate" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --max-escape-rate".to_string())?;
                thresholds.max_escape_rate = Some(parse_unit_f64("--max-escape-rate", val)?);
            }
            "--top" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --top".to_string())?;
                let parsed = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --top '{val}'"))?;
                if parsed == 0 {
                    return Err("--top must be at least 1".to_string());
                }
                top = parsed;
            }
            "--json" => {
                json_mode = true;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut tune-router'"));
            }
            positional => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{positional}' for 'taut tune-router'"
                    ));
                }
                bundle_path = Some(PathBuf::from(positional));
            }
        }
        idx += 1;
    }

    let bpath = bundle_path.ok_or_else(|| {
        "taut tune-router requires a <BUNDLE.taut> path. Run 'taut tune-router --help'.".to_string()
    })?;
    let cpath = corpus_path.ok_or_else(|| {
        "taut tune-router requires -c/--corpus <FILE>. Run 'taut tune-router --help'.".to_string()
    })?;

    let raw_bundle = fs::read(&bpath)
        .map_err(|err| format!("failed to read bundle '{}': {err}", bpath.display()))?;
    let bundle = TautBundle::decode(&raw_bundle)
        .map_err(|err| format!("invalid bundle '{}': {err}", bpath.display()))?;

    let raw_corpus = fs::read_to_string(&cpath)
        .map_err(|err| format!("failed to read corpus '{}': {err}", cpath.display()))?;
    let resolved_format = resolve_format(format, &cpath, &raw_corpus);
    let entries = parse_corpus(&raw_corpus, resolved_format)
        .map_err(|err| format!("invalid corpus '{}': {err}", cpath.display()))?;

    let conf_grid = confidences.unwrap_or_else(|| DEFAULT_CONFIDENCES.to_vec());
    let margin_grid = margins.unwrap_or_else(|| DEFAULT_MARGINS.to_vec());

    let report = run_sweep(
        &bundle,
        &entries,
        &conf_grid,
        &margin_grid,
        &thresholds,
        top,
    )?;
    let rendered = if json_mode {
        render_json(&report)
    } else {
        render_human(&report)
    };

    if report.passed {
        Ok(rendered)
    } else {
        Err(format!(
            "{rendered}\n\nrouter tuning failed: no configuration in {}-point grid satisfied requested thresholds",
            report.grid_size
        ))
    }
}

fn run_sweep(
    bundle: &TautBundle,
    entries: &[CorpusEntry],
    confidences: &[f32],
    margins: &[f32],
    thresholds: &AuditThresholds,
    top: usize,
) -> Result<TuneRouterReport, String> {
    let baseline = evaluate_corpus(bundle, entries, RouterConfig::default(), thresholds)?;
    let mut points = Vec::with_capacity(confidences.len() * margins.len());

    for &conf in confidences {
        let patched_bundle = clone_bundle_with_min_confidence(bundle, conf)?;
        for &margin in margins {
            let cfg = RouterConfig::new(margin).map_err(|e| e.to_string())?;
            let eval = evaluate_corpus(&patched_bundle, entries, cfg, thresholds)?;
            points.push(SweepPoint {
                min_confidence: conf,
                ambiguity_margin: margin,
                accuracy: eval.accuracy,
                escape_rate: eval.escape_rate,
                correct: eval.correct,
                incorrect: eval.incorrect,
                matched_count: eval.matched_count,
                escape_count: eval.escape_count,
                meets_constraints: eval.passed,
            });
        }
    }

    points.sort_by(compare_sweep_points);

    let qualifying_count = points.iter().filter(|p| p.meets_constraints).count();
    let recommended = points
        .first()
        .cloned()
        .ok_or_else(|| "empty parameter sweep grid".to_string())?;
    let constraints_requested =
        thresholds.min_accuracy.is_some() || thresholds.max_escape_rate.is_some();
    let passed = !constraints_requested || qualifying_count > 0;
    let top_candidates = points.into_iter().take(top).collect();

    Ok(TuneRouterReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_queries: entries.len(),
        grid_size: confidences.len() * margins.len(),
        qualifying_count,
        baseline_accuracy: baseline.accuracy,
        baseline_escape_rate: baseline.escape_rate,
        baseline_meets_constraints: baseline.passed,
        recommended,
        top_candidates,
        constraints_requested,
        passed,
    })
}

fn clone_bundle_with_min_confidence(
    bundle: &TautBundle,
    min_confidence: f32,
) -> Result<TautBundle, String> {
    let mut updated_entries = bundle.vectors().entries().to_vec();
    for entry in &mut updated_entries {
        entry.min_confidence = min_confidence;
    }
    let vector_dim = bundle.vectors().vector_dim();
    let new_vectors = VectorIndex::new(vector_dim, updated_entries)
        .map_err(|err| format!("failed to build candidate vector index: {err}"))?;
    TautBundle::new(
        bundle.metadata().clone(),
        bundle.entry_node_id(),
        bundle.shards().clone(),
        bundle.tools().clone(),
        new_vectors,
        bundle.graph().clone(),
    )
    .map_err(|err| format!("failed to build candidate bundle: {err}"))
}

fn compare_sweep_points(a: &SweepPoint, b: &SweepPoint) -> Ordering {
    b.meets_constraints
        .cmp(&a.meets_constraints)
        .then_with(|| {
            b.accuracy
                .partial_cmp(&a.accuracy)
                .unwrap_or(Ordering::Equal)
        })
        .then_with(|| {
            a.escape_rate
                .partial_cmp(&b.escape_rate)
                .unwrap_or(Ordering::Equal)
        })
        .then_with(|| {
            b.min_confidence
                .partial_cmp(&a.min_confidence)
                .unwrap_or(Ordering::Equal)
        })
        .then_with(|| {
            b.ambiguity_margin
                .partial_cmp(&a.ambiguity_margin)
                .unwrap_or(Ordering::Equal)
        })
}

fn parse_f32_grid(flag: &str, raw: &str) -> Result<Vec<f32>, String> {
    let mut vals = Vec::new();
    for part in raw.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed = trimmed
            .parse::<f32>()
            .map_err(|_| format!("invalid float '{trimmed}' in {flag}"))?;
        if !parsed.is_finite() || !(0.0..=1.0).contains(&parsed) {
            return Err(format!(
                "value {parsed} in {flag} must be finite and within 0.0..=1.0"
            ));
        }
        vals.push(parsed);
    }
    if vals.is_empty() {
        return Err(format!("{flag} must contain at least one value"));
    }
    Ok(vals)
}

fn parse_unit_f64(flag: &str, raw: &str) -> Result<f64, String> {
    let parsed = raw
        .parse::<f64>()
        .map_err(|_| format!("invalid {flag} '{raw}'"))?;
    if !parsed.is_finite() || !(0.0..=1.0).contains(&parsed) {
        return Err(format!("{flag} must be finite and within 0.0..=1.0"));
    }
    Ok(parsed)
}

fn render_human(report: &TuneRouterReport) -> String {
    let mut out = String::new();
    let verdict = if report.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "Taut Router Sensitivity Sweep [{verdict}] - {} v{}",
        report.bundle_name, report.bundle_version
    );
    let _ = writeln!(
        out,
        "Corpus: {} queries | Grid: {} configs ({} qualifying) | idle_context_tokens={}, routing_llm_tokens=0",
        report.total_queries,
        report.grid_size,
        report.qualifying_count,
        IDLE_CONTEXT_TOKENS
    );
    let _ = writeln!(
        out,
        "Baseline: accuracy={:.1}%, escape_rate={:.1}%, meets_constraints={}",
        report.baseline_accuracy * 100.0,
        report.baseline_escape_rate * 100.0,
        report.baseline_meets_constraints
    );
    let rec = &report.recommended;
    let _ = writeln!(
        out,
        "Recommended: min_confidence={:.2}, ambiguity_margin={:.2} -> accuracy={:.1}% ({}/{}), escape_rate={:.1}%",
        rec.min_confidence,
        rec.ambiguity_margin,
        rec.accuracy * 100.0,
        rec.correct,
        report.total_queries,
        rec.escape_rate * 100.0
    );
    let _ = writeln!(
        out,
        "Apply hint: taut patch <BUNDLE.taut> -o <OUT.taut> --min-confidence {:.2}",
        rec.min_confidence
    );
    let _ = writeln!(out, "Top Candidates:");
    for (idx, p) in report.top_candidates.iter().enumerate() {
        let status = if p.meets_constraints { "OK" } else { "MISS" };
        let _ = writeln!(
            out,
            "  #{rank} [{status}] min_confidence={:.2} margin={:.2} | accuracy={:.1}% ({}/{}) escape_rate={:.1}% (matched={}, escaped={})",
            p.min_confidence,
            p.ambiguity_margin,
            p.accuracy * 100.0,
            p.correct,
            report.total_queries,
            p.escape_rate * 100.0,
            p.matched_count,
            p.escape_count,
            rank = idx + 1,
        );
    }
    out.trim_end_matches('\n').to_string()
}

fn render_json(report: &TuneRouterReport) -> String {
    let mut out = String::new();
    out.push('{');
    let _ = write!(
        out,
        "\"bundle_name\":{},\"bundle_version\":{},\"passed\":{},\"constraints_requested\":{},\"total_queries\":{},\"grid_size\":{},\"qualifying_count\":{},\"idle_context_tokens\":{},\"routing_llm_tokens\":0,\"baseline\":{{\"accuracy\":{:.6},\"escape_rate\":{:.6},\"meets_constraints\":{}}},\"recommended\":{},\"top_candidates\":[",
        json_str(&report.bundle_name),
        json_str(&report.bundle_version),
        report.passed,
        report.constraints_requested,
        report.total_queries,
        report.grid_size,
        report.qualifying_count,
        IDLE_CONTEXT_TOKENS,
        report.baseline_accuracy,
        report.baseline_escape_rate,
        report.baseline_meets_constraints,
        sweep_point_json(&report.recommended),
    );
    for (idx, p) in report.top_candidates.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&sweep_point_json(p));
    }
    out.push_str("]}");
    out
}

fn sweep_point_json(p: &SweepPoint) -> String {
    format!(
        "{{\"min_confidence\":{:.4},\"ambiguity_margin\":{:.4},\"accuracy\":{:.6},\"escape_rate\":{:.6},\"correct\":{},\"incorrect\":{},\"matched_count\":{},\"escape_count\":{},\"meets_constraints\":{}}}",
        p.min_confidence,
        p.ambiguity_margin,
        p.accuracy,
        p.escape_rate,
        p.correct,
        p.incorrect,
        p.matched_count,
        p.escape_count,
        p.meets_constraints
    )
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
    fn parses_valid_grid_and_rejects_out_of_range() {
        let grid = parse_f32_grid("--confidences", "0.40, 0.55, 0.70").expect("valid grid");
        assert_eq!(grid.len(), 3);
        assert!((grid[0] - 0.40).abs() < 1e-6);

        let err = parse_f32_grid("--margins", "0.05,1.5").expect_err("out-of-range must fail");
        assert!(err.contains("0.0..=1.0"));
    }

    #[test]
    fn ranking_prefers_qualifying_then_accuracy_then_lower_escape_then_stricter_thresholds() {
        let mut pts = [
            SweepPoint {
                min_confidence: 0.40,
                ambiguity_margin: 0.00,
                accuracy: 0.90,
                escape_rate: 0.20,
                correct: 9,
                incorrect: 1,
                matched_count: 8,
                escape_count: 2,
                meets_constraints: true,
            },
            SweepPoint {
                min_confidence: 0.60,
                ambiguity_margin: 0.05,
                accuracy: 0.90,
                escape_rate: 0.20,
                correct: 9,
                incorrect: 1,
                matched_count: 8,
                escape_count: 2,
                meets_constraints: true,
            },
            SweepPoint {
                min_confidence: 0.50,
                ambiguity_margin: 0.05,
                accuracy: 1.00,
                escape_rate: 0.50,
                correct: 10,
                incorrect: 0,
                matched_count: 5,
                escape_count: 5,
                meets_constraints: false,
            },
        ];
        pts.sort_by(compare_sweep_points);
        assert!(pts[0].meets_constraints);
        assert!((pts[0].min_confidence - 0.60).abs() < 1e-6);
        assert!(!pts[2].meets_constraints);
    }
}
