use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};
use taut_router::{EscapeReason, QuantizedRouter, RouteDecision, RouterConfig};

const AUDIT_ROUTING_USAGE: &str = "\
USAGE:
    taut audit-routing <BUNDLE.taut> --corpus <FILE> [OPTIONS]

OPTIONS:
    -c, --corpus <FILE>         Path to labeled query corpus (TSV or JSONL, required)
    --format <auto|tsv|jsonl>   Corpus format (default: auto)
    --ambiguity-margin <FLOAT>  Override router ambiguity margin in [0.0, 1.0]
    --min-accuracy <FLOAT>      Fail if routing accuracy falls below threshold in [0.0, 1.0]
    --max-escape-rate <FLOAT>   Fail if escape-hatch rate exceeds threshold in [0.0, 1.0]
    --json                      Emit machine-readable JSON routing audit report
    -h, --help                  Print help information";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorpusFormat {
    Auto,
    Tsv,
    Jsonl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExpectedOutcome {
    Node(u32),
    EscapeHatch,
}

impl ExpectedOutcome {
    pub fn label(self) -> String {
        match self {
            Self::Node(id) => format!("node#{id}"),
            Self::EscapeHatch => "escape_hatch".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorpusEntry {
    pub line: usize,
    pub expected: ExpectedOutcome,
    pub query: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfusionPair {
    pub expected: String,
    pub predicted: String,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Misclassification {
    pub line: usize,
    pub query: String,
    pub expected: String,
    pub predicted: String,
    pub confidence: Option<f32>,
    pub escape_reason: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct AuditThresholds {
    pub min_accuracy: Option<f64>,
    pub max_escape_rate: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct RoutingAuditReport {
    pub passed: bool,
    pub bundle_name: String,
    pub bundle_version: String,
    pub total_queries: usize,
    pub correct: usize,
    pub incorrect: usize,
    pub accuracy: f64,
    pub matched_count: usize,
    pub escape_count: usize,
    pub escape_rate: f64,
    pub idle_context_tokens: usize,
    pub routing_llm_tokens: usize,
    pub escape_reasons: BTreeMap<String, usize>,
    pub confusion_pairs: Vec<ConfusionPair>,
    pub misclassifications: Vec<Misclassification>,
    pub violations: Vec<String>,
}

pub fn cmd_audit_routing(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(AUDIT_ROUTING_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut corpus_path: Option<PathBuf> = None;
    let mut format = CorpusFormat::Auto;
    let mut ambiguity_margin: Option<f32> = None;
    let mut thresholds = AuditThresholds::default();
    let mut json_mode = false;

    let mut idx = 0;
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
            "--ambiguity-margin" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --ambiguity-margin".to_string())?;
                ambiguity_margin = Some(parse_unit_f32("--ambiguity-margin", val)?);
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
            "--json" => {
                json_mode = true;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut audit-routing'"));
            }
            positional => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{positional}' for 'taut audit-routing'"
                    ));
                }
                bundle_path = Some(PathBuf::from(positional));
            }
        }
        idx += 1;
    }

    let b_path = bundle_path.ok_or_else(|| {
        "taut audit-routing requires a <BUNDLE.taut> path. Run 'taut audit-routing --help'."
            .to_string()
    })?;
    let c_path = corpus_path.ok_or_else(|| {
        "taut audit-routing requires -c/--corpus <FILE>. Run 'taut audit-routing --help'."
            .to_string()
    })?;

    let raw_bundle = fs::read(&b_path)
        .map_err(|err| format!("failed to read bundle '{}': {err}", b_path.display()))?;
    let bundle = TautBundle::decode(&raw_bundle)
        .map_err(|err| format!("invalid bundle '{}': {err}", b_path.display()))?;

    let raw_corpus = fs::read_to_string(&c_path)
        .map_err(|err| format!("failed to read corpus '{}': {err}", c_path.display()))?;
    let resolved_format = resolve_format(format, &c_path, &raw_corpus);
    let entries = parse_corpus(&raw_corpus, resolved_format)
        .map_err(|err| format!("invalid corpus '{}': {err}", c_path.display()))?;

    let router_cfg = match ambiguity_margin {
        Some(margin) => RouterConfig::new(margin).map_err(|err| err.to_string())?,
        None => RouterConfig::default(),
    };

    let report = evaluate_corpus(&bundle, &entries, router_cfg, &thresholds)?;
    let rendered = if json_mode {
        render_json(&report)
    } else {
        render_human(&report)
    };

    if report.passed {
        Ok(rendered)
    } else {
        Err(rendered)
    }
}

pub fn resolve_format(requested: CorpusFormat, path: &Path, content: &str) -> CorpusFormat {
    if requested != CorpusFormat::Auto {
        return requested;
    }
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        match ext.to_ascii_lowercase().as_str() {
            "jsonl" | "ndjson" => return CorpusFormat::Jsonl,
            "tsv" => return CorpusFormat::Tsv,
            _ => {}
        }
    }
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('{') {
            return CorpusFormat::Jsonl;
        }
        return CorpusFormat::Tsv;
    }
    CorpusFormat::Tsv
}

