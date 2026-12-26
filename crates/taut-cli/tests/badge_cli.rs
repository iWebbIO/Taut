use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_badge_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn badge_exports_svg_markdown_and_json_formats() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let bundle = dir.join("workspace-ops.taut");
    let svg_file = dir.join("taut-badge.svg");
    let m1 = root.join("examples/multi-skill/incident_triage.taut.toml");

    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            "--name",
            "workspace-ops",
            "--version",
            "2.5.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    // SVG written to file
    let svg_out = Command::new(bin)
        .args([
            "badge",
            bundle.to_str().unwrap(),
            "--format",
            "svg",
            "-o",
            svg_file.to_str().unwrap(),
        ])
        .output()
        .expect("badge svg");
    assert!(svg_out.status.success());
    let svg = fs::read_to_string(&svg_file).expect("read svg");
    assert!(svg.starts_with("<svg "));
    assert!(svg.contains("0 idle tokens"));
    assert!(svg.contains("workspace-ops v2.5.0"));

    // Shields JSON endpoint
    let json_out = Command::new(bin)
        .args(["badge", bundle.to_str().unwrap(), "--format", "json"])
        .output()
        .expect("badge json");
    assert!(json_out.status.success());
    let json = String::from_utf8(json_out.stdout).expect("utf8");
    assert!(json.contains("\"schemaVersion\":1"));
    assert!(json.contains("\"idle_context_tokens\":0"));

    let _ = fs::remove_dir_all(&dir);
}
