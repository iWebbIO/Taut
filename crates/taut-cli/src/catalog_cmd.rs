use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use taut_format::{crc32, TautBundle, IDLE_CONTEXT_TOKENS};

use crate::lock_cmd::sha256_hex;
use crate::sign_cmd::default_sig_path;

const CATALOG_VERSION: u32 = 1;

const CATALOG_USAGE: &str = "\
USAGE:
    taut catalog <DIR> [OPTIONS]

OPTIONS:
    --recursive                  Scan subdirectories recursively for .taut bundles
    --format <text|markdown|json> Output format (default: text)
    --json                       Shorthand for --format json
    -o, --out <FILE>             Write catalog output to file instead of stdout
    --allow-invalid              Exit 0 even if corrupted .taut files are encountered
    -h, --help                   Print help information";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogFormat {
    Text,
    Markdown,
    Json,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogEntry {
    pub path: String,
    pub bundle_name: String,
    pub bundle_version: String,
    pub bytes: usize,
    pub crc32: u32,
    pub sha256: String,
    pub skills: Vec<String>,
    pub nodes: usize,
    pub shards: usize,
    pub tools: usize,
    pub vectors: usize,
    pub max_shard_tokens: u16,
    pub has_signature: bool,
    pub idle_context_tokens: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidBundleEntry {
    pub path: String,
    pub bytes: usize,
    pub error: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogReport {
    pub catalog_version: u32,
    pub root_dir: String,
    pub total_bundles: usize,
    pub valid_bundles: usize,
    pub invalid_bundles: usize,
    pub total_bytes: usize,
    pub total_skills: usize,
    pub total_nodes: usize,
    pub total_shards: usize,
    pub total_tools: usize,
    pub total_vectors: usize,
    pub idle_context_tokens: usize,
    pub entries: Vec<CatalogEntry>,
    pub invalid: Vec<InvalidBundleEntry>,
}

/// Executes `taut catalog <DIR> [OPTIONS]`.
pub fn cmd_catalog(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(CATALOG_USAGE.to_string());
    }

    let mut root_dir: Option<PathBuf> = None;
    let mut recursive = false;
    let mut format = CatalogFormat::Text;
    let mut out_path: Option<PathBuf> = None;
    let mut allow_invalid = false;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--recursive" => recursive = true,
            "--allow-invalid" => allow_invalid = true,
            "--json" => format = CatalogFormat::Json,
            "--format" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --format".to_string())?;
                format = match val.to_ascii_lowercase().as_str() {
                    "text" => CatalogFormat::Text,
                    "markdown" | "md" => CatalogFormat::Markdown,
                    "json" => CatalogFormat::Json,
                    other => {
                        return Err(format!(
                            "unknown format '{other}' for 'taut catalog' (expected text, markdown, or json)"
                        ));
                    }
                };
            }
            "-o" | "--out" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --out".to_string())?;
                out_path = Some(PathBuf::from(val));
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut catalog'"));
            }
            positional => {
                if root_dir.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{positional}' for 'taut catalog'"
                    ));
                }
                root_dir = Some(PathBuf::from(positional));
            }
        }
        idx += 1;
    }

    let dir = root_dir.ok_or_else(|| {
        "taut catalog requires a <DIR> path. Run 'taut catalog --help'.".to_string()
    })?;
    if !dir.is_dir() {
        return Err(format!(
            "catalog path '{}' is not a directory",
            dir.display()
        ));
    }

    let report = scan_catalog(&dir, recursive)?;
    let rendered = match format {
        CatalogFormat::Text => render_text(&report),
        CatalogFormat::Markdown => render_markdown(&report),
        CatalogFormat::Json => render_json(&report),
    };

    if let Some(ref dest) = out_path {
        if let Some(parent) = dest.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|err| {
                    format!(
                        "failed to create catalog output directory '{}': {err}",
                        parent.display()
                    )
                })?;
            }
        }
        fs::write(dest, rendered.as_bytes())
            .map_err(|err| format!("failed to write catalog to '{}': {err}", dest.display()))?;
    }

    let has_failures = !report.invalid.is_empty() && !allow_invalid;
    if has_failures {
        Err(rendered)
    } else if let Some(ref dest) = out_path {
        Ok(format!(
            "TAUT CATALOG: WRITTEN ({} bundles indexed -> {})",
            report.total_bundles,
            dest.display()
        ))
    } else {
        Ok(rendered)
    }
}

