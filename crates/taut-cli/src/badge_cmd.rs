use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};

const BADGE_USAGE: &str = "\
USAGE:
    taut badge <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --format <svg|markdown|json>  Output badge format (default: svg)
    -o, --output <FILE>           Write badge output to FILE instead of stdout
    -h, --help                    Print help information";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BadgeFormat {
    Svg,
    Markdown,
    Json,
}

/// Executes `taut badge <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_badge(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(BADGE_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut format = BadgeFormat::Svg;
    let mut output_path: Option<PathBuf> = None;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--format" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --format".to_string())?;
                format = match val.as_str() {
                    "svg" => BadgeFormat::Svg,
                    "markdown" | "md" => BadgeFormat::Markdown,
                    "json" => BadgeFormat::Json,
                    other => {
                        return Err(format!(
                            "unsupported --format '{other}' (expected svg, markdown, or json)"
                        ));
                    }
                };
            }
            "-o" | "--output" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for -o/--output".to_string())?;
                output_path = Some(PathBuf::from(val));
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut badge'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut badge'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path = bundle_path.ok_or_else(|| "taut badge requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let sum = bundle.summary();
    let label = format!("taut {} v{}", sum.bundle_name, sum.bundle_version);
    let message = format!(
        "{} idle tokens | {} nodes | verified",
        sum.idle_context_tokens, sum.node_count
    );

    let rendered = match format {
        BadgeFormat::Svg => render_svg(&label, &message),
        BadgeFormat::Markdown => render_markdown(&sum.bundle_name, &sum.bundle_version),
        BadgeFormat::Json => render_json(&label, &message),
    };

    if let Some(out_path) = output_path {
        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|err| {
                    format!("failed to create directory '{}': {err}", parent.display())
                })?;
            }
        }
        fs::write(&out_path, &rendered)
            .map_err(|err| format!("failed to write '{}': {err}", out_path.display()))?;
        Ok(format!(
            "wrote badge ({} bytes) to {}",
            rendered.len(),
            out_path.display()
        ))
    } else {
        Ok(rendered)
    }
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn render_svg(label: &str, message: &str) -> String {
    let left_w = (label.len() * 7 + 16).max(60);
    let right_w = (message.len() * 7 + 16).max(80);
    let total_w = left_w + right_w;
    let left_x = left_w / 2;
    let right_x = left_w + right_w / 2;
    let l_esc = xml_escape(label);
    let m_esc = xml_escape(message);

    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{total_w}\" height=\"20\" role=\"img\" aria-label=\"{l_esc}: {m_esc}\"><rect width=\"{left_w}\" height=\"20\" fill=\"#555\"/><rect x=\"{left_w}\" width=\"{right_w}\" height=\"20\" fill=\"#2ea44f\"/><g fill=\"#fff\" text-anchor=\"middle\" font-family=\"DejaVu Sans,Verdana,Geneva,sans-serif\" font-size=\"11\"><text x=\"{left_x}\" y=\"14\">{l_esc}</text><text x=\"{right_x}\" y=\"14\">{m_esc}</text></g></svg>"
    )
}

fn render_markdown(name: &str, version: &str) -> String {
    let slug_ver = version.replace('-', "--");
    format!(
        "![taut {name} v{version}](https://img.shields.io/badge/taut-v{slug_ver}_{IDLE_CONTEXT_TOKENS}_idle_tokens-2ea44f)"
    )
}

fn render_json(label: &str, message: &str) -> String {
    format!(
        "{{\"schemaVersion\":1,\"label\":{},\"message\":{},\"color\":\"brightgreen\",\"idle_context_tokens\":{}}}",
        json_str(label),
        json_str(message),
        IDLE_CONTEXT_TOKENS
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
    fn xml_escape_handles_special_chars() {
        assert_eq!(xml_escape("a<b>&\"'"), "a&lt;b&gt;&amp;&quot;&#39;");
    }
}
