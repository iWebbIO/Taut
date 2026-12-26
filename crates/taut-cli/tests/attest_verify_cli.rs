use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("taut_attest_verify_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn attest_verify_cross_checks_lock_index_and_sbom_and_catches_tampering() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let bundle = dir.join("workspace-ops.taut");
    let lock = dir.join("workspace-ops.lock.toml");
    let index = dir.join("index.json");
    let sbom = dir.join("sbom.json");
    let m1 = root.join("examples/multi-skill/incident_triage.taut.toml");
    let m2 = root.join("examples/multi-skill/billing_refund.taut.toml");

    // 1. Compile bundle
    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            m2.to_str().unwrap(),
            "--name",
            "workspace-ops",
            "--version",
            "1.8.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    // 2. Generate lockfile, registry-index, and SBOM
    assert!(Command::new(bin)
        .args([
            "lock",
            m1.to_str().unwrap(),
            m2.to_str().unwrap(),
            "-b",
            bundle.to_str().unwrap(),
            "-o",
            lock.to_str().unwrap(),
        ])
        .status()
        .expect("lock")
        .success());

    assert!(Command::new(bin)
        .args([
            "registry-index",
            dir.to_str().unwrap(),
            "-o",
            index.to_str().unwrap(),
        ])
        .status()
        .expect("registry-index")
        .success());

    assert!(Command::new(bin)
        .args([
            "sbom",
            bundle.to_str().unwrap(),
            "-o",
            sbom.to_str().unwrap(),
        ])
        .status()
        .expect("sbom")
        .success());

    // 3. Cross-verify all three artifacts in one atomic gate
    let pass = Command::new(bin)
        .args([
            "attest-verify",
            bundle.to_str().unwrap(),
            "--lock",
            lock.to_str().unwrap(),
            "--index",
            index.to_str().unwrap(),
            "--sbom",
            sbom.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("attest-verify pass");
    assert!(pass.status.success());
    let stdout = String::from_utf8(pass.stdout).expect("utf8");
    assert!(stdout.contains("\"passed\":true"));
    assert!(stdout.contains("\"idle_context_tokens\":0"));

    // 4. Tamper with SBOM digest and verify attest-verify fails
    fs::write(
        &sbom,
        "{\"name\":\"workspace-ops\",\"version\":\"1.8.0\",\"sha256\":\"deadbeef\"}",
    )
    .expect("tamper sbom");
    let fail = Command::new(bin)
        .args([
            "attest-verify",
            bundle.to_str().unwrap(),
            "--sbom",
            sbom.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("attest-verify fail");
    assert!(!fail.status.success());
    let stderr = String::from_utf8(fail.stderr).expect("utf8");
    assert!(stderr.contains("\"passed\":false"));

    let _ = fs::remove_dir_all(&dir);
}
