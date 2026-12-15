use pretty_assertions::assert_eq;
use sigmaos_uniq::{uniq_stream, DelimMethod, Grouping, UniqError, UniqOpts};
use std::io::{BufReader, Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn run(input: &[u8], opts: &UniqOpts) -> Vec<u8> {
    let mut out = Vec::new();
    let mut r = BufReader::new(Cursor::new(input.to_vec()));
    uniq_stream(&mut r, &mut out, opts).unwrap();
    out
}

fn opts() -> UniqOpts {
    UniqOpts::default()
}

#[test]
fn default_merges_adjacent_duplicates() {
    assert_eq!(run(b"a\na\nb\na\n", &opts()), b"a\nb\na\n");
}

#[test]
fn unterminated_last_line_gets_delimiter() {
    // gnulib readlinebuffer appends the delimiter to a final
    // unterminated line, so "a\nb" behaves like "a\nb\n".
    assert_eq!(run(b"a\nb", &opts()), b"a\nb\n");
    assert_eq!(run(b"a\na", &opts()), b"a\n");
}

#[test]
fn empty_input_produces_no_output() {
    assert_eq!(run(b"", &opts()), b"");
}

#[test]
fn count_prefixes_group_sizes() {
    let o = UniqOpts {
        count: true,
        ..opts()
    };
    assert_eq!(run(b"a\na\nb\n", &o), b"      2 a\n      1 b\n");
}

#[test]
fn repeated_only_first_of_group() {
    let o = UniqOpts {
        output_unique: false,
        ..opts()
    };
    assert_eq!(run(b"a\na\nb\nc\nc\n", &o), b"a\nc\n");
}

#[test]
fn unique_only() {
    let o = UniqOpts {
        output_first_repeated: false,
        ..opts()
    };
    assert_eq!(run(b"a\na\nb\nc\nc\n", &o), b"b\n");
}

#[test]
fn all_repeated_prints_every_duplicate() {
    let o = UniqOpts {
        output_unique: false,
        output_later_repeated: true,
        ..opts()
    };
    assert_eq!(run(b"a\na\nb\nc\nc\nc\n", &o), b"a\na\nc\nc\nc\n");
}

#[test]
fn all_repeated_separate_delimits_groups() {
    let o = UniqOpts {
        output_unique: false,
        output_later_repeated: true,
        delimit_groups: DelimMethod::Separate,
        ..opts()
    };
    assert_eq!(run(b"a\na\nb\nb\n", &o), b"a\na\n\nb\nb\n");
}

#[test]
fn all_repeated_prepend_leading_delimiter() {
    let o = UniqOpts {
        output_unique: false,
        output_later_repeated: true,
        delimit_groups: DelimMethod::Prepend,
        ..opts()
    };
    assert_eq!(run(b"a\na\nb\nb\n", &o), b"\na\na\n\nb\nb\n");
}

#[test]
fn group_separate_prints_all_with_blank_lines() {
    let o = UniqOpts {
        grouping: Grouping::Separate,
        ..opts()
    };
    assert_eq!(run(b"a\na\nb\n", &o), b"a\na\n\nb\n");
}

#[test]
fn group_prepend_and_append() {
    let p = UniqOpts {
        grouping: Grouping::Prepend,
        ..opts()
    };
    assert_eq!(run(b"a\na\nb\n", &p), b"\na\na\n\nb\n");
    let ap = UniqOpts {
        grouping: Grouping::Append,
        ..opts()
    };
    assert_eq!(run(b"a\na\nb\n", &ap), b"a\na\n\nb\n\n");
    let both = UniqOpts {
        grouping: Grouping::Both,
        ..opts()
    };
    assert_eq!(run(b"a\na\nb\n", &both), b"\na\na\n\nb\n\n");
}

#[test]
fn skip_fields_skips_blank_runs_and_nonblanks() {
    // field = blanks then non-blanks; two fields skipped on "a b c"
    // leaves "c".
    let o = UniqOpts {
        skip_fields: 2,
        ..opts()
    };
    assert_eq!(run(b"a b c\na x c\n", &o), b"a b c\n");
    // Leading blanks are part of the first field's blank run.
    assert_eq!(run(b"  a b\n\ta b\n", &o), b"  a b\n");
}

#[test]
fn skip_chars_applies_after_fields() {
    let o = UniqOpts {
        skip_chars: 1,
        ..opts()
    };
    assert_eq!(run(b"xa\nya\nzb\n", &o), b"xa\nzb\n");
}

#[test]
fn check_chars_limits_comparison() {
    let o = UniqOpts {
        check_chars: 1,
        ..opts()
    };
    assert_eq!(run(b"ax\nay\nbz\n", &o), b"ax\nbz\n");
}

#[test]
fn ignore_case_folds_ascii() {
    let o = UniqOpts {
        ignore_case: true,
        ..opts()
    };
    assert_eq!(run(b"Ab\naB\ncd\n", &o), b"Ab\ncd\n");
}

#[test]
fn zero_terminated_uses_nul_delimiter() {
    let o = UniqOpts {
        delimiter: 0,
        ..opts()
    };
    assert_eq!(run(b"a\0a\0b\0", &o), b"a\0b\0");
    // newline is a field separator in -z mode: "x\na1" is two fields,
    // so -f1 leaves "\na1" vs "\na2" — still different, both printed.
    let o2 = UniqOpts {
        delimiter: 0,
        skip_fields: 1,
        ..opts()
    };
    assert_eq!(run(b"x\na1\0x\na2\0", &o2), b"x\na1\0x\na2\0");
}

#[test]
fn newline_is_field_sep_only_in_zero_mode() {
    // In -z mode '\n' counts as a field separator (field_sep).
    let o = UniqOpts {
        delimiter: 0,
        skip_fields: 1,
        ..opts()
    };
    // "a\nb" is two fields; skipping 1 leaves "\nb" vs "\nc".
    assert_eq!(run(b"a\nb\0a\nc\0", &o), b"a\nb\0a\nc\0");
}

#[test]
fn read_error_is_reported() {
    struct Bad;
    impl std::io::Read for Bad {
        fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("boom"))
        }
    }
    impl std::io::BufRead for Bad {
        fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
            Err(std::io::Error::other("boom"))
        }
        fn consume(&mut self, _amt: usize) {}
    }
    let mut r = Bad;
    let mut out = Vec::new();
    let res = uniq_stream(&mut r, &mut out, &opts());
    assert!(matches!(res, Err(UniqError::Read(_))));
}

