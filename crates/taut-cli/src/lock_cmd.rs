use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_compiler::CompileConfig;
use taut_format::{crc32, TautBundle, IDLE_CONTEXT_TOKENS};

const LOCK_VERSION: u32 = 1;

const LOCK_USAGE: &str = "\
USAGE:
    taut lock <MANIFEST.taut.toml>... --bundle <BUNDLE.taut> [OPTIONS]
    taut lock --check <LOCKFILE> [OPTIONS]

OPTIONS:
    -b, --bundle <FILE>        Path to compiled .taut bundle (required when generating; optional override for --check)
    -o, --out <FILE>           Output lockfile path (default: taut.lock)
    --check <FILE>             Verify an existing lockfile against source manifests and bundle
    --vector-dim <N>           Compiler vector dimension recorded in lockfile (default: bundle dim)
    --collision-threshold <F>  Compiler collision threshold recorded in lockfile (default: 0.92)
    --json                     Emit machine-readable JSON report
    -h, --help                 Print help information";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockedSource {
    pub path: String,
    pub bytes: usize,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lockfile {
    pub lock_version: u32,
    pub bundle_path: String,
    pub bundle_name: String,
    pub bundle_version: String,
    pub bundle_bytes: usize,
    pub bundle_crc32: u32,
    pub bundle_sha256: String,
    pub vector_dim: u16,
    pub collision_threshold: f32,
    pub compiled_at_epoch_secs: u64,
    pub idle_context_tokens: usize,
    pub sources: Vec<LockedSource>,
}

#[derive(Debug, Clone)]
pub struct LockCheckReport {
    pub passed: bool,
    pub lockfile_path: String,
    pub bundle_path: String,
    pub bundle_name: String,
    pub bundle_version: String,
    pub sources_checked: usize,
    pub idle_context_tokens: usize,
    pub mismatches: Vec<String>,
}

pub fn cmd_lock(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(LOCK_USAGE.to_string());
    }

    let mut manifests: Vec<PathBuf> = Vec::new();
    let mut bundle_path: Option<PathBuf> = None;
    let mut out_path = PathBuf::from("taut.lock");
    let mut check_path: Option<PathBuf> = None;
    let mut vector_dim_override: Option<u16> = None;
    let mut collision_threshold = CompileConfig::default().collision_threshold;
    let mut json_mode = false;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "-b" | "--bundle" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --bundle".to_string())?;
                bundle_path = Some(PathBuf::from(val));
            }
            "-o" | "--out" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --out".to_string())?;
                out_path = PathBuf::from(val);
            }
            "--check" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --check".to_string())?;
                check_path = Some(PathBuf::from(val));
            }
            "--vector-dim" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --vector-dim".to_string())?;
                let dim: u16 = val
                    .parse()
                    .map_err(|_| format!("invalid --vector-dim '{val}' (expected u16)"))?;
                if dim == 0 {
                    return Err("--vector-dim must be >= 1".to_string());
                }
                vector_dim_override = Some(dim);
            }
            "--collision-threshold" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --collision-threshold".to_string())?;
                let thresh: f32 = val.parse().map_err(|_| {
                    format!("invalid --collision-threshold '{val}' (expected float in [0.0, 1.0])")
                })?;
                if !thresh.is_finite() || !(0.0..=1.0).contains(&thresh) {
                    return Err(
                        "--collision-threshold must be finite and within [0.0, 1.0]".to_string()
                    );
                }
                collision_threshold = thresh;
            }
            "--json" => {
                json_mode = true;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut lock'"));
            }
            positional => {
                manifests.push(PathBuf::from(positional));
            }
        }
        idx += 1;
    }

    if let Some(lock_path) = check_path {
        let report = verify_lockfile(&lock_path, bundle_path.as_deref())?;
        let rendered = if json_mode {
            render_check_json(&report)
        } else {
            render_check_human(&report)
        };
        return if report.passed {
            Ok(rendered)
        } else {
            Err(rendered)
        };
    }

    if manifests.is_empty() {
        return Err(
            "taut lock requires at least one <MANIFEST.taut.toml> path or --check <LOCKFILE>"
                .to_string(),
        );
    }
    let b_path = bundle_path.ok_or_else(|| {
        "taut lock requires -b/--bundle <BUNDLE.taut> when generating a lockfile".to_string()
    })?;

    let lockfile = build_lockfile(
        &manifests,
        &b_path,
        vector_dim_override,
        collision_threshold,
    )?;
    let serialized = serialize_lockfile(&lockfile);
    fs::write(&out_path, &serialized)
        .map_err(|err| format!("failed to write lockfile '{}': {err}", out_path.display()))?;

    if json_mode {
        Ok(render_generate_json(&lockfile, &out_path))
    } else {
        Ok(render_generate_human(&lockfile, &out_path))
    }
}

