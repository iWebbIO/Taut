use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};
use taut_router::{cosine_similarity_f32, quantized_dot_slices, FeatureEncoder};

use crate::audit_routing_cmd::{parse_corpus, resolve_format, CorpusFormat};

const QUANT_AUDIT_USAGE: &str = "\
USAGE:
    taut quant-audit <BUNDLE.taut> --corpus <FILE> [OPTIONS]

OPTIONS:
    -c, --corpus <FILE>      Path to query corpus (TSV or JSONL, required)
    --dims <D1,D2,...>       Comma-separated vector dimensions to sweep (default: 64,128,256)
    --max-drift <FLOAT>      Fail if native max quantization cosine drift exceeds threshold in [0.0, 1.0]
    --json                   Emit deterministic JSON quantization sensitivity report
    -h, --help               Print help information";

#[derive(Debug, Clone)]
struct DimAuditRow {
    dim: u16,
    is_bundle_dim: bool,
    projected_vector_bytes: usize,
    delta_vector_bytes: isize,
    mean_snr_db: f64,
    min_snr_db: f64,
    mean_cosine_drift: f64,
    max_cosine_drift: f64,
}

#[derive(Debug, Clone)]
struct QuantAuditReport {
    bundle_name: String,
    bundle_version: String,
    bundle_dim: u16,
    vector_count: usize,
    bundle_vector_bytes: usize,
    corpus_queries: usize,
    native_mean_score_drift: f64,
    native_max_score_drift: f64,
    max_drift_limit: Option<f64>,
    passed: bool,
    dims: Vec<DimAuditRow>,
}

/// Executes `taut quant-audit <BUNDLE.taut> --corpus <FILE> [OPTIONS]`.
pub fn cmd_quant_audit(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(QUANT_AUDIT_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut corpus_path: Option<PathBuf> = None;
    let mut dims: Vec<u16> = vec![64, 128, 256];
    let mut max_drift: Option<f64> = None;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "-c" | "--corpus" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --corpus".to_string())?;
                corpus_path = Some(PathBuf::from(val));
            }
            "--dims" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --dims".to_string())?;
                dims = parse_dims(val)?;
            }
            "--max-drift" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-drift".to_string())?;
                let parsed = val
                    .parse::<f64>()
                    .map_err(|_| format!("invalid --max-drift '{val}'"))?;
                if !(0.0..=1.0).contains(&parsed) {
                    return Err("--max-drift must be in [0.0, 1.0]".to_string());
                }
                max_drift = Some(parsed);
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut quant-audit'"));
            }
            positional => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{positional}' for 'taut quant-audit'"
                    ));
                }
                bundle_path = Some(PathBuf::from(positional));
            }
        }
        i += 1;
    }

    let bpath = bundle_path
        .ok_or_else(|| "taut quant-audit requires a <BUNDLE.taut> file path".to_string())?;
    let cpath = corpus_path.ok_or_else(|| {
        "taut quant-audit requires --corpus <FILE>. Run 'taut quant-audit --help'.".to_string()
    })?;

    let raw_bundle = fs::read(&bpath)
        .map_err(|err| format!("failed to read bundle '{}': {err}", bpath.display()))?;
    let bundle = TautBundle::decode(&raw_bundle)
        .map_err(|err| format!("invalid bundle '{}': {err}", bpath.display()))?;

    let raw_corpus = fs::read_to_string(&cpath)
        .map_err(|err| format!("failed to read corpus '{}': {err}", cpath.display()))?;
    let fmt = resolve_format(CorpusFormat::Auto, &cpath, &raw_corpus);
    let entries = parse_corpus(&raw_corpus, fmt)?;
    if entries.is_empty() {
        return Err("corpus contains zero entries".to_string());
    }

    let queries: Vec<&str> = entries.iter().map(|e| e.query.as_str()).collect();
    let report = analyze_quantization(&bundle, &queries, &dims, max_drift)?;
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