/// Scans `root` for `.taut` bundles in deterministic sorted order and verifies CRC32 integrity.
pub fn scan_catalog(root: &Path, recursive: bool) -> Result<CatalogReport, String> {
    let mut files: Vec<PathBuf> = Vec::new();
    collect_taut_files(root, recursive, &mut files)?;

    let mut rel_files: Vec<(String, PathBuf)> = files
        .into_iter()
        .map(|p| {
            let rel = p
                .strip_prefix(root)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/");
            (rel, p)
        })
        .collect();
    rel_files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut entries = Vec::new();
    let mut invalid = Vec::new();
    let mut total_bytes = 0usize;
    let mut total_skills = 0usize;
    let mut total_nodes = 0usize;
    let mut total_shards = 0usize;
    let mut total_tools = 0usize;
    let mut total_vectors = 0usize;

    for (rel_path, full_path) in rel_files {
        let raw = fs::read(&full_path)
            .map_err(|err| format!("failed to read '{}': {err}", full_path.display()))?;
        let bytes = raw.len();
        total_bytes += bytes;

        match TautBundle::decode(&raw) {
            Ok(bundle) => {
                let meta = bundle.metadata();
                let mut skills = meta.skill_names.clone();
                skills.sort();
                let nodes = bundle.graph().nodes().len();
                let shards = bundle.shards().shards().len();
                let tools = bundle.tools().tools().len();
                let vectors = bundle.vectors().entries().len();
                let max_shard_tokens = bundle
                    .shards()
                    .shards()
                    .iter()
                    .map(|s| s.token_count)
                    .max()
                    .unwrap_or(0);
                let has_signature = default_sig_path(&full_path).is_file();

                total_skills += skills.len();
                total_nodes += nodes;
                total_shards += shards;
                total_tools += tools;
                total_vectors += vectors;

                entries.push(CatalogEntry {
                    path: rel_path,
                    bundle_name: meta.bundle_name.clone(),
                    bundle_version: meta.bundle_version.clone(),
                    bytes,
                    crc32: crc32(&raw),
                    sha256: sha256_hex(&raw),
                    skills,
                    nodes,
                    shards,
                    tools,
                    vectors,
                    max_shard_tokens,
                    has_signature,
                    idle_context_tokens: IDLE_CONTEXT_TOKENS,
                });
            }
            Err(err) => {
                invalid.push(InvalidBundleEntry {
                    path: rel_path,
                    bytes,
                    error: err.to_string(),
                });
            }
        }
    }

    let valid_bundles = entries.len();
    let invalid_bundles = invalid.len();
    Ok(CatalogReport {
        catalog_version: CATALOG_VERSION,
        root_dir: root.to_string_lossy().replace('\\', "/"),
        total_bundles: valid_bundles + invalid_bundles,
        valid_bundles,
        invalid_bundles,
        total_bytes,
        total_skills,
        total_nodes,
        total_shards,
        total_tools,
        total_vectors,
        idle_context_tokens: IDLE_CONTEXT_TOKENS,
        entries,
        invalid,
    })
}

fn collect_taut_files(dir: &Path, recursive: bool, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let rd = fs::read_dir(dir)
        .map_err(|err| format!("failed to read directory '{}': {err}", dir.display()))?;
    for entry_res in rd {
        let entry = entry_res
            .map_err(|err| format!("failed to inspect entry in '{}': {err}", dir.display()))?;
        let path = entry.path();
        if path.is_dir() {
            if recursive {
                collect_taut_files(&path, recursive, out)?;
            }
        } else if path.extension().and_then(|e| e.to_str()) == Some("taut") {
            out.push(path);
        }
    }
    Ok(())
}

fn render_text(r: &CatalogReport) -> String {
    let mut out = String::new();
    let status = if r.invalid_bundles == 0 {
        "OK"
    } else {
        "INVALID"
    };
    let _ = writeln!(
        out,
        "TAUT BUNDLE CATALOG: {status} ({} bundles: {} valid, {} invalid)",
        r.total_bundles, r.valid_bundles, r.invalid_bundles
    );
    let _ = writeln!(
        out,
        "Aggregate: {} bytes | skills={} | nodes={} | shards={} | tools={} | vectors={} | idle_context_tokens={}",
        r.total_bytes,
        r.total_skills,
        r.total_nodes,
        r.total_shards,
        r.total_tools,
        r.total_vectors,
        r.idle_context_tokens
    );
    for e in &r.entries {
        let _ = writeln!(
            out,
            "  - {} ({} v{}, {} bytes, skills=[{}], CRC32=0x{:08x}, signed={})",
            e.path,
            e.bundle_name,
            e.bundle_version,
            e.bytes,
            e.skills.join(","),
            e.crc32,
            e.has_signature
        );
    }
    for inv in &r.invalid {
        let _ = writeln!(
            out,
            "  ! INVALID {} ({} bytes): {}",
            inv.path, inv.bytes, inv.error
        );
    }
    out.trim_end().to_string()
}

