use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use taut_format::{crc32, SideEffectClass, TautBundle, IDLE_CONTEXT_TOKENS};

use crate::lock_cmd::sha256_hex;

const REGISTRY_INDEX_USAGE: &str = "\
USAGE:
    taut registry-index <DIR> [OPTIONS]

OPTIONS:
    -o, --out <INDEX.json>      Write deterministic JSON registry index to FILE (default: stdout)
    --verify <INDEX.json>       Verify <DIR> against an existing registry index JSON
    --strict                    Fail on duplicate name@version pairs (build) or extra bundles (verify)
    -h, --help                  Print help information";

#[derive(Debug, Clone, PartialEq, Eq)]
struct RegistryEntry {
    path: String,
    bundle_name: String,
    bundle_version: String,
    bytes: usize,
    crc32: String,
    sha256: String,
    skill_count: usize,
    node_count: usize,
    tool_count: usize,
    shard_count: usize,
    vector_dim: u16,
    max_side_effect: String,
}

#[derive(Debug, Clone)]
struct RegistryIndex {
    entries: Vec<RegistryEntry>,
    index_sha256: String,
}

/// Executes `taut registry-index <DIR> [OPTIONS]`.
pub fn cmd_registry_index(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(REGISTRY_INDEX_USAGE.to_string());
    }

    let mut dir_path: Option<PathBuf> = None;
    let mut out_path: Option<PathBuf> = None;
    let mut verify_path: Option<PathBuf> = None;
    let mut strict = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--out" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for -o/--out".to_string())?;
                out_path = Some(PathBuf::from(val));
            }
            "--verify" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --verify".to_string())?;
                verify_path = Some(PathBuf::from(val));
            }
            "--strict" => strict = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut registry-index'"));
            }
            positional => {
                if dir_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{positional}' for 'taut registry-index'"
                    ));
                }
                dir_path = Some(PathBuf::from(positional));
            }
        }
        i += 1;
    }

    let root = dir_path
        .ok_or_else(|| "taut registry-index requires a <DIR> directory path".to_string())?;
    if !root.is_dir() {
        return Err(format!("'{}' is not a directory", root.display()));
    }

    let live = build_index(&root, strict)?;

    if let Some(vpath) = verify_path {
        let raw_expected = fs::read_to_string(&vpath)
            .map_err(|err| format!("failed to read index '{}': {err}", vpath.display()))?;
        let expected_map = parse_expected_digests(&raw_expected)?;
        let live_map: BTreeMap<&str, (&str, &str, usize)> = live
            .entries
            .iter()
            .map(|e| {
                (
                    e.path.as_str(),
                    (e.sha256.as_str(), e.crc32.as_str(), e.bytes),
                )
            })
            .collect();

        let mut mismatches: Vec<String> = Vec::new();
        for (path, (exp_sha, exp_crc, exp_bytes)) in &expected_map {
            match live_map.get(path.as_str()) {
                None => mismatches.push(format!("missing bundle: {path}")),
                Some((act_sha, act_crc, act_bytes)) => {
                    if act_sha != &exp_sha.as_str()
                        || act_crc != &exp_crc.as_str()
                        || act_bytes != exp_bytes
                    {
                        mismatches.push(format!(
                            "modified bundle: {path} (expected sha256={exp_sha}, got {act_sha})"
                        ));
                    }
                }
            }
        }
        if strict {
            for path in live_map.keys() {
                if !expected_map.contains_key(*path) {
                    mismatches.push(format!("unexpected extra bundle: {path}"));
                }
            }
        }

        if mismatches.is_empty() {
            return Ok(format!(
                "taut registry-index: OK ({} bundle(s) verified, index_sha256={})",
                expected_map.len(),
                live.index_sha256
            ));
        } else {
            return Err(format!(
                "taut registry-index: FAILED ({} mismatch(es))\n  - {}",
                mismatches.len(),
                mismatches.join("\n  - ")
            ));
        }
    }

    let rendered = render_index_json(&live);
    if let Some(out) = out_path {
        if let Some(parent) = out.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|err| {
                    format!(
                        "failed to create parent directory '{}': {err}",
                        parent.display()
                    )
                })?;
            }
        }
        fs::write(&out, format!("{rendered}\n"))
            .map_err(|err| format!("failed to write '{}': {err}", out.display()))?;
        Ok(format!(
            "taut registry-index: wrote {} ({} bundle(s), index_sha256={})",
            out.display(),
            live.entries.len(),
            live.index_sha256
        ))
    } else {
        Ok(rendered)
    }
}

