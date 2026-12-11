//! uniq — filter adjacent duplicate lines.
#![forbid(unsafe_code)]

/// Options for uniq.
#[derive(Debug, Default, Clone)]
pub struct UniqOpts {
    pub count: bool,        // -c
    pub repeated: bool,     // -d
    pub unique: bool,       // -u
    pub ignore_case: bool,  // -i
    pub skip_fields: usize, // -f N
    pub skip_chars: usize,  // -s N
    pub all_repeated: bool, // -D
}

/// Split a line into (key, full) honoring -f/-s/-i for comparison.
fn key_of(line: &str, opts: &UniqOpts) -> String {
    let mut s = line;
    // skip fields (whitespace-separated)
    for _ in 0..opts.skip_fields {
        match s.find(char::is_whitespace) {
            Some(i) => {
                s = s[i..].trim_start();
            }
            None => {
                s = "";
                break;
            }
        }
    }
    let chars: Vec<char> = s.chars().collect();
    let start = opts.skip_chars.min(chars.len());
    let sub: String = chars[start..].iter().collect();
    if opts.ignore_case {
        sub.to_lowercase()
    } else {
        sub
    }
}

/// uniq over input lines; returns output lines.
/// Modes: default (first of each group), -d (one per repeated group),
/// -u (only unique), -D (all repeated lines), -c prefixes counts.
pub fn uniq_lines(input: &[String], opts: &UniqOpts) -> Vec<String> {
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for line in input {
        let k = key_of(line, opts);
        if let Some(last) = groups.last_mut() {
            if last.0 == k {
                last.1.push(line.clone());
                continue;
            }
        }
        groups.push((k, vec![line.clone()]));
    }
    let mut out = Vec::new();
    for (_k, lines) in groups {
        let n = lines.len();
        let emit: Vec<&String> = if opts.all_repeated {
            if n > 1 {
                lines.iter().collect()
            } else {
                Vec::new()
            }
        } else if opts.repeated {
            if n > 1 {
                vec![&lines[0]]
            } else {
                Vec::new()
            }
        } else if opts.unique {
            if n == 1 {
                vec![&lines[0]]
            } else {
                Vec::new()
            }
        } else {
            vec![&lines[0]]
        };
        for l in emit {
            if opts.count {
                out.push(format!("{:>7} {}", n, l));
            } else {
                out.push(l.clone());
            }
        }
    }
    out
}

/// Split text into lines (preserving no trailing newline semantics).
pub fn split_lines(text: &str) -> Vec<String> {
    text.split('\n')
        .map(|s| s.to_string())
        .collect::<Vec<_>>()
        .into_iter()
        .filter(|s| !s.is_empty() || text.ends_with('\n') == false || true)
        .collect()
}
