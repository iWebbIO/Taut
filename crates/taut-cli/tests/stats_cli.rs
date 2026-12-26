use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_stats_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn stats_prints_one_line_and_json_summary() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let bundle = dir.join("workspace-ops.taut");
    let m1 = root.join("examples/multi-skill/incident_triage.taut.toml");
    let m2 = root.join("examples/multi-skill/billing_refund.taut.toml");

    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            m2.to_str().unwrap(),
            "--name",
            "workspace-ops",
            "--version",
            "2.9.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    let text = Command::new(bin)
        .args(["stats", bundle.to_str().unwrap()])
        .output()
        .expect("stats text");
    assert!(text.status.success());
    let text_out = String::from_utf8(text.stdout).expect("utf8");
    assert!(text_out.contains("idle_tokens=0"));
    assert_eq!(text_out.lines().count(), 1);

    let json = Command::new(bin)
        .args(["stats", bundle.to_str().unwrap(), "--json"])
        .output()
        .expect("stats json");
    assert!(json.status.success());
    let json_out = String::from_utf8(json.stdout).expect("utf8");
    assert!(json_out.contains("\"skill_count\":2"));
    assert!(json_out.contains("\"idle_context_tokens\":0"));

    let _ = fs::remove_dir_all(&dir);
}