pub fn parse_corpus(content: &str, format: CorpusFormat) -> Result<Vec<CorpusEntry>, String> {
    let entries = match format {
        CorpusFormat::Tsv | CorpusFormat::Auto => parse_tsv_corpus(content)?,
        CorpusFormat::Jsonl => parse_jsonl_corpus(content)?,
    };
    if entries.is_empty() {
        return Err("corpus contains zero labeled queries".to_string());
    }
    Ok(entries)
}

fn parse_tsv_corpus(content: &str) -> Result<Vec<CorpusEntry>, String> {
    let mut entries = Vec::new();
    let mut saw_first_row = false;

    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((lhs, rhs)) = line.split_once('\t') else {
            return Err(format!(
                "line {line_no}: expected '<expected><TAB><query>' in TSV corpus"
            ));
        };
        let label = lhs.trim();
        let query = rhs.trim();

        if !saw_first_row {
            saw_first_row = true;
            let lower_label = label.to_ascii_lowercase();
            let lower_query = query.to_ascii_lowercase();
            if matches!(
                lower_label.as_str(),
                "expected" | "expected_node" | "label" | "target"
            ) && matches!(lower_query.as_str(), "query" | "text" | "prompt" | "input")
            {
                continue;
            }
        }

        if query.is_empty() {
            return Err(format!("line {line_no}: query column must not be empty"));
        }
        let expected =
            parse_expected_label(label).map_err(|err| format!("line {line_no}: {err}"))?;
        entries.push(CorpusEntry {
            line: line_no,
            expected,
            query: query.to_string(),
        });
    }

    Ok(entries)
}

fn parse_jsonl_corpus(content: &str) -> Result<Vec<CorpusEntry>, String> {
    let mut entries = Vec::new();

    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let fields =
            parse_flat_json_object(trimmed).map_err(|err| format!("line {line_no}: {err}"))?;

        let query = match fields.get("query") {
            Some(JsonScalar::Str(s)) if !s.trim().is_empty() => s.trim().to_string(),
            Some(JsonScalar::Str(_)) => {
                return Err(format!("line {line_no}: 'query' must not be empty"));
            }
            Some(_) => {
                return Err(format!("line {line_no}: 'query' must be a JSON string"));
            }
            None => {
                return Err(format!("line {line_no}: missing required field 'query'"));
            }
        };

        let expected_val = fields
            .get("expected")
            .or_else(|| fields.get("expected_node"))
            .or_else(|| fields.get("label"))
            .ok_or_else(|| {
                format!(
                    "line {line_no}: missing required field 'expected' (or 'expected_node'/'label')"
                )
            })?;

        let expected = match expected_val {
            JsonScalar::Uint(id) => {
                let id_u32 = u32::try_from(*id)
                    .map_err(|_| format!("line {line_no}: expected node ID {id} overflows u32"))?;
                ExpectedOutcome::Node(id_u32)
            }
            JsonScalar::Str(s) => {
                parse_expected_label(s).map_err(|err| format!("line {line_no}: {err}"))?
            }
            JsonScalar::Null => ExpectedOutcome::EscapeHatch,
        };

        entries.push(CorpusEntry {
            line: line_no,
            expected,
            query,
        });
    }

    Ok(entries)
}

fn parse_expected_label(raw: &str) -> Result<ExpectedOutcome, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("expected label must not be empty".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "escape" | "escape_hatch" | "escape-hatch" | "none" | "null"
    ) {
        return Ok(ExpectedOutcome::EscapeHatch);
    }
    let numeric = lower
        .strip_prefix("node#")
        .or_else(|| lower.strip_prefix('#'))
        .unwrap_or(&lower);
    let node_id: u32 = numeric.parse().map_err(|_| {
        format!(
            "invalid expected label '{trimmed}' (expected integer node ID, 'node#<id>', or 'escape_hatch')"
        )
    })?;
    Ok(ExpectedOutcome::Node(node_id))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum JsonScalar {
    Str(String),
    Uint(u64),
    Null,
}

