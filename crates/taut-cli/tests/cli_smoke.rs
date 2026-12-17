#![forbid(unsafe_code)]
#![deny(warnings)]

use std::process::Command;

#[test]
fn cli_binary_version_exits_zero() {
    let output = Command::new(env!("CARGO_BIN_EXE_taut"))
        .arg("--version")
        .output()
        .expect("failed to run taut binary");

    assert!(output.status.success(), "expected exit code 0");
    let stdout = String::from_utf8(output.stdout).expect("stdout must be UTF-8");
    assert!(stdout.contains("taut 0.1.0"));
    assert!(stdout.contains("bundle format v1.0"));
    assert!(stdout.contains("idle context 0 tokens"));
}

#[test]
fn cli_binary_unknown_command_exits_nonzero() {
    let output = Command::new(env!("CARGO_BIN_EXE_taut"))
        .arg("nonexistent")
        .output()
        .expect("failed to run taut binary");

    assert!(!output.status.success(), "expected non-zero exit code");
    let stderr = String::from_utf8(output.stderr).expect("stderr must be UTF-8");
    assert!(stderr.contains("unknown command 'nonexistent'"));
}