// ---------------------------------------------------------------------------
// Binary-level differential tests vs GNU uniq
// ---------------------------------------------------------------------------

fn shim_dir(gnu: bool) -> PathBuf {
    static OURS: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    static GNU: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let slot = if gnu { &GNU } else { &OURS };
    slot.get_or_init(|| {
        let tag = if gnu { "gnu" } else { "sigmaos" };
        let dir =
            std::env::temp_dir().join(format!("sigmaos-uniq-{tag}-shim-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let link = dir.join("uniq");
        let _ = std::fs::remove_file(&link);
        let target = if gnu {
            // Prefer the pinned GNU coreutils 9.4 provider installed by CI;
            // fall back to the host binary for local runs.
            ["/opt/gnu94/usr/bin/uniq", "/usr/bin/uniq"]
                .iter()
                .find(|p| std::path::Path::new(p).exists())
                .map(|s| s.to_string())
                .unwrap_or_else(|| "uniq".to_string())
        } else {
            env!("CARGO_BIN_EXE_uniq").to_string()
        };
        std::os::unix::fs::symlink(target, &link).unwrap();
        dir
    })
    .clone()
}

fn run_uniq(shim: &Path, args: &[&str], input: &[u8]) -> (Option<i32>, Vec<u8>, Vec<u8>) {
    let mut child = Command::new("uniq")
        .args(args)
        .current_dir("/tmp")
        .env("PATH", format!("{}:/usr/bin:/bin", shim.display()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        match stdin.write_all(input) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {}
            Err(e) => panic!("{e}"),
        }
    }
    let out = child.wait_with_output().unwrap();
    (out.status.code(), out.stdout, out.stderr)
}

fn fixture(name: &str, data: &[u8]) -> String {
    let p = std::env::temp_dir().join(format!("sigmaos-uniq-test-{}", name));
    std::fs::write(&p, data).unwrap();
    p.to_string_lossy().into_owned()
}

#[test]
fn gnu_differential_matrix() {
    let f = fixture("in", b"a\na\nb\nb\nc\nx y\nx z\n  p q\n\tr s\nlast-no-nl");
    let cases: Vec<Vec<String>> = vec![
        vec![],
        vec!["-c".into()],
        vec!["-d".into()],
        vec!["-u".into()],
        vec!["-D".into()],
        vec!["-i".into()],
        vec!["-c".into(), "-d".into()],
        vec!["-d".into(), "-u".into()],
        vec!["--all-repeated=prepend".into()],
        vec!["--all-repeated=separate".into()],
        vec!["--all-repeated=none".into()],
        vec!["--all-repeated=p".into()],
        vec!["--group".into()],
        vec!["--group=prepend".into()],
        vec!["--group=append".into()],
        vec!["--group=both".into()],
        vec!["--group=se".into()],
        vec!["-f".into(), "1".into(), f.clone()],
        vec!["-f1".into(), f.clone()],
        vec!["-s".into(), "1".into(), f.clone()],
        vec!["-w".into(), "2".into(), f.clone()],
        vec!["-i".into(), "-f".into(), "1".into(), f.clone()],
        vec!["-z".into(), "-c".into(), f.clone()],
        vec!["-1".into(), f.clone()],
        vec!["-12".into(), f.clone()],
        vec!["-f".into(), "0".into(), "-2".into(), f.clone()],
        vec!["-2".into(), "-f".into(), "1".into(), f.clone()],
        vec!["+5".into(), "-c".into(), f.clone()],
        vec!["--".into(), "+5".into()],
        vec![f.clone(), "-".into()],
        vec![f.clone()],
        vec!["-c".into(), f.clone()],
        vec!["-v".into()],
    ];
    for args in cases {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let gnu = run_uniq(&shim_dir(true), &argrefs, b"");
        let ours = run_uniq(&shim_dir(false), &argrefs, b"");
        assert_eq!(
            (gnu.0, &gnu.1, &gnu.2),
            (ours.0, &ours.1, &ours.2),
            "mismatch for args {:?}",
            argrefs
        );
    }
}

#[test]
fn gnu_differential_stdin() {
    let input = b"a\na\nb\nb\nc\nx y\nx z\n";
    let cases: Vec<Vec<String>> = vec![
        vec![],
        vec!["-c".into()],
        vec!["-D".into()],
        vec!["--group=both".into()],
        vec!["-z".into(), "--group".into()],
        vec!["-i".into(), "-w".into(), "1".into()],
        vec!["-f".into(), "1".into()],
    ];
    for args in cases {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let gnu = run_uniq(&shim_dir(true), &argrefs, input);
        let ours = run_uniq(&shim_dir(false), &argrefs, input);
        assert_eq!(
            (gnu.0, &gnu.1, &gnu.2),
            (ours.0, &ours.1, &ours.2),
            "args {:?}",
            argrefs
        );
    }
}

#[test]
fn gnu_differential_errors() {
    let cases: Vec<Vec<String>> = vec![
        vec!["--help".into()],
        vec!["--version".into()],
        vec!["--group=bogus".into()],
        vec!["--group=".into()],
        vec!["--all-repeated=bogus".into()],
        vec!["--all-repeated=".into()],
        vec!["--group".into(), "-c".into()],
        vec!["--group=both".into(), "-d".into()],
        vec!["-D".into(), "-c".into()],
        vec!["-f".into(), "x".into()],
        vec!["-f".into(), "-5".into()],
        vec!["-s".into(), "1x".into()],
        vec!["-w".into(), "99999999999999999999999".into()],
        vec!["-f".into()],
        vec!["--skip-fields".into()],
        vec!["--bogus".into()],
        vec!["-Q".into()],
        vec!["a".into(), "b".into(), "c".into()],
        vec!["+99999999999999999999999".into()],
        vec!["+x".into()],
        vec!["--".into(), "+5".into()],
        vec!["/nonexistent-uniq-test".into()],
        vec!["/tmp".into()],
        vec!["--gr".into()],
        vec!["--s".into()],
        vec!["--zero-terminated=1".into()],
        vec!["-w".into()],
        vec!["--help=x".into()],
    ];
    for args in cases {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let gnu = run_uniq(&shim_dir(true), &argrefs, b"a\na\nb\n");
        let ours = run_uniq(&shim_dir(false), &argrefs, b"a\na\nb\n");
        assert_eq!(
            (gnu.0, &gnu.1, &gnu.2),
            (ours.0, &ours.1, &ours.2),
            "args {:?}",
            argrefs
        );
    }
}