fn collect_taut_files(current: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(current)
        .map_err(|err| format!("failed to read directory '{}': {err}", current.display()))?;
    for entry in entries {
        let entry = entry.map_err(|err| format!("failed to read directory entry: {err}"))?;
        let path = entry.path();
        if path.is_dir() {
            collect_taut_files(&path, out)?;
        } else if path.extension().and_then(|e| e.to_str()) == Some("taut") {
            out.push(path);
        }
    }
    Ok(())
}

fn side_effect_rank(class: SideEffectClass) -> u8 {
    match class {
        SideEffectClass::ReadOnly => 1,
        SideEffectClass::IdempotentWrite => 2,
        SideEffectClass::StateMutating => 3,
        SideEffectClass::ExternalIrreversible => 4,
    }
}

fn rank_to_label(rank: u8) -> &'static str {
    match rank {
        0 => "none",
        1 => "read_only",
        2 => "idempotent_write",
        3 => "state_mutating",
        _ => "external_irreversible",
    }
}

fn build_index(root: &Path, strict: bool) -> Result<RegistryIndex, String> {
    let mut files = Vec::new();
    collect_taut_files(root, &mut files)?;
    files.sort();

    let mut entries = Vec::with_capacity(files.len());
    let mut seen_coords: BTreeSet<(String, String)> = BTreeSet::new();

    for path in files {
        let raw = fs::read(&path)
            .map_err(|err| format!("failed to read bundle '{}': {err}", path.display()))?;
        let bundle = TautBundle::decode(&raw)
            .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");

        let meta = bundle.metadata();
        let coord = (meta.bundle_name.clone(), meta.bundle_version.clone());
        if strict && !seen_coords.insert(coord.clone()) {
            return Err(format!(
                "duplicate bundle coordinate '{}@{}' detected under --strict (at '{}')",
                coord.0, coord.1, rel
            ));
        }

        let mut max_rank = 0u8;
        let mut skill_prefixes: BTreeSet<String> = BTreeSet::new();
        for tool in bundle.tools().tools() {
            max_rank = max_rank.max(side_effect_rank(tool.side_effect_class));
            if let Some((prefix, _)) = tool.name.split_once("::") {
                skill_prefixes.insert(prefix.to_string());
            }
        }
        let skill_count = skill_prefixes
            .len()
            .max(if bundle.graph().nodes().is_empty() {
                0
            } else {
                1
            });

        entries.push(RegistryEntry {
            path: rel,
            bundle_name: meta.bundle_name.clone(),
            bundle_version: meta.bundle_version.clone(),
            bytes: raw.len(),
            crc32: format!("0x{:08x}", crc32(&raw)),
            sha256: sha256_hex(&raw),
            skill_count,
            node_count: bundle.graph().nodes().len(),
            tool_count: bundle.tools().tools().len(),
            shard_count: bundle.shards().shards().len(),
            vector_dim: bundle.vectors().vector_dim(),
            max_side_effect: rank_to_label(max_rank).to_string(),
        });
    }

    entries.sort_by(|a, b| a.path.cmp(&b.path));
    let mut canonical = String::new();
    for e in &entries {
        let _ = writeln!(
            canonical,
            "{}|{}|{}|{}|{}|{}",
            e.path, e.bundle_name, e.bundle_version, e.bytes, e.crc32, e.sha256
        );
    }
    let index_sha256 = sha256_hex(canonical.as_bytes());

    Ok(RegistryIndex {
        entries,
        index_sha256,
    })
}

fn render_index_json(idx: &RegistryIndex) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"index_version\":1,\"bundle_count\":{},\"idle_context_tokens\":{},\"index_sha256\":{},\"bundles\":[",
        idx.entries.len(),
        IDLE_CONTEXT_TOKENS,
        json_str(&idx.index_sha256),
    );
    for (i, e) in idx.entries.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"path\":{},\"bundle_name\":{},\"bundle_version\":{},\"bytes\":{},\"crc32\":{},\"sha256\":{},\"skill_count\":{},\"node_count\":{},\"tool_count\":{},\"shard_count\":{},\"vector_dim\":{},\"max_side_effect\":{}}}",
            json_str(&e.path),
            json_str(&e.bundle_name),
            json_str(&e.bundle_version),
            e.bytes,
            json_str(&e.crc32),
            json_str(&e.sha256),
            e.skill_count,
            e.node_count,
            e.tool_count,
            e.shard_count,
            e.vector_dim,
            json_str(&e.max_side_effect),
        );
    }
    out.push_str("]}");
    out
}