pub fn build_lockfile(
    manifest_paths: &[PathBuf],
    bundle_path: &PathBuf,
    vector_dim_override: Option<u16>,
    collision_threshold: f32,
) -> Result<Lockfile, String> {
    let raw_bundle = fs::read(bundle_path)
        .map_err(|err| format!("failed to read bundle '{}': {err}", bundle_path.display()))?;
    let bundle = TautBundle::decode(&raw_bundle)
        .map_err(|err| format!("invalid bundle '{}': {err}", bundle_path.display()))?;

    let vector_dim = vector_dim_override.unwrap_or(bundle.vectors().vector_dim());
    let mut sources = Vec::with_capacity(manifest_paths.len());
    for path in manifest_paths {
        let raw_src = fs::read(path)
            .map_err(|err| format!("failed to read manifest '{}': {err}", path.display()))?;
        sources.push(LockedSource {
            path: path.to_string_lossy().replace('\\', "/"),
            bytes: raw_src.len(),
            sha256: sha256_hex(&raw_src),
        });
    }
    sources.sort_by(|a, b| a.path.cmp(&b.path));
    sources.dedup_by(|a, b| a.path == b.path);

    let meta = bundle.metadata();
    Ok(Lockfile {
        lock_version: LOCK_VERSION,
        bundle_path: bundle_path.to_string_lossy().replace('\\', "/"),
        bundle_name: meta.bundle_name.clone(),
        bundle_version: meta.bundle_version.clone(),
        bundle_bytes: raw_bundle.len(),
        bundle_crc32: crc32(&raw_bundle),
        bundle_sha256: sha256_hex(&raw_bundle),
        vector_dim,
        collision_threshold,
        compiled_at_epoch_secs: meta.compiled_at_epoch_secs,
        idle_context_tokens: IDLE_CONTEXT_TOKENS,
        sources,
    })
}

pub fn serialize_lockfile(lock: &Lockfile) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Auto-generated by taut lock. Do not edit manually.");
    let _ = writeln!(out, "lock_version = {}", lock.lock_version);
    let _ = writeln!(out);
    let _ = writeln!(out, "[bundle]");
    let _ = writeln!(out, "path = \"{}\"", escape_toml(&lock.bundle_path));
    let _ = writeln!(out, "name = \"{}\"", escape_toml(&lock.bundle_name));
    let _ = writeln!(out, "version = \"{}\"", escape_toml(&lock.bundle_version));
    let _ = writeln!(out, "bytes = {}", lock.bundle_bytes);
    let _ = writeln!(out, "crc32 = \"0x{:08x}\"", lock.bundle_crc32);
    let _ = writeln!(out, "sha256 = \"{}\"", lock.bundle_sha256);
    let _ = writeln!(out, "vector_dim = {}", lock.vector_dim);
    let _ = writeln!(out, "collision_threshold = {:.4}", lock.collision_threshold);
    let _ = writeln!(
        out,
        "compiled_at_epoch_secs = {}",
        lock.compiled_at_epoch_secs
    );
    let _ = writeln!(out, "idle_context_tokens = {}", lock.idle_context_tokens);

    for src in &lock.sources {
        let _ = writeln!(out);
        let _ = writeln!(out, "[[sources]]");
        let _ = writeln!(out, "path = \"{}\"", escape_toml(&src.path));
        let _ = writeln!(out, "bytes = {}", src.bytes);
        let _ = writeln!(out, "sha256 = \"{}\"", src.sha256);
    }
    out
}

