use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};

const CONFIDENCE_HIST_USAGE: &str = "\
USAGE:
    taut confidence-hist <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --bins <N>                 Number of equal-width bins over [0.0, 1.0] (default: 5, range: 1..=20)
    --json                     Emit deterministic JSON confidence histogram report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct HistBin {
    low: f32,
    high: f32,
    count: usize,
}

#[derive(Debug, Clone)]
struct ConfidenceHistReport {
    bundle_name: String,
    bundle_version: String,
    vector_count: usize,
    min_threshold: f32,
    median_threshold: f32,
    max_threshold: f32,
    mean_threshold: f32,
    bins: Vec<HistBin>,
}

/// Executes `taut confidence-hist <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_confidence_hist(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(CONFIDENCE_HIST_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut bin_count = 5usize;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--bins" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --bins".to_string())?;
                let parsed = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --bins '{val}'"))?;
                if !(1..=20).contains(&parsed) {
                    return Err("--bins must be between 1 and 20".to_string());
                }
                bin_count = parsed;
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!(
                    "unknown option '{flag}' for 'taut confidence-hist'"
                ));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut confidence-hist'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path = bundle_path
        .ok_or_else(|| "taut confidence-hist requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_histogram(&bundle, bin_count);
    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn build_histogram(bundle: &TautBundle, bin_count: usize) -> ConfidenceHistReport {
    let mut values: Vec<f32> = bundle
        .vectors()
        .entries()
        .iter()
        .map(|v| v.min_confidence.clamp(0.0, 1.0))
        .collect();
    values.sort_by(|a, b| a.total_cmp(b));

    let width = 1.0f32 / (bin_count as f32);
    let mut counts = vec![0usize; bin_count];
    for &v in &values {
        let mut idx = (v / width).floor() as usize;
        if idx >= bin_count {
            idx = bin_count - 1;
        }
        counts[idx] += 1;
    }

    let bins = (0..bin_count)
        .map(|idx| HistBin {
            low: (idx as f32) * width,
            high: if idx + 1 == bin_count {
                1.0
            } else {
                ((idx + 1) as f32) * width
            },
            count: counts[idx],
        })
        .collect();

    let (min_t, median_t, max_t, mean_t) = if values.is_empty() {
        (0.0, 0.0, 0.0, 0.0)
    } else {
        let min_v = values[0];
        let max_v = values[values.len() - 1];
        let mid = values.len() / 2;
        let med_v = if values.len() % 2 == 1 {
            values[mid]
        } else {
            (values[mid - 1] + values[mid]) / 2.0
        };
        let sum: f32 = values.iter().copied().sum();
        (min_v, med_v, max_v, sum / (values.len() as f32))
    };

    ConfidenceHistReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        vector_count: values.len(),
        min_threshold: min_t,
        median_threshold: median_t,
        max_threshold: max_t,
        mean_threshold: mean_t,
        bins,
    }
}

fn render_text(r: &ConfidenceHistReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "taut confidence-hist: {} v{} | vectors={} | min={:.3} | median={:.3} | mean={:.3} | max={:.3} | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.vector_count,
        r.min_threshold,
        r.median_threshold,
        r.mean_threshold,
        r.max_threshold,
        IDLE_CONTEXT_TOKENS
    );
    for b in &r.bins {
        let bar = "#".repeat(b.count.min(40));
        let _ = writeln!(out, "  [{:.2}, {:.2}] {:>4} {bar}", b.low, b.high, b.count);
    }
    out.trim_end().to_string()
}

fn render_json(r: &ConfidenceHistReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"vector_count\":{},\"min_threshold\":{:.4},\"median_threshold\":{:.4},\"mean_threshold\":{:.4},\"max_threshold\":{:.4},\"idle_context_tokens\":{},\"bins\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.vector_count,
        r.min_threshold,
        r.median_threshold,
        r.mean_threshold,
        r.max_threshold,
        IDLE_CONTEXT_TOKENS
    );
    for (idx, b) in r.bins.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"low\":{:.4},\"high\":{:.4},\"count\":{}}}",
            b.low, b.high, b.count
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
    fn json_str_escapes_control_chars() {
        assert_eq!(json_str("x\ny"), "\"x\\ny\"");
    }
}