fn parse_dims(raw: &str) -> Result<Vec<u16>, String> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let d = trimmed
            .parse::<u16>()
            .map_err(|_| format!("invalid dimension '{trimmed}' in --dims"))?;
        if d == 0 {
            return Err("vector dimension in --dims must be >= 1".to_string());
        }
        if !out.contains(&d) {
            out.push(d);
        }
    }
    if out.is_empty() {
        return Err("--dims must specify at least one valid dimension".to_string());
    }
    Ok(out)
}

fn compute_snr_db(orig: &[f32], dequant: &[f32]) -> f64 {
    let mut signal_pow = 0.0f64;
    let mut noise_pow = 0.0f64;
    for (&a, &b) in orig.iter().zip(dequant.iter()) {
        let af = a as f64;
        let diff = af - (b as f64);
        signal_pow += af * af;
        noise_pow += diff * diff;
    }
    if signal_pow <= 1e-12 {
        return 0.0;
    }
    if noise_pow <= 1e-12 {
        return 99.0;
    }
    10.0 * (signal_pow / noise_pow).log10()
}

fn analyze_quantization(
    bundle: &TautBundle,
    queries: &[&str],
    candidate_dims: &[u16],
    max_drift_limit: Option<f64>,
) -> Result<QuantAuditReport, String> {
    let vec_index = bundle.vectors();
    let bundle_dim = vec_index.vector_dim();
    let vector_count = vec_index.entries().len();
    // Per-entry binary overhead in VectorIndex is 18 bytes + vector_dim bytes (plus 6-byte section header).
    let per_entry_overhead = 18usize;
    let section_header_bytes = 6usize;
    let bundle_vector_bytes =
        section_header_bytes + vector_count * (per_entry_overhead + bundle_dim as usize);

    // Measure native score drift between f32 cosine(query_f32, dequant_entry) and int8 quantized_dot.
    let native_encoder = FeatureEncoder::new(bundle_dim)
        .map_err(|err| format!("failed to initialize native encoder: {err}"))?;
    let mut score_drifts: Vec<f64> = Vec::new();
    for q in queries {
        let q_f32 = native_encoder.encode_f32(q);
        let q_quant = native_encoder.encode_quantized(q);
        for entry in vec_index.entries() {
            let entry_f32: Vec<f32> = entry
                .values
                .iter()
                .map(|&v| (v as f32) * entry.scale)
                .collect();
            let cos_f32 = cosine_similarity_f32(&q_f32, &entry_f32).unwrap_or(0.0) as f64;
            let q_dot =
                quantized_dot_slices(&q_quant.values, q_quant.scale, &entry.values, entry.scale)
                    .unwrap_or(0.0) as f64;
            score_drifts.push((cos_f32 - q_dot).abs());
        }
    }

    let native_mean_score_drift = if score_drifts.is_empty() {
        0.0
    } else {
        score_drifts.iter().sum::<f64>() / score_drifts.len() as f64
    };
    let native_max_score_drift = score_drifts.iter().copied().fold(0.0f64, |a, b| a.max(b));

    let mut dim_rows = Vec::with_capacity(candidate_dims.len());
    for &dim in candidate_dims {
        let enc = FeatureEncoder::new(dim)
            .map_err(|err| format!("failed to initialize encoder for dim={dim}: {err}"))?;
        let mut snr_sum = 0.0f64;
        let mut min_snr = f64::INFINITY;
        let mut drift_sum = 0.0f64;
        let mut max_drift = 0.0f64;

        for q in queries {
            let orig = enc.encode_f32(q);
            let quant = enc.encode_quantized(q);
            let dequant = quant.dequantize();
            let snr = compute_snr_db(&orig, &dequant);
            let cos = cosine_similarity_f32(&orig, &dequant).unwrap_or(1.0) as f64;
            let drift = (1.0 - cos).abs();

            snr_sum += snr;
            if snr < min_snr {
                min_snr = snr;
            }
            drift_sum += drift;
            if drift > max_drift {
                max_drift = drift;
            }
        }

        let n = queries.len().max(1) as f64;
        let projected_vector_bytes =
            section_header_bytes + vector_count * (per_entry_overhead + dim as usize);
        let delta_vector_bytes = projected_vector_bytes as isize - bundle_vector_bytes as isize;

        dim_rows.push(DimAuditRow {
            dim,
            is_bundle_dim: dim == bundle_dim,
            projected_vector_bytes,
            delta_vector_bytes,
            mean_snr_db: snr_sum / n,
            min_snr_db: if min_snr.is_finite() { min_snr } else { 0.0 },
            mean_cosine_drift: drift_sum / n,
            max_cosine_drift: max_drift,
        });
    }

    let passed = max_drift_limit
        .map(|lim| native_max_score_drift <= lim)
        .unwrap_or(true);

    Ok(QuantAuditReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        bundle_dim,
        vector_count,
        bundle_vector_bytes,
        corpus_queries: queries.len(),
        native_mean_score_drift,
        native_max_score_drift,
        max_drift_limit,
        passed,
        dims: dim_rows,
    })
}

