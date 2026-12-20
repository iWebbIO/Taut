#![forbid(unsafe_code)]
#![deny(warnings)]

use taut_compiler::{compile_sources, parse_manifest, CompileOptions};

struct Rng64(u64);

impl Rng64 {
    const fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn next_usize(&mut self, bound: usize) -> usize {
        if bound == 0 {
            return 0;
        }
        (self.next_u64() as usize) % bound
    }
}

const VALID_BASE_MANIFEST: &str = r#"
[skill]
name = "fuzz_ops"
version = "0.1.0"
entry_node = "check"

[[triggers]]
phrase = "inspect cluster health and verify database replication lag"
target_node = "check"
min_confidence = 0.50
priority = 10

[[shards]]
id = "check_shard"
tokens = 35
prompt = "Inspect database replication lag using read_lag tool and write lag_ms register without keeping raw metrics."

[[tools]]
name = "read_lag"
side_effect = "read_only"
schema = '{"type":"object","properties":{"db":{"type":"string"}}}'

[[nodes]]
id = "check"
shard = "check_shard"
tools = ["read_lag"]
register_writes = ["lag_ms"]
max_retries = 1
min_confidence = 0.65
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#;

#[test]
fn adversarial_utf8_escapes_and_malformed_manifests_never_panic() {
    let adversarial_corpus = [
        "",
        "   \r\n\t  ",
        "\0\0\0",
        "[skill]\nname = \"unterminated",
        "[skill]\nname = \"trailing_backslash\\",
        "[skill]\nname = \"bad_escape_\\q\"",
        "[skill]\nname = 'unterminated_literal",
        "[skill]\nname = \"emoji_🔥_日本語_العربية\"\nversion = \"0.1.0\"\nentry_node = \"n\"",
        "[[[[[[[[[[[[[[[[[[[[[[[[[[",
        "[skill]\nname = [\"a\", \"b\", ",
        "[skill]\nname = \"a\"\nversion = 999999999999999999999999999999999",
        "[skill]\nname = \"a\"\n[[triggers]]\nmin_confidence = NaN",
        "[skill]\nname = \"a\"\n[[triggers]]\nmin_confidence = inf",
        "[skill]\nname = \"a\"\n[[triggers]]\nmin_confidence = -0.5",
        "[skill]\nname = \"a\"\n[[shards]]\ntokens = -42",
        "[skill]\nname = \"a\"\n[[shards]]\ntokens = 999999999999",
        "[skill]\r\nname = \"crlf\"\r\n# comment with \"unclosed quote and \\ backslash\r\nversion = \"1.0\"",
        "[[nodes.transitions]]\npriority = 1\ncondition = \"always\"\ntarget = \"terminal\"",
        "[unknown_section]\nfoo = \"bar\"",
        "key_without_table = \"value\"",
        "[skill]\n= \"missing_key\"",
        "[skill]\nname =",
        "[skill]\nname = \"ok\"\nname = \"duplicate_key\"",
    ];

    let opts = CompileOptions::new("fuzz-test", "0.1.0");
    for (idx, input) in adversarial_corpus.iter().enumerate() {
        let parsed = parse_manifest(input);
        let compiled = compile_sources(&[*input], &opts);
        // None of the malformed inputs should compile into a valid bundle, and none may panic.
        assert!(
            compiled.is_err(),
            "adversarial input #{idx} unexpectedly compiled: {parsed:?}"
        );
    }
}

#[test]
fn deterministic_fuzzed_manifest_mutations_never_panic() {
    let mut rng = Rng64::new(0xC0DE_BEEF_9876_5432);
    let chars: Vec<char> = VALID_BASE_MANIFEST.chars().collect();
    let opts = CompileOptions::new("mutated", "0.1.0");
    let inject_palette = [
        '"', '\'', '\\', '[', ']', '=', '#', '\n', '\r', '\t', '🔥', '中', '\0',
    ];

    for _ in 0..400 {
        let mut mutated = chars.clone();
        let edits = 1 + rng.next_usize(6);
        for _ in 0..edits {
            if mutated.is_empty() {
                break;
            }
            match rng.next_usize(4) {
                0 => {
                    // Delete random char
                    let pos = rng.next_usize(mutated.len());
                    mutated.remove(pos);
                }
                1 => {
                    // Replace with adversarial char
                    let pos = rng.next_usize(mutated.len());
                    let ch = inject_palette[rng.next_usize(inject_palette.len())];
                    mutated[pos] = ch;
                }
                2 => {
                    // Insert adversarial char
                    let pos = rng.next_usize(mutated.len() + 1);
                    let ch = inject_palette[rng.next_usize(inject_palette.len())];
                    mutated.insert(pos, ch);
                }
                _ => {
                    // Truncate to random prefix
                    let new_len = rng.next_usize(mutated.len());
                    mutated.truncate(new_len);
                }
            }
        }
        let candidate: String = mutated.into_iter().collect();
        let _ = parse_manifest(&candidate);
        let _ = compile_sources(&[candidate.as_str()], &opts);
    }
}

#[test]
fn boundary_vector_dimensions_compile_cleanly_and_reject_zero() {
    for dim in [8_u16, 32, 128, 256, 512] {
        let mut opts = CompileOptions::new("dim-check", "0.1.0");
        opts.config.vector_dim = dim;
        let artifact = compile_sources(&[VALID_BASE_MANIFEST], &opts)
            .unwrap_or_else(|err| panic!("dim {dim} should compile cleanly: {err}"));
        assert_eq!(artifact.bundle.vectors().vector_dim(), dim);
    }

    let mut bad_opts = CompileOptions::new("dim-zero", "0.1.0");
    bad_opts.config.vector_dim = 0;
    assert!(compile_sources(&[VALID_BASE_MANIFEST], &bad_opts).is_err());
}
