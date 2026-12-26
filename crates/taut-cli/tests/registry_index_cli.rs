use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "taut_registry_index_{label}_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn registry_index_builds_verifies_and_detects_drift() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");
    let reg_dir = dir.join("registry");
    fs::create_dir_all(&reg_dir).expect("create registry dir");

    let b1 = reg_dir.join("incident.taut");
    let b2 = reg_dir.join("billing.taut");
    let index_file = dir.join("index.json");

    let m1 = root.join("examples/multi-skill/incident_triage.taut.toml");
    let m2 = root.join("examples/multi-skill/billing_refund.taut.toml");

    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            "--name",
            "incident",
            "--version",
            "1.0.0",
            "-o",
            b1.to_str().unwrap(),
        ])
        .status()
        .expect("compile b1")
        .success());
    assert!(Command::new(bin)
        .args([
            "compile",
            m2.to_str().unwrap(),
            "--name",
            "billing",
            "--version",
            "1.0.0",
            "-o",
            b2.to_str().unwrap(),
        ])
        .status()
        .expect("compile b2")
        .success());

    // Build index
    let build = Command::new(bin)
        .args([
            "registry-index",
            reg_dir.to_str().unwrap(),
            "-o",
            index_file.to_str().unwrap(),
            "--strict",
        ])
        .output()
        .expect("build index");
    assert!(build.status.success());
    let json = fs::read_to_string(&index_file).expect("read index");
    assert!(json.contains("\"bundle_count\":2"));
    assert!(json.contains("\"bundle_name\":\"billing\""));
    assert!(json.contains("\"bundle_name\":\"incident\""));
    assert!(json.contains("\"max_side_effect\":\"external_irreversible\""));
    assert!(json.contains("\"idle_context_tokens\":0"));

    // Verify clean
    let verify_ok = Command::new(bin)
        .args([
            "registry-index",
            reg_dir.to_str().unwrap(),
            "--verify",
            index_file.to_str().unwrap(),
            "--strict",
        ])
        .output()
        .expect("verify clean");
    assert!(verify_ok.status.success());

    // Adding an extra bundle fails under --strict
    let b3 = reg_dir.join("extra.taut");
    fs::copy(&b1, &b3).expect("copy extra");
    let verify_extra = Command::new(bin)
        .args([
            "registry-index",
            reg_dir.to_str().unwrap(),
            "--verify",
            index_file.to_str().unwrap(),
            "--strict",
        ])
        .output()
        .expect("verify extra");
    assert!(!verify_extra.status.success());

    // Removing a tracked bundle fails even without --strict
    fs::remove_file(&b3).expect("rm extra");
    fs::remove_file(&b2).expect("rm b2");
    let verify_missing = Command::new(bin)
        .args([
            "registry-index",
            reg_dir.to_str().unwrap(),
            "--verify",
            index_file.to_str().unwrap(),
        ])
        .output()
        .expect("verify missing");
    assert!(!verify_missing.status.success());

    let _ = fs::remove_dir_all(&dir);
}
