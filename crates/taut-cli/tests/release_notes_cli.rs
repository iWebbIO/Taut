use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("taut_release_notes_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn release_notes_compares_two_bundle_versions_in_markdown() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let old_b = dir.join("ops-v1.taut");
    let new_b = dir.join("ops-v2.taut");
    let notes_file = dir.join("RELEASE_NOTES.md");
    let m1 = root.join("examples/multi-skill/incident_triage.taut.toml");
    let m2 = root.join("examples/multi-skill/billing_refund.taut.toml");

    // v1: incident only; v2: incident + billing (compatible addition)
    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            "--name",
            "workspace-ops",
            "--version",
            "1.0.0",
            "-o",
            old_b.to_str().unwrap(),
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
            new_b.to_str().unwrap(),
        ])
        .status()
        .expect("compile v2")
        .success());

    let out = Command::new(bin)
        .args([
            "release-notes",
            old_b.to_str().unwrap(),
            new_b.to_str().unwrap(),
            "-o",
            notes_file.to_str().unwrap(),
        ])
        .output()
        .expect("release-notes");
    assert!(out.status.success());

    let md = fs::read_to_string(&notes_file).expect("read notes");
    assert!(md.contains("# Release Notes: workspace-ops v1.0.0 -> v2.0.0"));
    assert!(md.contains("**Upgrade Safety Verdict:** `COMPATIBLE`"));
    assert!(md.contains("## Footprint & Structure Delta"));
    assert!(md.contains("**Added:**"));

    let _ = fs::remove_dir_all(&dir);
}
