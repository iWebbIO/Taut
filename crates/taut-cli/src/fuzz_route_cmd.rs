use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};
use taut_router::{QuantizedRouter, RouteDecision, RouterConfig};

use crate::audit_routing_cmd::{parse_corpus, resolve_format, CorpusFormat, ExpectedOutcome};

const FUZZ_ROUTE_USAGE: &str = "\
USAGE:
    taut fuzz-route <BUNDLE.taut> --corpus <FILE> [OPTIONS]

OPTIONS:
    -c, --corpus <FILE>        Path to labeled query corpus (TSV or JSONL, required)
    --seed <U64>               Deterministic PRNG seed (default: 42)
    --mutations <N>            Number of perturbed variants per query (default: 4)
    --max-flip-rate <FLOAT>    Fail if decision flip rate exceeds threshold in [0.0, 1.0]
    --json                     Emit deterministic JSON robustness report
    -h, --help                 Print help information";

const DEFAULT_SEED: u64 = 42;
const DEFAULT_MUTATIONS: usize = 4;
const MAX_SAMPLE_FLIPS: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum MutationKind {
    Casing,
    Padding,
    Typo,
    TokenDrop,
}

impl MutationKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Casing => "casing",
            Self::Padding => "padding",
            Self::Typo => "typo",
            Self::TokenDrop => "token_drop",
        }
    }

    const ALL: [Self; 4] = [Self::Casing, Self::Padding, Self::Typo, Self::TokenDrop];
}

#[derive(Debug, Default, Clone)]
struct KindStats {
    total: usize,
    flips: usize,
}

#[derive(Debug, Clone)]
struct FlipSample {
    kind: &'static str,
    original_query: String,
    mutated_query: String,
    baseline: String,
    mutated: String,
}

#[derive(Debug, Clone)]
struct FuzzReport {
    bundle_name: String,
    bundle_version: String,
    seed: u64,
    mutations_per_query: usize,
    corpus_queries: usize,
    total_mutations: usize,
    stable_count: usize,
    flip_count: usize,
    escape_flips: usize,
    cross_node_flips: usize,
    flip_rate: f64,
    max_flip_rate: Option<f64>,
    passed: bool,
    by_kind: BTreeMap<String, KindStats>,
    samples: Vec<FlipSample>,
}

/// Deterministic SplitMix64 PRNG (zero dependencies).
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn pick(&mut self, len: usize) -> usize {
        if len == 0 {
            0
        } else {
            (self.next_u64() as usize) % len
        }
    }
}

