use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_snapshot_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn snapshot_records_verifies_and_detects_golden_drift() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let bundle = dir.join("workspace-ops.taut");
    let corpus = dir.join("corpus.toml");
    let snap = dir.join("golden.snap.json");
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
            "1.9.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    fs::write(
        &corpus,
        "[[cases]]\nquery = \"refund customer billing invoice and reverse duplicate stripe charge\"\n[[cases]]\nquery = \"investigate production database outage and check cluster error logs\"\n",
    )
    .expect("write corpus");

    // 1. Record golden snapshot
    let upd = Command::new(bin)
        .args([
            "snapshot",
            bundle.to_str().unwrap(),
            "--corpus",
            corpus.to_str().unwrap(),
            "--snapshot",
            snap.to_str().unwrap(),
            "--update",
            "--json",
        ])
        .output()
        .expect("snapshot update");
    assert!(upd.status.success());
    let upd_out = String::from_utf8(upd.stdout).expect("utf8");
    assert!(upd_out.contains("\"mode\":\"update\""));
    assert!(upd_out.contains("\"queries\":2"));

    // 2. Verify golden snapshot passes
    let ver = Command::new(bin)
        .args([
            "snapshot",
            bundle.to_str().unwrap(),
            "--corpus",
            corpus.to_str().unwrap(),
            "--snapshot",
            snap.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("snapshot verify");
    assert!(ver.status.success());
    let ver_out = String::from_utf8(ver.stdout).expect("utf8");
    assert!(ver_out.contains("\"passed\":true"));
    assert!(ver_out.contains("\"drifted\":false"));

    // 3. Mutate golden snapshot to simulate regression drift
    let tampered = fs::read_to_string(&snap)
        .expect("read snap")
        .replace("\"matched\":true", "\"matched\":false");
    fs::write(&snap, tampered).expect("tamper snap");

    let fail = Command::new(bin)
        .args([
            "snapshot",
            bundle.to_str().unwrap(),
            "--corpus",
            corpus.to_str().unwrap(),
            "--snapshot",
            snap.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("snapshot fail");
    assert!(!fail.status.success());
    let fail_err = String::from_utf8(fail.stderr).expect("utf8");
    assert!(fail_err.contains("\"drifted\":true"));

    let _ = fs::remove_dir_all(&dir);
}