fn parse_flat_json_object(input: &str) -> Result<BTreeMap<String, JsonScalar>, String> {
    let bytes = input.as_bytes();
    let mut pos = 0;

    skip_ws(bytes, &mut pos);
    if pos >= bytes.len() || bytes[pos] != b'{' {
        return Err("expected JSON object starting with '{'".to_string());
    }
    pos += 1;

    let mut map = BTreeMap::new();
    skip_ws(bytes, &mut pos);
    if pos < bytes.len() && bytes[pos] == b'}' {
        pos += 1;
        skip_ws(bytes, &mut pos);
        if pos != bytes.len() {
            return Err("unexpected trailing characters after JSON object".to_string());
        }
        return Ok(map);
    }

    loop {
        skip_ws(bytes, &mut pos);
        let key = parse_json_string(bytes, &mut pos)?;
        skip_ws(bytes, &mut pos);
        if pos >= bytes.len() || bytes[pos] != b':' {
            return Err(format!("expected ':' after key '{key}'"));
        }
        pos += 1;
        skip_ws(bytes, &mut pos);
        let val = parse_json_scalar(bytes, &mut pos)?;
        map.insert(key, val);

        skip_ws(bytes, &mut pos);
        if pos >= bytes.len() {
            return Err("unterminated JSON object".to_string());
        }
        match bytes[pos] {
            b',' => {
                pos += 1;
            }
            b'}' => {
                pos += 1;
                skip_ws(bytes, &mut pos);
                if pos != bytes.len() {
                    return Err("unexpected trailing characters after JSON object".to_string());
                }
                break;
            }
            other => {
                return Err(format!(
                    "expected ',' or '}}' in JSON object, found '{}'",
                    other as char
                ));
            }
        }
    }

    Ok(map)
}

fn skip_ws(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && matches!(bytes[*pos], b' ' | b'\t' | b'\r' | b'\n') {
        *pos += 1;
    }
}

fn parse_json_string(bytes: &[u8], pos: &mut usize) -> Result<String, String> {
    if *pos >= bytes.len() || bytes[*pos] != b'"' {
        return Err("expected '\"' to start JSON string".to_string());
    }
    *pos += 1;
    let mut out = String::new();
    while *pos < bytes.len() {
        let b = bytes[*pos];
        if b == b'"' {
            *pos += 1;
            return Ok(out);
        }
        if b == b'\\' {
            *pos += 1;
            if *pos >= bytes.len() {
                return Err("unterminated escape sequence in JSON string".to_string());
            }
            let esc = bytes[*pos];
            *pos += 1;
            match esc {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'/' => out.push('/'),
                b'b' => out.push('\u{0008}'),
                b'f' => out.push('\u{000C}'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'u' => {
                    if *pos + 4 > bytes.len() {
                        return Err("truncated \\uXXXX escape in JSON string".to_string());
                    }
                    let hex = std::str::from_utf8(&bytes[*pos..*pos + 4])
                        .map_err(|_| "invalid UTF-8 in \\uXXXX escape".to_string())?;
                    let code = u32::from_str_radix(hex, 16)
                        .map_err(|_| format!("invalid hex '\\u{hex}' in JSON string"))?;
                    let ch = char::from_u32(code)
                        .ok_or_else(|| format!("invalid Unicode scalar '\\u{hex}'"))?;
                    out.push(ch);
                    *pos += 4;
                }
                other => {
                    return Err(format!(
                        "unsupported escape '\\{}' in JSON string",
                        other as char
                    ));
                }
            }
        } else {
            let s = std::str::from_utf8(&bytes[*pos..])
                .map_err(|_| "invalid UTF-8 in JSON string".to_string())?;
            let ch = s
                .chars()
                .next()
                .ok_or_else(|| "unexpected EOF in JSON string".to_string())?;
            out.push(ch);
            *pos += ch.len_utf8();
        }
    }
    Err("unterminated JSON string".to_string())
}

fn parse_json_scalar(bytes: &[u8], pos: &mut usize) -> Result<JsonScalar, String> {
    if *pos >= bytes.len() {
        return Err("unexpected end of JSON value".to_string());
    }
    match bytes[*pos] {
        b'"' => Ok(JsonScalar::Str(parse_json_string(bytes, pos)?)),
        b'n' => {
            if bytes[*pos..].starts_with(b"null") {
                *pos += 4;
                Ok(JsonScalar::Null)
            } else {
                Err("invalid JSON literal (expected 'null')".to_string())
            }
        }
        b'0'..=b'9' => {
            let start = *pos;
            while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
                *pos += 1;
            }
            let num_str = std::str::from_utf8(&bytes[start..*pos])
                .map_err(|_| "invalid UTF-8 in JSON integer".to_string())?;
            let val: u64 = num_str
                .parse()
                .map_err(|_| format!("invalid JSON integer '{num_str}'"))?;
            Ok(JsonScalar::Uint(val))
        }
        other => Err(format!(
            "unsupported JSON value starting with '{}' (expected string, unsigned integer, or null)",
            other as char
        )),
    }
}

