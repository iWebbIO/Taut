use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_checksum_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn checksum_computes_and_verifies_digests() {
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
            "3.0.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    let out = Command::new(bin)
        .args(["checksum", bundle.to_str().unwrap(), "--json"])
        .output()
        .expect("checksum");
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).expect("utf8");
    assert!(stdout.contains("\"idle_context_tokens\":0"));
    assert!(stdout.contains("\"fnv1a_64\":\""));

    let marker = "\"file_crc32\":\"";
    let start = stdout.find(marker).expect("crc32 marker") + marker.len();
    let crc = &stdout[start..start + 8];

    let ok_verify = Command::new(bin)
        .args([
            "checksum",
            bundle.to_str().unwrap(),
            "--verify",
            crc,
            "--json",
        ])
        .output()
        .expect("verify ok");
    assert!(ok_verify.status.success());
    assert!(String::from_utf8(ok_verify.stdout)
        .expect("utf8")
        .contains("\"verified\":true"));

    let bad_verify = Command::new(bin)
        .args(["checksum", bundle.to_str().unwrap(), "--verify", "deadbeef"])
        .output()
        .expect("verify bad");
    assert!(!bad_verify.status.success());

    let _ = fs::remove_dir_all(&dir);
}