/// Executes `taut fuzz-route <BUNDLE.taut> --corpus <FILE> [OPTIONS]`.
pub fn cmd_fuzz_route(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(FUZZ_ROUTE_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut corpus_path: Option<PathBuf> = None;
    let mut seed: u64 = DEFAULT_SEED;
    let mut mutations: usize = DEFAULT_MUTATIONS;
    let mut max_flip_rate: Option<f64> = None;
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
            "--seed" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --seed".to_string())?;
                seed = val
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --seed '{val}' (expected unsigned integer)"))?;
            }
            "--mutations" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --mutations".to_string())?;
                mutations = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --mutations '{val}'"))?;
                if mutations == 0 {
                    return Err("--mutations must be >= 1".to_string());
                }
            }
            "--max-flip-rate" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-flip-rate".to_string())?;
                let parsed = val
                    .parse::<f64>()
                    .map_err(|_| format!("invalid --max-flip-rate '{val}'"))?;
                if !(0.0..=1.0).contains(&parsed) {
                    return Err("--max-flip-rate must be in [0.0, 1.0]".to_string());
                }
                max_flip_rate = Some(parsed);
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut fuzz-route'"));
            }
            positional => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{positional}' for 'taut fuzz-route'"
                    ));
                }
                bundle_path = Some(PathBuf::from(positional));
            }
        }
        i += 1;
    }

    let bpath = bundle_path
        .ok_or_else(|| "taut fuzz-route requires a <BUNDLE.taut> file path".to_string())?;
    let cpath = corpus_path.ok_or_else(|| {
        "taut fuzz-route requires --corpus <FILE>. Run 'taut fuzz-route --help'.".to_string()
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

    let router = QuantizedRouter::from_bundle_with_config(&bundle, RouterConfig::default())
        .map_err(|err| format!("failed to initialize local router: {err}"))?;

    let mut rng = Rng(seed);
    let mut total_mutations = 0usize;
    let mut stable_count = 0usize;
    let mut flip_count = 0usize;
    let mut escape_flips = 0usize;
    let mut cross_node_flips = 0usize;
    let mut by_kind: BTreeMap<String, KindStats> = BTreeMap::new();
    let mut samples: Vec<FlipSample> = Vec::new();

    for entry in &entries {
        let base_trace = router
            .route_hierarchical_with_trace(&entry.query, 3)
            .map_err(|err| format!("baseline routing failed at line {}: {err}", entry.line))?;
        let base_outcome = decision_outcome(&base_trace.final_decision);

        for m_idx in 0..mutations {
            let kind = MutationKind::ALL[m_idx % MutationKind::ALL.len()];
            let mutated_query = apply_mutation(&entry.query, kind, &mut rng);
            let mut_trace = router
                .route_hierarchical_with_trace(&mutated_query, 3)
                .map_err(|err| format!("mutated routing failed at line {}: {err}", entry.line))?;
            let mut_outcome = decision_outcome(&mut_trace.final_decision);

            total_mutations += 1;
            let ks = by_kind.entry(kind.as_str().to_string()).or_default();
            ks.total += 1;

            if mut_outcome == base_outcome {
                stable_count += 1;
            } else {
                flip_count += 1;
                ks.flips += 1;
                match (base_outcome, mut_outcome) {
                    (ExpectedOutcome::Node(_), ExpectedOutcome::EscapeHatch) => {
                        escape_flips += 1;
                    }
                    (ExpectedOutcome::Node(a), ExpectedOutcome::Node(b)) if a != b => {
                        cross_node_flips += 1;
                    }
                    _ => {}
                }
                if samples.len() < MAX_SAMPLE_FLIPS {
                    samples.push(FlipSample {
                        kind: kind.as_str(),
                        original_query: entry.query.clone(),
                        mutated_query,
                        baseline: base_outcome.label(),
                        mutated: mut_outcome.label(),
                    });
                }
            }
        }
    }

    let flip_rate = if total_mutations == 0 {
        0.0
    } else {
        flip_count as f64 / total_mutations as f64
    };
    let passed = max_flip_rate.map(|lim| flip_rate <= lim).unwrap_or(true);

    let report = FuzzReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        seed,
        mutations_per_query: mutations,
        corpus_queries: entries.len(),
        total_mutations,
        stable_count,
        flip_count,
        escape_flips,
        cross_node_flips,
        flip_rate,
        max_flip_rate,
        passed,
        by_kind,
        samples,
    };

    let rendered = if json {
        render_json(&report)
    } else {
        render_text(&report)
    };

    if passed {
        Ok(rendered)
    } else {
        Err(rendered)
    }
}

fn decision_outcome(decision: &RouteDecision) -> ExpectedOutcome {
    match *decision {
        RouteDecision::Matched { target_node_id, .. } => ExpectedOutcome::Node(target_node_id),
        RouteDecision::EscapeHatch { .. } => ExpectedOutcome::EscapeHatch,
    }
}

fn apply_mutation(query: &str, kind: MutationKind, rng: &mut Rng) -> String {
    match kind {
        MutationKind::Casing => query
            .chars()
            .enumerate()
            .map(|(i, c)| {
                if (i + rng.pick(2)) % 2 == 0 {
                    c.to_ascii_uppercase()
                } else {
                    c.to_ascii_lowercase()
                }
            })
            .collect(),
        MutationKind::Padding => {
            const PREFIXES: &[&str] = &["please ", "hey ", "can you ", "quickly "];
            const SUFFIXES: &[&str] = &[" asap", " thanks", " right now", " please"];
            let p = PREFIXES[rng.pick(PREFIXES.len())];
            let s = SUFFIXES[rng.pick(SUFFIXES.len())];
            format!("{p}{query}{s}")
        }
        MutationKind::Typo => {
            let mut words: Vec<String> = query.split_whitespace().map(str::to_string).collect();
            let candidates: Vec<usize> = words
                .iter()
                .enumerate()
                .filter(|(_, w)| w.len() >= 4 && w.is_ascii())
                .map(|(idx, _)| idx)
                .collect();
            if let Some(&widx) = candidates.get(rng.pick(candidates.len())) {
                let mut bytes = words[widx].as_bytes().to_vec();
                let swap_pos = 1 + rng.pick(bytes.len() - 2);
                bytes.swap(swap_pos, swap_pos + 1);
                if let Ok(mutated_word) = String::from_utf8(bytes) {
                    words[widx] = mutated_word;
                }
            }
            words.join(" ")
        }
        MutationKind::TokenDrop => {
            let mut words: Vec<String> = query.split_whitespace().map(str::to_string).collect();
            if words.len() >= 4 {
                let drop_idx = rng.pick(words.len());
                words.remove(drop_idx);
            }
            words.join(" ")
        }
    }
}