pub fn parse_lockfile(content: &str) -> Result<Lockfile, String> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Section {
        Root,
        Bundle,
        Source,
    }

    let mut section = Section::Root;
    let mut lock_version: Option<u32> = None;
    let mut bundle_path: Option<String> = None;
    let mut bundle_name: Option<String> = None;
    let mut bundle_version: Option<String> = None;
    let mut bundle_bytes: Option<usize> = None;
    let mut bundle_crc32: Option<u32> = None;
    let mut bundle_sha256: Option<String> = None;
    let mut vector_dim: Option<u16> = None;
    let mut collision_threshold: Option<f32> = None;
    let mut compiled_at_epoch_secs: Option<u64> = None;
    let mut idle_context_tokens: Option<usize> = None;

    let mut sources: Vec<LockedSource> = Vec::new();
    let mut cur_src_path: Option<String> = None;
    let mut cur_src_bytes: Option<usize> = None;
    let mut cur_src_sha256: Option<String> = None;

    let flush_source = |sources: &mut Vec<LockedSource>,
                        p: &mut Option<String>,
                        b: &mut Option<usize>,
                        s: &mut Option<String>|
     -> Result<(), String> {
        if p.is_some() || b.is_some() || s.is_some() {
            let path = p
                .take()
                .ok_or_else(|| "[[sources]] entry missing 'path'".to_string())?;
            let bytes = b
                .take()
                .ok_or_else(|| format!("[[sources]] '{path}' missing 'bytes'"))?;
            let sha256 = s
                .take()
                .ok_or_else(|| format!("[[sources]] '{path}' missing 'sha256'"))?;
            sources.push(LockedSource {
                path,
                bytes,
                sha256,
            });
        }
        Ok(())
    };

    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed == "[bundle]" {
            flush_source(
                &mut sources,
                &mut cur_src_path,
                &mut cur_src_bytes,
                &mut cur_src_sha256,
            )?;
            section = Section::Bundle;
            continue;
        }
        if trimmed == "[[sources]]" {
            flush_source(
                &mut sources,
                &mut cur_src_path,
                &mut cur_src_bytes,
                &mut cur_src_sha256,
            )?;
            section = Section::Source;
            continue;
        }
        let Some((lhs, rhs)) = trimmed.split_once('=') else {
            return Err(format!(
                "line {line_no}: expected 'key = value' in lockfile"
            ));
        };
        let key = lhs.trim();
        let val = rhs.trim();

        match section {
            Section::Root => match key {
                "lock_version" => {
                    lock_version =
                        Some(val.parse().map_err(|_| {
                            format!("line {line_no}: invalid lock_version '{val}'")
                        })?);
                }
                other => {
                    return Err(format!(
                        "line {line_no}: unknown root key '{other}' in lockfile"
                    ));
                }
            },
            Section::Bundle => match key {
                "path" => bundle_path = Some(parse_toml_string(val, line_no)?),
                "name" => bundle_name = Some(parse_toml_string(val, line_no)?),
                "version" => bundle_version = Some(parse_toml_string(val, line_no)?),
                "bytes" => {
                    bundle_bytes =
                        Some(val.parse().map_err(|_| {
                            format!("line {line_no}: invalid bundle bytes '{val}'")
                        })?);
                }
                "crc32" => {
                    let s = parse_toml_string(val, line_no)?;
                    let hex = s.strip_prefix("0x").unwrap_or(&s);
                    bundle_crc32 = Some(
                        u32::from_str_radix(hex, 16)
                            .map_err(|_| format!("line {line_no}: invalid crc32 hex '{s}'"))?,
                    );
                }
                "sha256" => bundle_sha256 = Some(parse_toml_string(val, line_no)?),
                "vector_dim" => {
                    vector_dim = Some(
                        val.parse()
                            .map_err(|_| format!("line {line_no}: invalid vector_dim '{val}'"))?,
                    );
                }
                "collision_threshold" => {
                    collision_threshold = Some(val.parse().map_err(|_| {
                        format!("line {line_no}: invalid collision_threshold '{val}'")
                    })?);
                }
                "compiled_at_epoch_secs" => {
                    compiled_at_epoch_secs = Some(val.parse().map_err(|_| {
                        format!("line {line_no}: invalid compiled_at_epoch_secs '{val}'")
                    })?);
                }
                "idle_context_tokens" => {
                    idle_context_tokens = Some(val.parse().map_err(|_| {
                        format!("line {line_no}: invalid idle_context_tokens '{val}'")
                    })?);
                }
                other => {
                    return Err(format!(
                        "line {line_no}: unknown [bundle] key '{other}' in lockfile"
                    ));
                }
            },
            Section::Source => match key {
                "path" => cur_src_path = Some(parse_toml_string(val, line_no)?),
                "bytes" => {
                    cur_src_bytes =
                        Some(val.parse().map_err(|_| {
                            format!("line {line_no}: invalid source bytes '{val}'")
                        })?);
                }
                "sha256" => cur_src_sha256 = Some(parse_toml_string(val, line_no)?),
                other => {
                    return Err(format!(
                        "line {line_no}: unknown [[sources]] key '{other}' in lockfile"
                    ));
                }
            },
        }
    }

    flush_source(
        &mut sources,
        &mut cur_src_path,
        &mut cur_src_bytes,
        &mut cur_src_sha256,
    )?;

    let lock_version = lock_version.ok_or_else(|| "lockfile missing 'lock_version'".to_string())?;
    if lock_version != LOCK_VERSION {
        return Err(format!(
            "unsupported lock_version {lock_version} (expected {LOCK_VERSION})"
        ));
    }
    if sources.is_empty() {
        return Err("lockfile contains zero [[sources]] entries".to_string());
    }

    Ok(Lockfile {
        lock_version,
        bundle_path: bundle_path.ok_or_else(|| "lockfile missing bundle.path".to_string())?,
        bundle_name: bundle_name.ok_or_else(|| "lockfile missing bundle.name".to_string())?,
        bundle_version: bundle_version
            .ok_or_else(|| "lockfile missing bundle.version".to_string())?,
        bundle_bytes: bundle_bytes.ok_or_else(|| "lockfile missing bundle.bytes".to_string())?,
        bundle_crc32: bundle_crc32.ok_or_else(|| "lockfile missing bundle.crc32".to_string())?,
        bundle_sha256: bundle_sha256.ok_or_else(|| "lockfile missing bundle.sha256".to_string())?,
        vector_dim: vector_dim.ok_or_else(|| "lockfile missing bundle.vector_dim".to_string())?,
        collision_threshold: collision_threshold
            .ok_or_else(|| "lockfile missing bundle.collision_threshold".to_string())?,
        compiled_at_epoch_secs: compiled_at_epoch_secs.unwrap_or(0),
        idle_context_tokens: idle_context_tokens.unwrap_or(IDLE_CONTEXT_TOKENS),
        sources,
    })
}