/// Extracts `(path -> (sha256, crc32, bytes))` from a `taut registry-index` JSON file.
fn parse_expected_digests(
    content: &str,
) -> Result<BTreeMap<String, (String, String, usize)>, String> {
    let marker = "\"bundles\":[";
    let start = content
        .find(marker)
        .ok_or_else(|| "invalid registry index JSON: missing \"bundles\" array".to_string())?
        + marker.len();
    let rest = &content[start..];
    let end = rest
        .rfind(']')
        .ok_or_else(|| "invalid registry index JSON: unterminated \"bundles\" array".to_string())?;
    let body = rest[..end].trim();

    let mut out = BTreeMap::new();
    if body.is_empty() {
        return Ok(out);
    }

    for obj in split_top_level_objects(body)? {
        let path = extract_json_string(&obj, "path")?;
        let sha256 = extract_json_string(&obj, "sha256")?;
        let crc = extract_json_string(&obj, "crc32")?;
        let bytes = extract_json_usize(&obj, "bytes")?;
        out.insert(path, (sha256, crc, bytes));
    }
    Ok(out)
}

fn split_top_level_objects(s: &str) -> Result<Vec<String>, String> {
    let mut objs = Vec::new();
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escape = false;
    let mut start: Option<usize> = None;

    for (idx, ch) in s.char_indices() {
        if in_str {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' => {
                if depth == 0 {
                    start = Some(idx);
                }
                depth += 1;
            }
            '}' => {
                if depth == 0 {
                    return Err("invalid registry index JSON: unmatched '}'".to_string());
                }
                depth -= 1;
                if depth == 0 {
                    if let Some(st) = start.take() {
                        objs.push(s[st..=idx].to_string());
                    }
                }
            }
            _ => {}
        }
    }
    if depth != 0 {
        return Err("invalid registry index JSON: unclosed object".to_string());
    }
    Ok(objs)
}

fn extract_json_string(obj: &str, key: &str) -> Result<String, String> {
    let pat = format!("\"{key}\":\"");
    let start = obj
        .find(&pat)
        .ok_or_else(|| format!("missing string key '{key}' in registry entry"))?
        + pat.len();
    let mut out = String::new();
    let mut escape = false;
    for ch in obj[start..].chars() {
        if escape {
            match ch {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => out.push(other),
            }
            escape = false;
        } else if ch == '\\' {
            escape = true;
        } else if ch == '"' {
            return Ok(out);
        } else {
            out.push(ch);
        }
    }
    Err(format!("unterminated string value for key '{key}'"))
}

fn extract_json_usize(obj: &str, key: &str) -> Result<usize, String> {
    let pat = format!("\"{key}\":");
    let start = obj
        .find(&pat)
        .ok_or_else(|| format!("missing integer key '{key}' in registry entry"))?
        + pat.len();
    let digits: String = obj[start..]
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits
        .parse::<usize>()
        .map_err(|_| format!("invalid integer value for key '{key}'"))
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
    fn parse_expected_digests_roundtrips_rendered_index() {
        let idx = RegistryIndex {
            entries: vec![RegistryEntry {
                path: "ops/a.taut".to_string(),
                bundle_name: "ops".to_string(),
                bundle_version: "1.0.0".to_string(),
                bytes: 512,
                crc32: "0x12345678".to_string(),
                sha256: "abcdef".to_string(),
                skill_count: 1,
                node_count: 2,
                tool_count: 1,
                shard_count: 2,
                vector_dim: 128,
                max_side_effect: "read_only".to_string(),
            }],
            index_sha256: "deadbeef".to_string(),
        };
        let json = render_index_json(&idx);
        let parsed = parse_expected_digests(&json).expect("parse");
        assert_eq!(
            parsed["ops/a.taut"],
            ("abcdef".to_string(), "0x12345678".to_string(), 512)
        );
    }
}
