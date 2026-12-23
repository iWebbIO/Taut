use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_fingerprint_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn fingerprint_detects_identical_sections_across_bundle_versions() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let b1 = dir.join("ops-v1.taut");
    let b2 = dir.join("ops-v2.taut");
    let m1 = root.join("examples/multi-skill/incident_triage.taut.toml");
    let m2 = root.join("examples/multi-skill/billing_refund.taut.toml");

    // Compile v1.0.0 and v2.0.0 with identical skills (metadata differs; shards/tools/vectors/graph match)
    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            m2.to_str().unwrap(),
            "--name",
            "workspace-ops",
            "--version",
            "1.0.0",
            "-o",
            b1.to_str().unwrap(),
        ])
        .status()
        .expect("compile v1")
        .success());

    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            m2.to_str().unwrap(),
            "--name",
            "workspace-ops",
            "--version",
            "2.0.0",
            "-o",
            b2.to_str().unwrap(),
        ])
        .status()
        .expect("compile v2")
        .success());

    let out = Command::new(bin)
        .args([
            "fingerprint",
            b1.to_str().unwrap(),
            b2.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("fingerprint");
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).expect("utf8");
    assert!(stdout.contains("\"bundle_count\":2"));
    assert!(stdout.contains("\"shared_section_count\":4"));

    let _ = fs::remove_dir_all(&dir);
}