pub fn verify_lockfile(
    lock_path: &std::path::Path,
    bundle_override: Option<&std::path::Path>,
) -> Result<LockCheckReport, String> {
    let raw_lock = fs::read_to_string(lock_path)
        .map_err(|err| format!("failed to read lockfile '{}': {err}", lock_path.display()))?;
    let lock = parse_lockfile(&raw_lock)
        .map_err(|err| format!("invalid lockfile '{}': {err}", lock_path.display()))?;

    let target_bundle = bundle_override
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(&lock.bundle_path));
    let mut mismatches = Vec::new();

    match fs::read(&target_bundle) {
        Ok(raw_bundle) => {
            if raw_bundle.len() != lock.bundle_bytes {
                mismatches.push(format!(
                    "bundle size mismatch for '{}': expected {} bytes, got {} bytes",
                    target_bundle.display(),
                    lock.bundle_bytes,
                    raw_bundle.len()
                ));
            }
            let actual_crc = crc32(&raw_bundle);
            if actual_crc != lock.bundle_crc32 {
                mismatches.push(format!(
                    "bundle CRC32 mismatch for '{}': expected 0x{:08x}, got 0x{:08x}",
                    target_bundle.display(),
                    lock.bundle_crc32,
                    actual_crc
                ));
            }
            let actual_sha = sha256_hex(&raw_bundle);
            if actual_sha != lock.bundle_sha256 {
                mismatches.push(format!(
                    "bundle SHA-256 mismatch for '{}': expected {}, got {}",
                    target_bundle.display(),
                    lock.bundle_sha256,
                    actual_sha
                ));
            }
            match TautBundle::decode(&raw_bundle) {
                Ok(decoded) => {
                    let meta = decoded.metadata();
                    if meta.bundle_name != lock.bundle_name {
                        mismatches.push(format!(
                            "bundle name mismatch: expected '{}', got '{}'",
                            lock.bundle_name, meta.bundle_name
                        ));
                    }
                    if meta.bundle_version != lock.bundle_version {
                        mismatches.push(format!(
                            "bundle version mismatch: expected '{}', got '{}'",
                            lock.bundle_version, meta.bundle_version
                        ));
                    }
                    if decoded.vectors().vector_dim() != lock.vector_dim {
                        mismatches.push(format!(
                            "bundle vector_dim mismatch: expected {}, got {}",
                            lock.vector_dim,
                            decoded.vectors().vector_dim()
                        ));
                    }
                }
                Err(err) => {
                    mismatches.push(format!(
                        "bundle decode/integrity error for '{}': {err}",
                        target_bundle.display()
                    ));
                }
            }
        }
        Err(err) => {
            mismatches.push(format!(
                "failed to read locked bundle '{}': {err}",
                target_bundle.display()
            ));
        }
    }

    for src in &lock.sources {
        match fs::read(&src.path) {
            Ok(raw_src) => {
                if raw_src.len() != src.bytes {
                    mismatches.push(format!(
                        "source size mismatch for '{}': expected {} bytes, got {} bytes",
                        src.path,
                        src.bytes,
                        raw_src.len()
                    ));
                }
                let actual_sha = sha256_hex(&raw_src);
                if actual_sha != src.sha256 {
                    mismatches.push(format!(
                        "source SHA-256 mismatch for '{}': expected {}, got {}",
                        src.path, src.sha256, actual_sha
                    ));
                }
            }
            Err(err) => {
                mismatches.push(format!(
                    "failed to read locked source '{}': {err}",
                    src.path
                ));
            }
        }
    }

    Ok(LockCheckReport {
        passed: mismatches.is_empty(),
        lockfile_path: lock_path.to_string_lossy().replace('\\', "/"),
        bundle_path: target_bundle.to_string_lossy().replace('\\', "/"),
        bundle_name: lock.bundle_name,
        bundle_version: lock.bundle_version,
        sources_checked: lock.sources.len(),
        idle_context_tokens: IDLE_CONTEXT_TOKENS,
        mismatches,
    })
}

