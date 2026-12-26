use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_repro_check_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn repro_check_verifies_identical_rebuilds_and_flags_divergent_bundles() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let b1 = dir.join("build1.taut");
    let b2 = dir.join("build2.taut");
    let b3 = dir.join("build3.taut");
    let m1 = root.join("examples/multi-skill/incident_triage.taut.toml");

    for (out_path, ver) in [(&b1, "2.6.0"), (&b2, "2.6.0"), (&b3, "2.6.1")] {
        assert!(Command::new(bin)
            .args([
                "compile",
                m1.to_str().unwrap(),
                "--name",
                "incident-ops",
                "--version",
                ver,
                "-o",
                out_path.to_str().unwrap(),
            ])
            .status()
            .expect("compile")
            .success());
    }

    // Two independent builds with identical inputs must match byte-for-byte
    let ok = Command::new(bin)
        .args([
            "repro-check",
            b1.to_str().unwrap(),
            b2.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("repro-check ok");
    assert!(ok.status.success());
    let stdout = String::from_utf8(ok.stdout).expect("utf8");
    assert!(stdout.contains("\"passed\":true"));
    assert!(stdout.contains("\"byte_identical\":true"));
    assert!(stdout.contains("\"idle_context_tokens\":0"));

    // Divergent version fails cleanly with first_diff_offset
    let fail = Command::new(bin)
        .args([
            "repro-check",
            b1.to_str().unwrap(),
            b3.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("repro-check fail");
    assert!(!fail.status.success());
    let stderr = String::from_utf8(fail.stderr).expect("utf8");
    assert!(stderr.contains("\"passed\":false"));
    assert!(stderr.contains("\"byte_identical\":false"));

    let _ = fs::remove_dir_all(&dir);
}