pub fn evaluate_corpus(
    bundle: &TautBundle,
    entries: &[CorpusEntry],
    router_cfg: RouterConfig,
    thresholds: &AuditThresholds,
) -> Result<RoutingAuditReport, String> {
    let router = QuantizedRouter::from_bundle_with_config(bundle, router_cfg)
        .map_err(|err| format!("failed to initialize local router: {err}"))?;

    let mut correct = 0usize;
    let mut matched_count = 0usize;
    let mut escape_count = 0usize;
    let mut routing_llm_tokens = 0usize;
    let mut escape_reasons: BTreeMap<String, usize> = BTreeMap::new();
    let mut confusion_counts: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut misclassifications = Vec::new();

    for entry in entries {
        let trace = router
            .route_hierarchical_with_trace(&entry.query, 3)
            .map_err(|err| format!("routing failed at line {}: {err}", entry.line))?;
        routing_llm_tokens = routing_llm_tokens.saturating_add(trace.llm_tokens_used);

        let (predicted_outcome, confidence, escape_reason) = match trace.final_decision {
            RouteDecision::Matched {
                target_node_id,
                confidence,
            } => {
                matched_count += 1;
                (
                    ExpectedOutcome::Node(target_node_id),
                    Some(confidence),
                    None,
                )
            }
            RouteDecision::EscapeHatch { reason } => {
                escape_count += 1;
                let reason_name = escape_reason_name(reason).to_string();
                *escape_reasons.entry(reason_name.clone()).or_insert(0) += 1;
                (ExpectedOutcome::EscapeHatch, None, Some(reason_name))
            }
        };

        let expected_label = entry.expected.label();
        let predicted_label = predicted_outcome.label();
        if predicted_outcome == entry.expected {
            correct += 1;
        } else {
            *confusion_counts
                .entry((expected_label.clone(), predicted_label.clone()))
                .or_insert(0) += 1;
            misclassifications.push(Misclassification {
                line: entry.line,
                query: entry.query.clone(),
                expected: expected_label,
                predicted: predicted_label,
                confidence,
                escape_reason,
            });
        }
    }

    let total_queries = entries.len();
    let incorrect = total_queries.saturating_sub(correct);
    let accuracy = if total_queries == 0 {
        0.0
    } else {
        correct as f64 / total_queries as f64
    };
    let escape_rate = if total_queries == 0 {
        0.0
    } else {
        escape_count as f64 / total_queries as f64
    };

    let mut confusion_pairs: Vec<ConfusionPair> = confusion_counts
        .into_iter()
        .map(|((expected, predicted), count)| ConfusionPair {
            expected,
            predicted,
            count,
        })
        .collect();
    confusion_pairs.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.expected.cmp(&b.expected))
            .then_with(|| a.predicted.cmp(&b.predicted))
    });

    let mut violations = Vec::new();
    if let Some(min_acc) = thresholds.min_accuracy {
        if accuracy + 1e-12 < min_acc {
            violations.push(format!(
                "routing accuracy {:.4} ({correct}/{total_queries}) is below --min-accuracy {min_acc:.4}",
                accuracy
            ));
        }
    }
    if let Some(max_esc) = thresholds.max_escape_rate {
        if escape_rate - 1e-12 > max_esc {
            violations.push(format!(
                "escape-hatch rate {:.4} ({escape_count}/{total_queries}) exceeds --max-escape-rate {max_esc:.4}",
                escape_rate
            ));
        }
    }

    let meta = bundle.metadata();
    Ok(RoutingAuditReport {
        passed: violations.is_empty(),
        bundle_name: meta.bundle_name.clone(),
        bundle_version: meta.bundle_version.clone(),
        total_queries,
        correct,
        incorrect,
        accuracy,
        matched_count,
        escape_count,
        escape_rate,
        idle_context_tokens: IDLE_CONTEXT_TOKENS,
        routing_llm_tokens,
        escape_reasons,
        confusion_pairs,
        misclassifications,
        violations,
    })
}

