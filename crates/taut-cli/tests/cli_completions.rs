use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn taut_bin() -> &'static str {
    env!("CARGO_BIN_EXE_taut")
}

fn temp_file(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    std::env::temp_dir().join(format!("taut_cli_completions_{nanos}_{name}"))
}

#[test]
fn cli_completions_emits_valid_shell_scripts_and_markdown_reference() {
    for (target, expected_snippet) in [
        ("bash", "_taut_completions()"),
        ("zsh", "#compdef taut"),
        ("fish", "complete -c taut"),
        ("markdown", "# `taut` CLI Reference"),
    ] {
        let out1 = Command::new(taut_bin())
            .args(["completions", target])
            .output()
            .expect("run taut completions");
        assert!(
            out1.status.success(),
            "target {target} failed: {}",
            String::from_utf8_lossy(&out1.stderr)
        );
        let text = String::from_utf8_lossy(&out1.stdout);
        assert!(
            text.contains(expected_snippet),
            "missing snippet for {target}"
        );
        assert!(text.contains("release-check"));
        assert!(text.contains("completions"));

        // Byte-identical determinism check
        let out2 = Command::new(taut_bin())
            .args(["completions", target])
            .output()
            .expect("run taut completions second time");
        assert_eq!(out1.stdout, out2.stdout);
    }

    // Write bash completion to file and verify syntax with `bash -n`
    let bash_file = temp_file("taut.bash");
    let write_out = Command::new(taut_bin())
        .args([
            "completions",
            "bash",
            "-o",
            bash_file.to_str().expect("utf8"),
        ])
        .output()
        .expect("write bash completions");
    assert!(write_out.status.success());
    assert!(bash_file.exists());

    let syntax = Command::new("bash")
        .args(["-n", bash_file.to_str().expect("utf8")])
        .output()
        .expect("bash -n syntax check");
    assert!(
        syntax.status.success(),
        "bash syntax error: {}",
        String::from_utf8_lossy(&syntax.stderr)
    );

    let _ = fs::remove_file(&bash_file);
}
