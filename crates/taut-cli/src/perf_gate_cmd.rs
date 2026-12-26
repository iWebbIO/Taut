use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};
use taut_router::{QuantizedRouter, RouterConfig};

const PERF_GATE_USAGE: &str = "\
USAGE:
    taut perf-gate <BUNDLE.taut> --corpus <CORPUS> [OPTIONS]

OPTIONS:
    --corpus <FILE>            Path to routing corpus (.toml or plain-text queries)
    --iterations <N>           Number of timed passes over corpus (default: 5)
    --max-p99-us <N>           Maximum allowed p99 routing latency in microseconds
    --max-bundle-kb <N>        Maximum allowed bundle size in KiB (ceil)
    --json                     Emit deterministic JSON performance gate report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct PerfGateReport {
    bundle_name: String,
    bundle_version: String,
    bundle_bytes: usize,
    bundle_kb: usize,
    query_count: usize,
    sample_count: usize,
    p50_us: u64,
    p95_us: u64,
    p99_us: u64,
    max_us: u64,
    mean_us: f64,
    max_p99_us: Option<u64>,
    max_bundle_kb: Option<usize>,
    passed: bool,
    failures: Vec<String>,
}

/// Executes `taut perf-gate <BUNDLE.taut> --corpus <CORPUS> [OPTIONS]`.
pub fn cmd_perf_gate(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(PERF_GATE_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut corpus_path: Option<PathBuf> = None;
    let mut iterations: usize = 5;
    let mut max_p99_us: Option<u64> = None;
    let mut max_bundle_kb: Option<usize> = None;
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
            "--iterations" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --iterations".to_string())?;
                iterations = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --iterations '{val}'"))?;
                if iterations == 0 {
                    return Err("--iterations must be >= 1".to_string());
                }
            }
            "--max-p99-us" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-p99-us".to_string())?;
                max_p99_us = Some(
                    val.parse::<u64>()
                        .map_err(|_| format!("invalid --max-p99-us '{val}'"))?,
                );
            }
            "--max-bundle-kb" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-bundle-kb".to_string())?;
                max_bundle_kb = Some(
                    val.parse::<usize>()
                        .map_err(|_| format!("invalid --max-bundle-kb '{val}'"))?,
                );
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut perf-gate'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut perf-gate'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let bpath =
        bundle_path.ok_or_else(|| "taut perf-gate requires a <BUNDLE.taut> path".to_string())?;
    let cpath =
        corpus_path.ok_or_else(|| "taut perf-gate requires --corpus <CORPUS>".to_string())?;

    let raw =
        fs::read(&bpath).map_err(|err| format!("failed to read '{}': {err}", bpath.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", bpath.display()))?;

    let corpus_raw = fs::read_to_string(&cpath)
        .map_err(|err| format!("failed to read corpus '{}': {err}", cpath.display()))?;
    let queries = parse_corpus_queries(&corpus_raw);
    if queries.is_empty() {
        return Err(format!("no queries found in corpus '{}'", cpath.display()));
    }

    let report = run_perf_gate(
        &bundle,
        raw.len(),
        &queries,
        iterations,
        max_p99_us,
        max_bundle_kb,
    )?;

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

fn percentile_us(sorted: &[u64], pct: usize) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = ((sorted.len() - 1) * pct) / 100;
    sorted[idx]
}

fn run_perf_gate(
    bundle: &TautBundle,
    bundle_bytes: usize,
    queries: &[String],
    iterations: usize,
    max_p99_us: Option<u64>,
    max_bundle_kb: Option<usize>,
) -> Result<PerfGateReport, String> {
    let router = QuantizedRouter::from_bundle_with_config(bundle, RouterConfig::default())
        .map_err(|err| format!("failed to initialize local router: {err}"))?;

    // Warmup pass
    for q in queries {
        let _ = router.route(q);
    }

    let mut samples_us = Vec::with_capacity(queries.len() * iterations);
    for _ in 0..iterations {
        for q in queries {
            let t0 = Instant::now();
            let _ = router.route(q);
            samples_us.push(t0.elapsed().as_micros() as u64);
        }
    }

    samples_us.sort_unstable();
    let p50_us = percentile_us(&samples_us, 50);
    let p95_us = percentile_us(&samples_us, 95);
    let p99_us = percentile_us(&samples_us, 99);
    let max_us = samples_us.last().copied().unwrap_or(0);
    let sum_us: u64 = samples_us.iter().copied().sum();
    let mean_us = if samples_us.is_empty() {
        0.0
    } else {
        sum_us as f64 / samples_us.len() as f64
    };

    let bundle_kb = bundle_bytes.div_ceil(1024);
    let mut failures = Vec::new();
    if let Some(lim) = max_p99_us {
        if p99_us > lim {
            failures.push(format!("p99_us {p99_us} > --max-p99-us {lim}"));
        }
    }
    if let Some(lim) = max_bundle_kb {
        if bundle_kb > lim {
            failures.push(format!("bundle_kb {bundle_kb} > --max-bundle-kb {lim}"));
        }
    }

    let passed = failures.is_empty();
    Ok(PerfGateReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        bundle_bytes,
        bundle_kb,
        query_count: queries.len(),
        sample_count: samples_us.len(),
        p50_us,
        p95_us,
        p99_us,
        max_us,
        mean_us,
        max_p99_us,
        max_bundle_kb,
        passed,
        failures,
    })
}

fn render_text(r: &PerfGateReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "taut perf-gate: {} v{} | size={} B ({} KiB) | queries={} samples={} | p50={}us p95={}us p99={}us max={}us mean={:.1}us | verdict={}",
        r.bundle_name,
        r.bundle_version,
        r.bundle_bytes,
        r.bundle_kb,
        r.query_count,
        r.sample_count,
        r.p50_us,
        r.p95_us,
        r.p99_us,
        r.max_us,
        r.mean_us,
        verdict
    );
    if let Some(lim) = r.max_p99_us {
        let _ = writeln!(out, "  gate --max-p99-us: {lim}us");
    }
    if let Some(lim) = r.max_bundle_kb {
        let _ = writeln!(out, "  gate --max-bundle-kb: {lim} KiB");
    }
    for f in &r.failures {
        let _ = writeln!(out, "  FAIL: {f}");
    }
    out.trim_end().to_string()
}

fn render_json(r: &PerfGateReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"bundle_bytes\":{},\"bundle_kb\":{},\"query_count\":{},\"sample_count\":{},\"p50_us\":{},\"p95_us\":{},\"p99_us\":{},\"max_us\":{},\"mean_us\":{:.2},\"idle_context_tokens\":{},\"passed\":{},\"failures\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.bundle_bytes,
        r.bundle_kb,
        r.query_count,
        r.sample_count,
        r.p50_us,
        r.p95_us,
        r.p99_us,
        r.max_us,
        r.mean_us,
        IDLE_CONTEXT_TOKENS,
        r.passed,
    );
    for (idx, f) in r.failures.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&json_str(f));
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
    fn percentile_computes_expected_indices() {
        let vals = vec![10, 20, 30, 40, 50, 60, 70, 80, 90, 100];
        assert_eq!(percentile_us(&vals, 50), 50);
        assert_eq!(percentile_us(&vals, 99), 90);
    }
}