fn render_text(r: &FuzzReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "taut fuzz-route: {} v{} | seed={} | queries={} | mutations={} | flips={} ({:.2}%) | verdict={}",
        r.bundle_name,
        r.bundle_version,
        r.seed,
        r.corpus_queries,
        r.total_mutations,
        r.flip_count,
        r.flip_rate * 100.0,
        verdict
    );
    let _ = writeln!(
        out,
        "  stable={} escape_flips={} cross_node_flips={} idle_tokens={} routing_llm_tokens=0",
        r.stable_count, r.escape_flips, r.cross_node_flips, IDLE_CONTEXT_TOKENS
    );
    if !r.by_kind.is_empty() {
        out.push_str("  by_mutation:\n");
        for (kind, st) in &r.by_kind {
            let _ = writeln!(out, "    - {kind}: {}/{} flips", st.flips, st.total);
        }
    }
    if !r.samples.is_empty() {
        out.push_str("  sample_flips:\n");
        for s in &r.samples {
            let _ = writeln!(
                out,
                "    [{}] {} -> {} | {:?} => {:?}",
                s.kind, s.baseline, s.mutated, s.original_query, s.mutated_query
            );
        }
    }
    out.trim_end().to_string()
}

fn render_json(r: &FuzzReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"seed\":{},\"mutations_per_query\":{},\"corpus_queries\":{},\"total_mutations\":{},\"stable_count\":{},\"flip_count\":{},\"escape_flips\":{},\"cross_node_flips\":{},\"flip_rate\":{:.6},\"max_flip_rate\":",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.seed,
        r.mutations_per_query,
        r.corpus_queries,
        r.total_mutations,
        r.stable_count,
        r.flip_count,
        r.escape_flips,
        r.cross_node_flips,
        r.flip_rate,
    );
    match r.max_flip_rate {
        Some(lim) => {
            let _ = write!(out, "{lim:.6}");
        }
        None => out.push_str("null"),
    }
    let _ = write!(
        out,
        ",\"passed\":{},\"idle_context_tokens\":{},\"routing_llm_tokens\":0,\"by_mutation\":{{",
        r.passed, IDLE_CONTEXT_TOKENS
    );
    for (idx, (kind, st)) in r.by_kind.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{}:{{\"total\":{},\"flips\":{}}}",
            json_str(kind),
            st.total,
            st.flips
        );
    }
    out.push_str("},\"sample_flips\":[");
    for (idx, s) in r.samples.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"kind\":{},\"baseline\":{},\"mutated\":{},\"original_query\":{},\"mutated_query\":{}}}",
            json_str(s.kind),
            json_str(&s.baseline),
            json_str(&s.mutated),
            json_str(&s.original_query),
            json_str(&s.mutated_query),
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
    fn mutations_are_deterministic_for_same_seed() {
        let mut r1 = Rng(12345);
        let mut r2 = Rng(12345);
        let q = "investigate production database outage logs";
        for kind in MutationKind::ALL {
            assert_eq!(
                apply_mutation(q, kind, &mut r1),
                apply_mutation(q, kind, &mut r2)
            );
        }
    }

    #[test]
    fn token_drop_removes_one_word_when_long_enough() {
        let mut rng = Rng(7);
        let q = "one two three four five";
        let m = apply_mutation(q, MutationKind::TokenDrop, &mut rng);
        assert_eq!(m.split_whitespace().count(), 4);
    }
}