fn escape_reason_name(reason: EscapeReason) -> &'static str {
    match reason {
        EscapeReason::EmptyIndex => "empty_index",
        EscapeReason::BelowConfidenceThreshold => "below_confidence_threshold",
        EscapeReason::AmbiguousMargin => "ambiguous_margin",
    }
}

fn parse_unit_f32(flag: &str, raw: &str) -> Result<f32, String> {
    let v: f32 = raw
        .parse()
        .map_err(|_| format!("invalid {flag} '{raw}' (expected float in [0.0, 1.0])"))?;
    if !v.is_finite() || !(0.0..=1.0).contains(&v) {
        return Err(format!("{flag} must be finite and within [0.0, 1.0]"));
    }
    Ok(v)
}

fn parse_unit_f64(flag: &str, raw: &str) -> Result<f64, String> {
    let v: f64 = raw
        .parse()
        .map_err(|_| format!("invalid {flag} '{raw}' (expected float in [0.0, 1.0])"))?;
    if !v.is_finite() || !(0.0..=1.0).contains(&v) {
        return Err(format!("{flag} must be finite and within [0.0, 1.0]"));
    }
    Ok(v)
}

fn render_human(report: &RoutingAuditReport) -> String {
    let mut out = String::new();
    let status = if report.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "TAUT ROUTING AUDIT: {status} ({} v{})",
        report.bundle_name, report.bundle_version
    );
    let _ = writeln!(
        out,
        "Queries: {} | Accuracy: {:.2}% ({}/{}) | Incorrect: {}",
        report.total_queries,
        report.accuracy * 100.0,
        report.correct,
        report.total_queries,
        report.incorrect
    );
    let _ = writeln!(
        out,
        "Matched: {} | Escape-Hatch: {} ({:.2}%) | Routing LLM tokens: {} | Idle context: {} tokens",
        report.matched_count,
        report.escape_count,
        report.escape_rate * 100.0,
        report.routing_llm_tokens,
        report.idle_context_tokens
    );

    if !report.escape_reasons.is_empty() {
        let _ = writeln!(out, "Escape-Hatch Reasons:");
        for (reason, count) in &report.escape_reasons {
            let _ = writeln!(out, "  - {reason}: {count}");
        }
    }

    if report.confusion_pairs.is_empty() {
        let _ = writeln!(out, "Confusion Pairs: none (100% agreement with corpus)");
    } else {
        let _ = writeln!(out, "Confusion Pairs ({}):", report.confusion_pairs.len());
        for pair in &report.confusion_pairs {
            let _ = writeln!(
                out,
                "  - {} -> {}: {}",
                pair.expected, pair.predicted, pair.count
            );
        }
    }

    if !report.misclassifications.is_empty() {
        let _ = writeln!(
            out,
            "Misclassifications ({}):",
            report.misclassifications.len()
        );
        for item in &report.misclassifications {
            let detail = match (item.confidence, &item.escape_reason) {
                (Some(conf), _) => format!("confidence={conf:.4}"),
                (None, Some(reason)) => format!("reason={reason}"),
                (None, None) => "n/a".to_string(),
            };
            let _ = writeln!(
                out,
                "  - line {}: expected {} got {} ({}) | \"{}\"",
                item.line, item.expected, item.predicted, detail, item.query
            );
        }
    }

    if !report.violations.is_empty() {
        let _ = writeln!(out, "Threshold Violations ({}):", report.violations.len());
        for v in &report.violations {
            let _ = writeln!(out, "  - {v}");
        }
    }

    out.trim_end().to_string()
}