fn render_text(r: &QuantAuditReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "taut quant-audit: {} v{} | native_dim={} | vectors={} ({}B) | queries={} | verdict={}",
        r.bundle_name,
        r.bundle_version,
        r.bundle_dim,
        r.vector_count,
        r.bundle_vector_bytes,
        r.corpus_queries,
        verdict
    );
    let _ = writeln!(
        out,
        "  native_score_drift: mean={:.6} max={:.6} | idle_tokens={} routing_llm_tokens=0",
        r.native_mean_score_drift, r.native_max_score_drift, IDLE_CONTEXT_TOKENS
    );
    out.push_str("  dimension_sweep:\n");
    for row in &r.dims {
        let marker = if row.is_bundle_dim { " *" } else { "" };
        let _ = writeln!(
            out,
            "    - dim={:<4} bytes={:<6} (delta={:+}) mean_snr={:.2}dB min_snr={:.2}dB mean_drift={:.6} max_drift={:.6}{}",
            row.dim,
            row.projected_vector_bytes,
            row.delta_vector_bytes,
            row.mean_snr_db,
            row.min_snr_db,
            row.mean_cosine_drift,
            row.max_cosine_drift,
            marker
        );
    }
    out.trim_end().to_string()
}

fn render_json(r: &QuantAuditReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"bundle_dim\":{},\"vector_count\":{},\"bundle_vector_bytes\":{},\"corpus_queries\":{},\"native_mean_score_drift\":{:.6},\"native_max_score_drift\":{:.6},\"max_drift_limit\":",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.bundle_dim,
        r.vector_count,
        r.bundle_vector_bytes,
        r.corpus_queries,
        r.native_mean_score_drift,
        r.native_max_score_drift,
    );
    match r.max_drift_limit {
        Some(lim) => {
            let _ = write!(out, "{lim:.6}");
        }
        None => out.push_str("null"),
    }
    let _ = write!(
        out,
        ",\"passed\":{},\"idle_context_tokens\":{},\"routing_llm_tokens\":0,\"dims\":[",
        r.passed, IDLE_CONTEXT_TOKENS
    );
    for (idx, row) in r.dims.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"dim\":{},\"is_bundle_dim\":{},\"projected_vector_bytes\":{},\"delta_vector_bytes\":{},\"mean_snr_db\":{:.4},\"min_snr_db\":{:.4},\"mean_cosine_drift\":{:.6},\"max_cosine_drift\":{:.6}}}",
            row.dim,
            row.is_bundle_dim,
            row.projected_vector_bytes,
            row.delta_vector_bytes,
            row.mean_snr_db,
            row.min_snr_db,
            row.mean_cosine_drift,
            row.max_cosine_drift,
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
    fn parse_dims_deduplicates_and_validates() {
        assert_eq!(parse_dims("64,128,64,256").unwrap(), vec![64, 128, 256]);
        assert!(parse_dims("0,128").is_err());
        assert!(parse_dims("").is_err());
    }

    #[test]
    fn snr_is_high_for_identical_vectors() {
        let v = vec![0.5f32, -0.5, 0.25, 0.75];
        assert!(compute_snr_db(&v, &v) >= 90.0);
    }
}
