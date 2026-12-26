use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_compiler::{format_manifest_source, FormatOptions};

const FMT_USAGE: &str = "\
USAGE:
    taut fmt <MANIFEST.taut.toml>... [OPTIONS]

OPTIONS:
    --check         Check if manifests are canonically formatted without modifying files
    -w, --write     Rewrite unformatted manifests in place
    --sort          Deterministically sort triggers, shards, tools, nodes, and transitions
    --json          Emit machine-readable JSON summary (requires --check or --write)
    -h, --help      Print help for fmt";

#[derive(Debug, Clone)]
struct FileFormatReport {
    path: String,
    changed: bool,
    bytes_before: usize,
    bytes_after: usize,
}

pub fn cmd_fmt(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(FMT_USAGE.to_owned());
    }

    let mut files: Vec<PathBuf> = Vec::new();
    let mut check_mode = false;
    let mut write_mode = false;
    let mut sort_sections = false;
    let mut json_mode = false;

    for arg in args {
        match arg.as_str() {
            "--check" => check_mode = true,
            "-w" | "--write" => write_mode = true,
            "--sort" => sort_sections = true,
            "--json" => json_mode = true,
            other if other.starts_with('-') => {
                return Err(format!(
                    "unknown option '{other}' for `taut fmt`. Run `taut fmt --help`."
                ));
            }
            path => files.push(PathBuf::from(path)),
        }
    }

    if files.is_empty() {
        return Err("missing manifest path(s). Run `taut fmt --help`.".to_owned());
    }
    if check_mode && write_mode {
        return Err("`--check` and `--write` cannot be used together".to_owned());
    }
    if !check_mode && !write_mode {
        if json_mode {
            return Err(
                "`--json` requires `--check` or `--write` (stdout mode emits raw .taut.toml)"
                    .to_owned(),
            );
        }
        if files.len() > 1 {
            return Err("formatting multiple manifests requires `--check` or `--write`".to_owned());
        }
    }

    let options = FormatOptions { sort_sections };

    // Single-file stdout mode
    if !check_mode && !write_mode {
        let path = &files[0];
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("failed to read `{}`: {e}", path.display()))?;
        let formatted = format_manifest_source(&raw, options)
            .map_err(|e| format!("failed to parse `{}`: {e}", path.display()))?;
        return Ok(formatted.trim_end_matches('\n').to_owned());
    }

    let mut reports: Vec<FileFormatReport> = Vec::with_capacity(files.len());
    let mut changed_count = 0usize;

    for path in &files {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("failed to read `{}`: {e}", path.display()))?;
        let formatted = format_manifest_source(&raw, options)
            .map_err(|e| format!("failed to parse `{}`: {e}", path.display()))?;
        let changed = raw != formatted;
        if changed {
            changed_count += 1;
            if write_mode {
                fs::write(path, &formatted)
                    .map_err(|e| format!("failed to write `{}`: {e}", path.display()))?;
            }
        }
        reports.push(FileFormatReport {
            path: path.display().to_string(),
            changed,
            bytes_before: raw.len(),
            bytes_after: formatted.len(),
        });
    }

    let ok = !check_mode || changed_count == 0;
    let rendered = if json_mode {
        render_json(
            if check_mode { "check" } else { "write" },
            sort_sections,
            ok,
            changed_count,
            &reports,
        )
    } else {
        render_text(check_mode, changed_count, &reports)
    };

    if !ok {
        return Err(rendered);
    }
    Ok(rendered)
}

fn render_text(check_mode: bool, changed_count: usize, reports: &[FileFormatReport]) -> String {
    let mut out = String::new();
    if check_mode {
        if changed_count == 0 {
            let _ = write!(
                out,
                "taut fmt --check: OK ({} manifest(s) canonically formatted)",
                reports.len()
            );
        } else {
            let _ = writeln!(
                out,
                "taut fmt --check: FAILED ({changed_count}/{} manifest(s) need formatting)",
                reports.len()
            );
            for r in reports.iter().filter(|r| r.changed) {
                let _ = writeln!(
                    out,
                    "  needs-fmt: {} ({} -> {} bytes)",
                    r.path, r.bytes_before, r.bytes_after
                );
            }
            out = out.trim_end_matches('\n').to_owned();
        }
    } else {
        let _ = writeln!(
            out,
            "taut fmt --write: formatted {changed_count}/{} manifest(s)",
            reports.len()
        );
        for r in reports {
            let status = if r.changed { "formatted" } else { "unchanged" };
            let _ = writeln!(
                out,
                "  {status}: {} ({} -> {} bytes)",
                r.path, r.bytes_before, r.bytes_after
            );
        }
        out = out.trim_end_matches('\n').to_owned();
    }
    out
}

fn render_json(
    mode: &str,
    sort_sections: bool,
    ok: bool,
    changed_count: usize,
    reports: &[FileFormatReport],
) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"mode\":\"{mode}\",\"sort\":{sort_sections},\"ok\":{ok},\"checked\":{},\"changed\":{changed_count},\"files\":[",
        reports.len()
    );
    for (idx, r) in reports.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"path\":\"{}\",\"changed\":{},\"bytes_before\":{},\"bytes_after\":{}}}",
            json_escape(&r.path),
            r.changed,
            r.bytes_before,
            r.bytes_after
        );
    }
    out.push_str("]}");
    out
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_file(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        std::env::temp_dir().join(format!("taut_fmt_test_{nanos}_{name}"))
    }

    #[test]
    fn fmt_check_write_and_json_round_trip() {
        let path = temp_file("messy.taut.toml");
        let messy = r#"
[[shards]]
prompt = "Look up invoice status and return concise structured fields for downstream verification."
tokens = 32
id = "s1"

[[triggers]]
priority = 4
min_confidence = 0.6
target_node = "n1"
phrase = "check invoice status"

[[nodes]]
shard = "s1"
id = "n1"

[[nodes.transitions]]
target = "terminal"
condition = "always"
priority = 1

[skill]
entry_node = "n1"
version = "0.1.0"
name = "invoice_check"
"#;
        fs::write(&path, messy).expect("write messy");
        let p = path.to_string_lossy().to_string();

        // --check fails on unformatted file
        let err = cmd_fmt(&[p.clone(), "--check".to_owned(), "--json".to_owned()])
            .expect_err("messy file must fail --check");
        assert!(err.contains("\"ok\":false"));
        assert!(err.contains("\"changed\":1"));

        // --write formats in place
        let write_out = cmd_fmt(&[p.clone(), "--write".to_owned(), "--json".to_owned()])
            .expect("--write should succeed");
        assert!(write_out.contains("\"ok\":true"));
        assert!(write_out.contains("\"changed\":1"));

        // --check now passes
        let check_out = cmd_fmt(&[p.clone(), "--check".to_owned(), "--json".to_owned()])
            .expect("--check should pass after --write");
        assert!(check_out.contains("\"ok\":true"));
        assert!(check_out.contains("\"changed\":0"));

        let _ = fs::remove_file(&path);
    }
}