fn render_json(report: &RoutingAuditReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"passed\":{},\"bundle_name\":\"{}\",\"bundle_version\":\"{}\",\
         \"total_queries\":{},\"correct\":{},\"incorrect\":{},\"accuracy\":{:.6},\
         \"matched_count\":{},\"escape_count\":{},\"escape_rate\":{:.6},\
         \"idle_context_tokens\":{},\"routing_llm_tokens\":{},\"escape_reasons\":{{",
        report.passed,
        escape_json(&report.bundle_name),
        escape_json(&report.bundle_version),
        report.total_queries,
        report.correct,
        report.incorrect,
        report.accuracy,
        report.matched_count,
        report.escape_count,
        report.escape_rate,
        report.idle_context_tokens,
        report.routing_llm_tokens,
    );

    for (idx, (reason, count)) in report.escape_reasons.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "\"{}\":{}", escape_json(reason), count);
    }

    out.push_str("},\"confusion_pairs\":[");
    for (idx, pair) in report.confusion_pairs.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"expected\":\"{}\",\"predicted\":\"{}\",\"count\":{}}}",
            escape_json(&pair.expected),
            escape_json(&pair.predicted),
            pair.count,
        );
    }

    out.push_str("],\"misclassifications\":[");
    for (idx, item) in report.misclassifications.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let conf_json = match item.confidence {
            Some(c) => format!("{c:.6}"),
            None => "null".to_string(),
        };
        let reason_json = match &item.escape_reason {
            Some(r) => format!("\"{}\"", escape_json(r)),
            None => "null".to_string(),
        };
        let _ = write!(
            out,
            "{{\"line\":{},\"expected\":\"{}\",\"predicted\":\"{}\",\"confidence\":{},\"escape_reason\":{},\"query\":\"{}\"}}",
            item.line,
            escape_json(&item.expected),
            escape_json(&item.predicted),
            conf_json,
            reason_json,
            escape_json(&item.query),
        );
    }

    out.push_str("],\"violations\":[");
    for (idx, v) in report.violations.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "\"{}\"", escape_json(v));
    }
    out.push_str("]}");
    out
}

fn escape_json(s: &str) -> String {
    let mut escaped = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(escaped, "\\u{:04x}", c as u32);
            }
            c => escaped.push(c),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tsv_with_header_comments_and_escape_labels() {
        let tsv = "\
# Routing corpus
expected\tquery
1\tdeploy staging service
node#2\tcheck invoice status
escape_hatch\twrite a poem about clouds
";
        let entries = parse_corpus(tsv, CorpusFormat::Tsv).expect("TSV should parse");
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].expected, ExpectedOutcome::Node(1));
        assert_eq!(entries[0].query, "deploy staging service");
        assert_eq!(entries[1].expected, ExpectedOutcome::Node(2));
        assert_eq!(entries[2].expected, ExpectedOutcome::EscapeHatch);
    }

    #[test]
    fn parses_jsonl_with_int_string_and_null_expected() {
        let jsonl = "\
{\"expected\": 1, \"query\": \"deploy staging \\\"app\\\"\"}
{\"expected_node\": \"node#3\", \"query\": \"inspect metrics\"}
{\"label\": null, \"query\": \"unrelated request\"}
";
        let entries = parse_corpus(jsonl, CorpusFormat::Jsonl).expect("JSONL should parse");
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].expected, ExpectedOutcome::Node(1));
        assert_eq!(entries[0].query, "deploy staging \"app\"");
        assert_eq!(entries[1].expected, ExpectedOutcome::Node(3));
        assert_eq!(entries[2].expected, ExpectedOutcome::EscapeHatch);
    }

    #[test]
    fn auto_detects_format_from_extension_and_content() {
        assert_eq!(
            resolve_format(CorpusFormat::Auto, Path::new("cases.jsonl"), "1\tfoo"),
            CorpusFormat::Jsonl
        );
        assert_eq!(
            resolve_format(CorpusFormat::Auto, Path::new("cases.tsv"), "{\"a\":1}"),
            CorpusFormat::Tsv
        );
        assert_eq!(
            resolve_format(
                CorpusFormat::Auto,
                Path::new("cases.txt"),
                "{\"expected\": 1, \"query\": \"hi\"}"
            ),
            CorpusFormat::Jsonl
        );
        assert_eq!(
            resolve_format(CorpusFormat::Auto, Path::new("cases.txt"), "1\thi"),
            CorpusFormat::Tsv
        );
    }

    #[test]
    fn rejects_empty_or_malformed_corpus_entries() {
        assert!(parse_corpus("# only comments\n\n", CorpusFormat::Tsv).is_err());
        assert!(parse_corpus("bad_row_without_tab", CorpusFormat::Tsv).is_err());
        assert!(parse_corpus("{\"expected\": 1}", CorpusFormat::Jsonl).is_err());
        assert!(parse_corpus(
            "{\"expected\": \"bogus\", \"query\": \"hi\"}",
            CorpusFormat::Jsonl
        )
        .is_err());
    }
}