fn render_markdown(r: &CatalogReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Taut Bundle Catalog\n");
    let _ = writeln!(
        out,
        "- **Bundles**: {} valid, {} invalid ({} total bytes)",
        r.valid_bundles, r.invalid_bundles, r.total_bytes
    );
    let _ = writeln!(
        out,
        "- **Inventory**: {} skills, {} nodes, {} shards, {} tools, {} vectors",
        r.total_skills, r.total_nodes, r.total_shards, r.total_tools, r.total_vectors
    );
    let _ = writeln!(
        out,
        "- **Idle Context Overhead**: `{} tokens`\n",
        r.idle_context_tokens
    );
    let _ = writeln!(
        out,
        "| Bundle | Version | Skills | Size (B) | Nodes | Tools | CRC32 | Signed |"
    );
    let _ = writeln!(out, "| --- | --- | --- | ---: | ---: | ---: | --- | --- |");
    for e in &r.entries {
        let _ = writeln!(
            out,
            "| `{}` | `{}` | {} | {} | {} | {} | `0x{:08x}` | {} |",
            e.path,
            e.bundle_version,
            e.skills.join(", "),
            e.bytes,
            e.nodes,
            e.tools,
            e.crc32,
            if e.has_signature { "yes" } else { "no" }
        );
    }
    if !r.invalid.is_empty() {
        let _ = writeln!(out, "\n## Invalid Bundles\n");
        for inv in &r.invalid {
            let _ = writeln!(out, "- `{}` ({} bytes): {}", inv.path, inv.bytes, inv.error);
        }
    }
    out.trim_end().to_string()
}

fn render_json(r: &CatalogReport) -> String {
    let mut entries_json = String::new();
    for (idx, e) in r.entries.iter().enumerate() {
        if idx > 0 {
            entries_json.push(',');
        }
        let skills: Vec<String> = e
            .skills
            .iter()
            .map(|s| format!("\"{}\"", escape_json(s)))
            .collect();
        let _ = write!(
            entries_json,
            "{{\"path\":\"{}\",\"bundle_name\":\"{}\",\"bundle_version\":\"{}\",\
             \"bytes\":{},\"crc32\":\"0x{:08x}\",\"sha256\":\"{}\",\"skills\":[{}],\
             \"nodes\":{},\"shards\":{},\"tools\":{},\"vectors\":{},\"max_shard_tokens\":{},\
             \"has_signature\":{},\"idle_context_tokens\":{}}}",
            escape_json(&e.path),
            escape_json(&e.bundle_name),
            escape_json(&e.bundle_version),
            e.bytes,
            e.crc32,
            e.sha256,
            skills.join(","),
            e.nodes,
            e.shards,
            e.tools,
            e.vectors,
            e.max_shard_tokens,
            e.has_signature,
            e.idle_context_tokens
        );
    }

    let mut invalid_json = String::new();
    for (idx, inv) in r.invalid.iter().enumerate() {
        if idx > 0 {
            invalid_json.push(',');
        }
        let _ = write!(
            invalid_json,
            "{{\"path\":\"{}\",\"bytes\":{},\"error\":\"{}\"}}",
            escape_json(&inv.path),
            inv.bytes,
            escape_json(&inv.error)
        );
    }

    format!(
        "{{\"catalog_version\":{},\"root_dir\":\"{}\",\"total_bundles\":{},\
         \"valid_bundles\":{},\"invalid_bundles\":{},\"total_bytes\":{},\
         \"total_skills\":{},\"total_nodes\":{},\"total_shards\":{},\"total_tools\":{},\
         \"total_vectors\":{},\"idle_context_tokens\":{},\"bundles\":[{}],\"invalid\":[{}]}}",
        r.catalog_version,
        escape_json(&r.root_dir),
        r.total_bundles,
        r.valid_bundles,
        r.invalid_bundles,
        r.total_bytes,
        r.total_skills,
        r.total_nodes,
        r.total_shards,
        r.total_tools,
        r.total_vectors,
        r.idle_context_tokens,
        entries_json,
        invalid_json
    )
}

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};
    use taut_compiler::{compile_sources, CompileOptions};

    #[test]
    fn scan_catalog_is_deterministic_recursive_and_flags_corrupted_bundles() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("taut_catalog_unit_{nanos}"));
        let sub = dir.join("nested");
        fs::create_dir_all(&sub).expect("mkdir");

        let billing = include_str!("../../../examples/multi-skill/billing_refund.taut.toml");
        let git = include_str!("../../../examples/multi-skill/git_release.taut.toml");
        let b1 = compile_sources(&[billing], &CompileOptions::new("billing", "0.7.0"))
            .expect("b1")
            .bytes;
        let b2 = compile_sources(&[git], &CompileOptions::new("git", "0.7.0"))
            .expect("b2")
            .bytes;

        fs::write(dir.join("a_billing.taut"), &b1).expect("write b1");
        fs::write(sub.join("b_git.taut"), &b2).expect("write b2");
        fs::write(dir.join("z_corrupt.taut"), b"not-a-valid-taut-bundle").expect("write corrupt");

        let r1 = scan_catalog(&dir, true).expect("scan 1");
        let r2 = scan_catalog(&dir, true).expect("scan 2");
        assert_eq!(r1, r2);
        assert_eq!(r1.total_bundles, 3);
        assert_eq!(r1.valid_bundles, 2);
        assert_eq!(r1.invalid_bundles, 1);
        assert_eq!(r1.idle_context_tokens, 0);
        assert_eq!(r1.entries[0].path, "a_billing.taut");
        assert_eq!(r1.entries[1].path, "nested/b_git.taut");
        assert_eq!(r1.invalid[0].path, "z_corrupt.taut");

        let _ = fs::remove_dir_all(&dir);
    }
}