fn render_generate_human(lock: &Lockfile, out_path: &std::path::Path) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "TAUT LOCKFILE WRITTEN: {} ({} v{})",
        out_path.display(),
        lock.bundle_name,
        lock.bundle_version
    );
    let _ = writeln!(
        out,
        "Bundle: {} | {} bytes | CRC32: 0x{:08x} | SHA-256: {}",
        lock.bundle_path, lock.bundle_bytes, lock.bundle_crc32, lock.bundle_sha256
    );
    let _ = writeln!(
        out,
        "Sources pinned: {} | Vector dim: {} | Idle context: {} tokens",
        lock.sources.len(),
        lock.vector_dim,
        lock.idle_context_tokens
    );
    out.trim_end().to_string()
}

fn render_generate_json(lock: &Lockfile, out_path: &std::path::Path) -> String {
    format!(
        "{{\"status\":\"written\",\"lockfile\":\"{}\",\"bundle_path\":\"{}\",\
         \"bundle_name\":\"{}\",\"bundle_version\":\"{}\",\"bundle_bytes\":{},\
         \"bundle_crc32\":\"0x{:08x}\",\"bundle_sha256\":\"{}\",\"sources_pinned\":{},\
         \"idle_context_tokens\":{}}}",
        escape_json(&out_path.to_string_lossy().replace('\\', "/")),
        escape_json(&lock.bundle_path),
        escape_json(&lock.bundle_name),
        escape_json(&lock.bundle_version),
        lock.bundle_bytes,
        lock.bundle_crc32,
        lock.bundle_sha256,
        lock.sources.len(),
        lock.idle_context_tokens
    )
}

fn render_check_human(report: &LockCheckReport) -> String {
    let mut out = String::new();
    let status = if report.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "TAUT LOCK CHECK: {status} ({} v{})",
        report.bundle_name, report.bundle_version
    );
    let _ = writeln!(
        out,
        "Lockfile: {} | Bundle: {} | Sources verified: {} | Idle context: {} tokens",
        report.lockfile_path,
        report.bundle_path,
        report.sources_checked,
        report.idle_context_tokens
    );
    if !report.mismatches.is_empty() {
        let _ = writeln!(out, "Mismatches ({}):", report.mismatches.len());
        for m in &report.mismatches {
            let _ = writeln!(out, "  - {m}");
        }
    }
    out.trim_end().to_string()
}

