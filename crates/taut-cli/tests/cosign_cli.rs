use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_cosign_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cosign_enforces_quorum_revocation_grace_and_deduplication() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("quorum");

    let bundle = dir.join("workspace-ops.taut");
    let m1 = root.join("examples/multi-skill/incident_triage.taut.toml");
    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            "--name",
            "workspace-ops",
            "--version",
            "1.5.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    let k1 = dir.join("k1.key");
    let k2 = dir.join("k2.key");
    let k3 = dir.join("k3.key");
    fs::write(&k1, "secret-key-one").expect("k1");
    fs::write(&k2, "secret-key-two").expect("k2");
    fs::write(&k3, "secret-key-three").expect("k3");

    let sig1 = dir.join("s1.sig");
    let sig2 = dir.join("s2.sig");
    let sig3 = dir.join("s3.sig");

    for (key, kid, signer, out) in [
        (&k1, "release-2026a", "alice", &sig1),
        (&k2, "release-2026b", "bob", &sig2),
        (&k3, "release-old", "charlie", &sig3),
    ] {
        assert!(Command::new(bin)
            .args([
                "sign",
                bundle.to_str().unwrap(),
                "--key-file",
                key.to_str().unwrap(),
                "--key-id",
                kid,
                "--signer",
                signer,
                "-o",
                out.to_str().unwrap(),
            ])
            .status()
            .expect("sign")
            .success());
    }

    let keyring = dir.join("keyring.txt");
    fs::write(
        &keyring,
        "release-2026a\tactive\tsecret-key-one\n\
         release-2026b\tgrace\tsecret-key-two\n\
         release-old\trevoked\tsecret-key-three\n",
    )
    .expect("write keyring");

    // 2-of-3 quorum passes with active + grace (revoked is rejected).
    let pass_out = Command::new(bin)
        .args([
            "cosign",
            bundle.to_str().unwrap(),
            "--sig",
            sig1.to_str().unwrap(),
            "--sig",
            sig2.to_str().unwrap(),
            "--sig",
            sig3.to_str().unwrap(),
            "--keys",
            keyring.to_str().unwrap(),
            "--threshold",
            "2",
            "--require-distinct-signers",
            "--json",
        ])
        .output()
        .expect("cosign pass");
    assert!(pass_out.status.success());
    let stdout = String::from_utf8(pass_out.stdout).expect("utf8");
    assert!(stdout.contains("\"quorum_count\":2"));
    assert!(stdout.contains("\"passed\":true"));
    assert!(stdout.contains("revoked"));
    assert!(
        !stdout.contains("secret-key-one"),
        "must never leak secrets"
    );

    // Rejecting grace drops quorum to 1 < 2 and fails.
    let fail_grace = Command::new(bin)
        .args([
            "cosign",
            bundle.to_str().unwrap(),
            "--sig",
            sig1.to_str().unwrap(),
            "--sig",
            sig2.to_str().unwrap(),
            "--keys",
            keyring.to_str().unwrap(),
            "--threshold",
            "2",
            "--reject-grace",
            "--json",
        ])
        .output()
        .expect("cosign reject-grace");
    assert!(!fail_grace.status.success());

    // Duplicate signature from the same key does not satisfy threshold 2.
    let fail_dup = Command::new(bin)
        .args([
            "cosign",
            bundle.to_str().unwrap(),
            "--sig",
            sig1.to_str().unwrap(),
            "--sig",
            sig1.to_str().unwrap(),
            "--keys",
            keyring.to_str().unwrap(),
            "--threshold",
            "2",
        ])
        .output()
        .expect("cosign dup");
    assert!(!fail_dup.status.success());

    let _ = fs::remove_dir_all(&dir);
}
