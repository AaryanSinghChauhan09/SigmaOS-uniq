use pretty_assertions::assert_eq;
use sigmaos_uniq::{uniq_lines, UniqOpts};

fn lines(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn default_dedup_adjacent() {
    let o = UniqOpts::default();
    assert_eq!(
        uniq_lines(&lines(&["a", "a", "b", "a"]), &o),
        vec!["a", "b", "a"]
    );
}

#[test]
fn count_prefix() {
    let o = UniqOpts {
        count: true,
        ..Default::default()
    };
    assert_eq!(
        uniq_lines(&lines(&["a", "a", "b"]), &o),
        vec!["      2 a", "      1 b"]
    );
}

#[test]
fn repeated_only() {
    let o = UniqOpts {
        repeated: true,
        ..Default::default()
    };
    assert_eq!(
        uniq_lines(&lines(&["a", "a", "b", "c", "c"]), &o),
        vec!["a", "c"]
    );
}

#[test]
fn unique_only() {
    let o = UniqOpts {
        unique: true,
        ..Default::default()
    };
    assert_eq!(uniq_lines(&lines(&["a", "a", "b"]), &o), vec!["b"]);
}

#[test]
fn ignore_case() {
    let o = UniqOpts {
        ignore_case: true,
        ..Default::default()
    };
    assert_eq!(uniq_lines(&lines(&["A", "a", "B"]), &o), vec!["A", "B"]);
}

#[test]
fn skip_fields() {
    let o = UniqOpts {
        skip_fields: 1,
        ..Default::default()
    };
    assert_eq!(
        uniq_lines(&lines(&["1 x", "2 x", "3 y"]), &o),
        vec!["1 x", "3 y"]
    );
}