fn render_check_json(report: &LockCheckReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"passed\":{},\"lockfile\":\"{}\",\"bundle_path\":\"{}\",\
         \"bundle_name\":\"{}\",\"bundle_version\":\"{}\",\"sources_checked\":{},\
         \"idle_context_tokens\":{},\"mismatches\":[",
        report.passed,
        escape_json(&report.lockfile_path),
        escape_json(&report.bundle_path),
        escape_json(&report.bundle_name),
        escape_json(&report.bundle_version),
        report.sources_checked,
        report.idle_context_tokens,
    );
    for (idx, m) in report.mismatches.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "\"{}\"", escape_json(m));
    }
    out.push_str("]}");
    out
}

fn escape_toml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn parse_toml_string(raw: &str, line_no: usize) -> Result<String, String> {
    let bytes = raw.as_bytes();
    if bytes.len() < 2 || bytes[0] != b'"' || bytes[bytes.len() - 1] != b'"' {
        return Err(format!(
            "line {line_no}: expected quoted string, got '{raw}'"
        ));
    }
    let mut out = String::new();
    let mut chars = raw[1..raw.len() - 1].chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            let esc = chars
                .next()
                .ok_or_else(|| format!("line {line_no}: unterminated escape in string"))?;
            match esc {
                '\\' => out.push('\\'),
                '"' => out.push('"'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => {
                    return Err(format!(
                        "line {line_no}: unsupported escape '\\{other}' in lockfile string"
                    ));
                }
            }
        } else {
            out.push(ch);
        }
    }
    Ok(out)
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

/// Zero-dependency FIPS 180-4 SHA-256 hex digest.
pub fn sha256_hex(data: &[u8]) -> String {
    let bytes = sha256_bytes(data);
    let mut hex = String::with_capacity(64);
    for byte in bytes {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Zero-dependency FIPS 180-4 SHA-256 raw 32-byte digest.
pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let off = i * 4;
            *word =
                u32::from_be_bytes([chunk[off], chunk[off + 1], chunk[off + 2], chunk[off + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (idx, word) in h.iter().enumerate() {
        out[idx * 4..idx * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_nist_standard_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn lockfile_round_trips_deterministically() {
        let lock = Lockfile {
            lock_version: 1,
            bundle_path: "dist/ops.taut".to_string(),
            bundle_name: "ops".to_string(),
            bundle_version: "0.5.0".to_string(),
            bundle_bytes: 512,
            bundle_crc32: 0x0a1b_2c3d,
            bundle_sha256: sha256_hex(b"bundle"),
            vector_dim: 64,
            collision_threshold: 0.92,
            compiled_at_epoch_secs: 0,
            idle_context_tokens: 0,
            sources: vec![
                LockedSource {
                    path: "a.taut.toml".to_string(),
                    bytes: 120,
                    sha256: sha256_hex(b"src_a"),
                },
                LockedSource {
                    path: "b.taut.toml".to_string(),
                    bytes: 240,
                    sha256: sha256_hex(b"src_b"),
                },
            ],
        };
        let text = serialize_lockfile(&lock);
        let parsed = parse_lockfile(&text).expect("lockfile should parse");
        assert_eq!(parsed.lock_version, lock.lock_version);
        assert_eq!(parsed.bundle_path, lock.bundle_path);
        assert_eq!(parsed.bundle_crc32, lock.bundle_crc32);
        assert_eq!(parsed.bundle_sha256, lock.bundle_sha256);
        assert_eq!(parsed.sources, lock.sources);
    }

    #[test]
    fn rejects_unsupported_lock_version_and_empty_sources() {
        let bad_ver = "lock_version = 99\n[bundle]\npath = \"x\"\n";
        assert!(parse_lockfile(bad_ver).is_err());
        let no_src = "lock_version = 1\n[bundle]\npath = \"x\"\nname = \"x\"\nversion = \"1\"\nbytes = 1\ncrc32 = \"0x00000001\"\nsha256 = \"aa\"\nvector_dim = 64\ncollision_threshold = 0.92\n";
        assert!(parse_lockfile(no_src).is_err());
    }
}
