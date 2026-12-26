use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_degree_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn degree_reports_fan_in_out_and_enforces_max_out() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let bundle = dir.join("workspace-ops.taut");
    let m1 = root.join("examples/multi-skill/incident_triage.taut.toml");

    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            "--name",
            "workspace-ops",
            "--version",
            "3.2.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    let ok = Command::new(bin)
        .args([
            "degree",
            bundle.to_str().unwrap(),
            "--max-out",
            "32",
            "--json",
        ])
        .output()
        .expect("degree ok");
    assert!(ok.status.success());
    let stdout = String::from_utf8(ok.stdout).expect("utf8");
    assert!(stdout.contains("\"idle_context_tokens\":0"));
    assert!(stdout.contains("\"max_out_degree\":"));

    let fail = Command::new(bin)
        .args(["degree", bundle.to_str().unwrap(), "--max-out", "0"])
        .output()
        .expect("degree fail");
    assert!(!fail.status.success());

    let _ = fs::remove_dir_all(&dir);
}
