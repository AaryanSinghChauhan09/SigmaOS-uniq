//! uniq — CLI for the GNU-faithful uniq engine.
#![forbid(unsafe_code)]

use sigmaos_uniq::{uniq_stream, DelimMethod, Grouping, UniqError, UniqOpts};
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Write};
use std::os::unix::ffi::OsStrExt;
use std::process::ExitCode;

const VERSION: &str = "uniq (GNU coreutils) 9.4\n\
Copyright (C) 2023 Free Software Foundation, Inc.\n\
License GPLv3+: GNU GPL version 3 or later <https://gnu.org/licenses/gpl.html>.\n\
This is free software: you are free to change and redistribute it.\n\
There is NO WARRANTY, to the extent permitted by law.\n\
\n\
Written by Richard M. Stallman and David MacKenzie.\n";

const TRANSLATION_BUGS: &[u8] =
    b"Report any translation bugs to <https://translationproject.org/team/>\n";

/// Whether the resolved LC_MESSAGES locale name starts with "en_", which
/// suppresses the translation-bugs line in GNU --help output
/// (coreutils emit_ancillary_info). LC_ALL > LC_MESSAGES > LANG; an
/// "en_*" locale that is not installed resolves to "C" instead.
fn lc_messages_is_en() -> bool {
    let candidate = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(std::env::var_os)
        .find(|v| !v.is_empty())
        .map(|v| v.to_string_lossy().into_owned())
        .unwrap_or_else(|| "C".to_string());
    candidate.starts_with("en_") && locale_installed(&candidate)
}

fn locale_installed(name: &str) -> bool {
    use std::sync::OnceLock;
    static LIST: OnceLock<Vec<String>> = OnceLock::new();
    let list = LIST.get_or_init(|| {
        std::process::Command::new("locale")
            .arg("-a")
            .output()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    });
    let want = split_locale(name);
    list.iter()
        .map(|e| split_locale(e.trim()))
        .any(|(l, c)| l == want.0 && c == want.1)
}

fn split_locale(name: &str) -> (String, String) {
    match name.split_once('.') {
        Some((l, c)) => (l.to_string(), normalize_codeset(c)),
        None => (name.to_string(), String::new()),
    }
}

fn normalize_codeset(codeset: &str) -> String {
    codeset
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn os_bytes(s: &OsStr) -> &[u8] {
    s.as_bytes()
}

fn prog() -> Vec<u8> {
    env::args_os()
        .next()
        .map(|s| os_bytes(&s).to_vec())
        .unwrap_or_else(|| b"uniq".to_vec())
}

fn diag_prog() -> Vec<u8> {
    let mut m = prog();
    m.extend_from_slice(b": ");
    m
}

fn stderr_write(m: &[u8]) {
    let _ = io::stderr().write_all(m);
}

fn try_help() -> Vec<u8> {
    let mut v = b"Try '".to_vec();
    v.extend_from_slice(&prog());
    v.extend_from_slice(b" --help' for more information.\n");
    v
}

fn usage_fail(msg: Option<&[u8]>) -> ! {
    if let Some(m) = msg {
        let mut e = diag_prog();
        e.extend_from_slice(m);
        e.push(b'\n');
        stderr_write(&e);
    }
    stderr_write(&try_help());
    std::process::exit(1);
}

fn help_text() -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(b"Usage: ");
    v.extend_from_slice(&prog());
    v.extend_from_slice(
        br#" [OPTION]... [INPUT [OUTPUT]]
Filter adjacent matching lines from INPUT (or standard input),
writing to OUTPUT (or standard output).

With no options, matching lines are merged to the first occurrence.

Mandatory arguments to long options are mandatory for short options too.
  -c, --count           prefix lines by the number of occurrences
  -d, --repeated        only print duplicate lines, one for each group
  -D                    print all duplicate lines
      --all-repeated[=METHOD]  like -D, but allow separating groups
                                 with an empty line;
                                 METHOD={none(default),prepend,separate}
  -f, --skip-fields=N   avoid comparing the first N fields
      --group[=METHOD]  show all items, separating groups with an empty line;
                          METHOD={separate(default),prepend,append,both}
  -i, --ignore-case     ignore differences in case when comparing
  -s, --skip-chars=N    avoid comparing the first N characters
  -u, --unique          only print unique lines
  -z, --zero-terminated     line delimiter is NUL, not newline
  -w, --check-chars=N   compare no more than N characters in lines
      --help        display this help and exit
      --version     output version information and exit

A field is a run of blanks (usually spaces and/or TABs), then non-blank
characters.  Fields are skipped before chars.

Note: 'uniq' does not detect repeated lines unless they are adjacent.
You may want to sort the input first, or use 'sort -u' without 'uniq'.

GNU coreutils online help: <https://www.gnu.org/software/coreutils/>
Full documentation <https://www.gnu.org/software/coreutils/uniq>
or available locally via: info '(coreutils) uniq invocation'
"#,
    );
    if !lc_messages_is_en() {
        // emit_ancillary_info inserts the note between the online-help
        // line and the "Full documentation" line.
        let marker = b"\nFull documentation";
        if let Some(i) = v.windows(marker.len()).position(|w| w == marker) {
            let tail: Vec<u8> = v.split_off(i + 1);
            v.extend_from_slice(TRANSLATION_BUGS);
            v.extend_from_slice(&tail);
        } else {
            v.extend_from_slice(TRANSLATION_BUGS);
        }
    }
    v
}

// ---------------------------------------------------------------------------
// size_opt: xstrtoumax(opt, 10, "") -> usize, clamped to usize::MAX.
// On invalid input prints "uniq: OPT: MSGID" and exits 1.
// ---------------------------------------------------------------------------

#[derive(PartialEq)]
enum NumErr {
    Ok,
    Overflow,
    Invalid,
}

fn xstrtoumax(s: &[u8]) -> (NumErr, u128) {
    // Leading isspace skipped; unsigned type rejects '-'.
    let mut i = 0;
    while i < s.len() && matches!(s[i], b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') {
        i += 1;
    }
    if i < s.len() && s[i] == b'-' {
        return (NumErr::Invalid, 0);
    }
    let start_digits = i;
    if i < s.len() && s[i] == b'+' {
        i += 1;
    }
    let ds = i;
    let mut val: u128 = 0;
    let mut any = false;
    while i < s.len() && s[i].is_ascii_digit() {
        any = true;
        val = val * 10 + (s[i] - b'0') as u128;
        if val > u128::from(u64::MAX) * 4 {
            // keep going but flag overflow below via digit count check
        }
        i += 1;
    }
    if !any {
        // No digits: gnulib assumes 1 only when a valid suffix char
        // follows; valid_suffixes="" means no suffix is valid -> INVALID.
        return (NumErr::Invalid, 0);
    }
    if i != s.len() {
        // Trailing junk: with valid_suffixes="" any suffix is invalid.
        // (ERANGE takes precedence only when errno set during strto*;
        //  trailing chars make it LONGINT_INVALID_SUFFIX_CHAR -> invalid.)
        return (NumErr::Invalid, 0);
    }
    let _ = start_digits;
    let _ = ds;
    // Overflow: strtoumax sets ERANGE when value > UINTMAX_MAX.
    if val > u64::MAX as u128 {
        (NumErr::Overflow, u64::MAX as u128)
    } else {
        (NumErr::Ok, val)
    }
}

fn size_opt(opt: &[u8], msgid: &str) -> usize {
    match xstrtoumax(opt).0 {
        NumErr::Ok | NumErr::Overflow => {
            let v = xstrtoumax(opt).1;
            v.min(usize::MAX as u128) as usize
        }
        NumErr::Invalid => {
            let mut m = opt.to_vec();
            m.extend_from_slice(b": ");
            m.extend_from_slice(msgid.as_bytes());
            let mut e = diag_prog();
            e.extend_from_slice(&m);
            e.push(b'\n');
            stderr_write(&e);
            std::process::exit(1);
        }
    }
}

// ---------------------------------------------------------------------------
// argmatch: exact or unique-prefix match over a static list.
// ---------------------------------------------------------------------------

fn argmatch(arg: &[u8], names: &[&'static str], vals: &[i32]) -> isize {
    // Returns index, -1 no match, -2 ambiguous.
    let mut matchind: isize = -1;
    let mut ambiguous = false;
    for (i, name) in names.iter().enumerate() {
        let nb = name.as_bytes();
        if nb.len() >= arg.len() && &nb[..arg.len()] == arg {
            if nb.len() == arg.len() {
                return i as isize;
            } else if matchind == -1 {
                matchind = i as isize;
            } else if vals[matchind as usize] != vals[i] {
                ambiguous = true;
            }
        }
    }
    if ambiguous {
        -2
    } else {
        matchind
    }
}

fn xargmatch(context: &str, arg: &[u8], names: &[&'static str], vals: &[i32]) -> usize {
    let res = argmatch(arg, names, vals);
    if res >= 0 {
        return res as usize;
    }
    // argmatch_invalid: locale-quoted value and context.
    let mut m = diag_prog();
    if res == -2 {
        m.extend_from_slice(b"ambiguous argument ");
    } else {
        m.extend_from_slice(b"invalid argument ");
    }
    m.extend_from_slice(&sigmaos_uniq::quote_locale(arg));
    m.extend_from_slice(b" for ");
    m.extend_from_slice(&sigmaos_uniq::quote_locale(context.as_bytes()));
    m.push(b'\n');
    stderr_write(&m);
    // argmatch_valid
    let mut v = b"Valid arguments are:".to_vec();
    for n in names {
        v.extend_from_slice(b"\n  - ");
        v.extend_from_slice(&sigmaos_uniq::quote_locale(n.as_bytes()));
    }
    v.push(b'\n');
    stderr_write(&v);
    stderr_write(&try_help());
    std::process::exit(1);
}

// ---------------------------------------------------------------------------
// getopt_long "-0123456789Dcdf:is:uw:z" (leading '-' = RETURN_IN_ORDER)
// ---------------------------------------------------------------------------

struct LongOpt {
    name: &'static str,
}

const LONGS: &[LongOpt] = &[
    LongOpt { name: "count" },
    LongOpt { name: "repeated" },
    LongOpt {
        name: "all-repeated",
    },
    LongOpt { name: "group" },
    LongOpt {
        name: "ignore-case",
    },
    LongOpt { name: "unique" },
    LongOpt {
        name: "skip-fields",
    },
    LongOpt { name: "skip-chars" },
    LongOpt {
        name: "check-chars",
    },
    LongOpt {
        name: "zero-terminated",
    },
    LongOpt { name: "help" },
    LongOpt { name: "version" },
];

#[derive(PartialEq, Clone, Copy)]
enum SkipFieldOpt {
    None,
    Obsolete,
    New,
}

struct State {
    opts: UniqOpts,
    skip_field_type: SkipFieldOpt,
    file: [OsString; 2],
    nfiles: usize,
    output_option_used: bool,
}

fn strict_posix2() -> bool {
    // posix2_version(): _POSIX2_VERSION env overrides; default is the
    // glibc _POSIX2_VERSION (200809).
    let v = match env::var("_POSIX2_VERSION") {
        Ok(s) if !s.is_empty() => {
            // strtol semantics: leading ws, optional sign, digits prefix
            let b = s.as_bytes();
            let mut i = 0;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
                i += 1;
            }
            let ds = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            if i == ds {
                200809i64
            } else {
                let neg = b.get(i.wrapping_sub(1)) == Some(&b'-');
                let _ = neg;
                // parse as i64 with sign
                let txt = &s[..i];
                txt.trim().parse::<i64>().unwrap_or(200809)
            }
        }
        _ => 200809,
    };
    (200112..200809).contains(&v)
}

fn main() -> ExitCode {
    let argv: Vec<OsString> = env::args_os().skip(1).collect();
    let mut st = State {
        opts: UniqOpts::default(),
        skip_field_type: SkipFieldOpt::None,
        file: [OsString::from("-"), OsString::from("-")],
        nfiles: 0,
        output_option_used: false,
    };

    let posixly_correct = env::var_os("POSIXLY_CORRECT").is_some();
    let args = &argv;
    let n = args.len();
    let mut i = 0usize;
    let mut operands_done = false;

    while i < n {
        let a = os_bytes(&args[i]);
        // POSIXLY_CORRECT: after first file operand, everything is an operand.
        if posixly_correct && st.nfiles != 0 {
            operands_done = true;
        }
        if operands_done {
            // operand path (no +N handling)
            if st.nfiles == 2 {
                let mut m = b"extra operand ".to_vec();
                m.extend_from_slice(&sigmaos_uniq::quote_locale(a));
                usage_fail(Some(&m));
            }
            st.file[st.nfiles] = args[i].clone();
            st.nfiles += 1;
            i += 1;
            continue;
        }
        if a == b"--" {
            // end of options: all remaining args are plain operands
            for arg in args[i + 1..].iter() {
                if st.nfiles == 2 {
                    let mut m = b"extra operand ".to_vec();
                    m.extend_from_slice(&sigmaos_uniq::quote_locale(os_bytes(arg)));
                    usage_fail(Some(&m));
                }
                st.file[st.nfiles] = arg.clone();
                st.nfiles += 1;
            }
            break;
        }
        let is_long = a.len() > 2 && a[0] == b'-' && a[1] == b'-';
        let is_short = a.len() >= 2 && a[0] == b'-' && a[1] != b'-';
        if !is_long && !is_short {
            // case 1: non-option operand (RETURN_IN_ORDER)
            operand_case1(&mut st, a, &args[i]);
            i += 1;
            continue;
        }
        if is_long {
            let body = &a[2..];
            let (name, attached) = match body.iter().position(|&c| c == b'=') {
                Some(p) => (&body[..p], Some(body[p + 1..].to_vec())),
                None => (body, None),
            };
            let matches: Vec<&LongOpt> = LONGS
                .iter()
                .filter(|l| l.name.as_bytes().starts_with(name))
                .collect();
            if matches.is_empty() {
                let mut m = b"unrecognized option '--".to_vec();
                m.extend_from_slice(name);
                m.push(b'\'');
                usage_fail(Some(&m));
            }
            if matches.len() > 1 {
                // glibc getopt ambiguity: "option '--x' is ambiguous;
                //  possibilities: '--a' '--b'"
                let mut m = b"option '--".to_vec();
                m.extend_from_slice(name);
                m.extend_from_slice(b"' is ambiguous; possibilities:");
                for mm in &matches {
                    m.extend_from_slice(b" '--");
                    m.extend_from_slice(mm.name.as_bytes());
                    m.push(b'\'');
                }
                usage_fail(Some(&m));
            }
            let lo = matches[0];
            // exact-match requirement: getopt_long accepts abbreviations,
            // but a name that equals another option exactly wins — our
            // prefix filter already returns the single exact match when
            // name is a full option name? If name=="count" it also
            // prefix-matches only "count". OK.
            match lo.name {
                "help" => {
                    if attached.is_some() {
                        usage_fail(Some(b"option '--help' doesn't allow an argument"));
                    }
                    let _ = io::stdout().write_all(&help_text());
                    return ExitCode::SUCCESS;
                }
                "version" => {
                    if attached.is_some() {
                        usage_fail(Some(b"option '--version' doesn't allow an argument"));
                    }
                    let _ = io::stdout().write_all(VERSION.as_bytes());
                    return ExitCode::SUCCESS;
                }
                "count" => {
                    no_arg(&attached, "--count");
                    st.opts.count = true;
                    st.output_option_used = true;
                }
                "repeated" => {
                    no_arg(&attached, "--repeated");
                    st.opts.output_unique = false;
                    st.output_option_used = true;
                }
                "unique" => {
                    no_arg(&attached, "--unique");
                    st.opts.output_first_repeated = false;
                    st.output_option_used = true;
                }
                "ignore-case" => {
                    no_arg(&attached, "--ignore-case");
                    st.opts.ignore_case = true;
                }
                "zero-terminated" => {
                    no_arg(&attached, "--zero-terminated");
                    st.opts.delimiter = 0;
                }
                "skip-fields" => {
                    let v = req_arg(&attached, args, &mut i, name, n);
                    st.skip_field_type = SkipFieldOpt::New;
                    st.opts.skip_fields = size_opt(&v, "invalid number of fields to skip");
                }
                "skip-chars" => {
                    let v = req_arg(&attached, args, &mut i, name, n);
                    st.opts.skip_chars = size_opt(&v, "invalid number of bytes to skip");
                }
                "check-chars" => {
                    let v = req_arg(&attached, args, &mut i, name, n);
                    st.opts.check_chars = size_opt(&v, "invalid number of bytes to compare");
                }
                "all-repeated" => {
                    const NAMES: &[&str] = &["none", "prepend", "separate"];
                    const VALS: &[i32] = &[
                        DelimMethod::None as i32,
                        DelimMethod::Prepend as i32,
                        DelimMethod::Separate as i32,
                    ];
                    st.opts.output_unique = false;
                    st.opts.output_later_repeated = true;
                    st.output_option_used = true;
                    st.opts.delimit_groups = match &attached {
                        None => DelimMethod::None,
                        Some(v) => {
                            let idx = xargmatch("--all-repeated", v, NAMES, VALS);
                            match VALS[idx] {
                                x if x == DelimMethod::None as i32 => DelimMethod::None,
                                x if x == DelimMethod::Prepend as i32 => DelimMethod::Prepend,
                                _ => DelimMethod::Separate,
                            }
                        }
                    };
                }
                "group" => {
                    const NAMES: &[&str] = &["prepend", "append", "separate", "both"];
                    const VALS: &[i32] = &[
                        Grouping::Prepend as i32,
                        Grouping::Append as i32,
                        Grouping::Separate as i32,
                        Grouping::Both as i32,
                    ];
                    st.opts.grouping = match &attached {
                        None => Grouping::Separate,
                        Some(v) => {
                            let idx = xargmatch("--group", v, NAMES, VALS);
                            match VALS[idx] {
                                x if x == Grouping::Prepend as i32 => Grouping::Prepend,
                                x if x == Grouping::Append as i32 => Grouping::Append,
                                x if x == Grouping::Separate as i32 => Grouping::Separate,
                                _ => Grouping::Both,
                            }
                        }
                    };
                }
                _ => unreachable!(),
            }
            i += 1;
            continue;
        }
        // short option cluster: "-0123456789Dcdf:is:uw:z"
        let bytes = a.to_vec();
        let mut j = 1usize;
        while j < bytes.len() {
            let c = bytes[j];
            match c {
                b'0'..=b'9' => {
                    if st.skip_field_type == SkipFieldOpt::New {
                        st.opts.skip_fields = 0;
                    }
                    // DECIMAL_DIGIT_ACCUMULATE: saturate at usize::MAX
                    st.opts.skip_fields = st
                        .opts
                        .skip_fields
                        .saturating_mul(10)
                        .saturating_add((c - b'0') as usize);
                    st.skip_field_type = SkipFieldOpt::Obsolete;
                }
                b'c' => {
                    st.opts.count = true;
                    st.output_option_used = true;
                }
                b'd' => {
                    st.opts.output_unique = false;
                    st.output_option_used = true;
                }
                b'D' => {
                    st.opts.output_unique = false;
                    st.opts.output_later_repeated = true;
                    st.opts.delimit_groups = DelimMethod::None;
                    st.output_option_used = true;
                }
                b'i' => st.opts.ignore_case = true,
                b'u' => {
                    st.opts.output_first_repeated = false;
                    st.output_option_used = true;
                }
                b'z' => st.opts.delimiter = 0,
                b'f' | b's' | b'w' => {
                    let v: Vec<u8> = if j + 1 < bytes.len() {
                        bytes[j + 1..].to_vec()
                    } else {
                        i += 1;
                        if i >= n {
                            let m = format!("option requires an argument -- '{}'", c as char)
                                .into_bytes();
                            usage_fail(Some(&m));
                        }
                        os_bytes(&args[i]).to_vec()
                    };
                    match c {
                        b'f' => {
                            st.skip_field_type = SkipFieldOpt::New;
                            st.opts.skip_fields = size_opt(&v, "invalid number of fields to skip");
                        }
                        b's' => {
                            st.opts.skip_chars = size_opt(&v, "invalid number of bytes to skip");
                        }
                        _ => {
                            st.opts.check_chars =
                                size_opt(&v, "invalid number of bytes to compare");
                        }
                    }
                    j = bytes.len();
                }
                _ => {
                    let m = format!("invalid option -- '{}'", c as char).into_bytes();
                    usage_fail(Some(&m));
                }
            }
            j += 1;
        }
        i += 1;
    }

    // ---- post-parse checks (uniq.c main) ----
    if st.opts.grouping != Grouping::None && st.output_option_used {
        usage_fail(Some(b"--group is mutually exclusive with -c/-d/-D/-u"));
    }
    if st.opts.grouping != Grouping::None && st.opts.count {
        usage_fail(Some(b"grouping and printing repeat counts is meaningless"));
    }
    if st.opts.count && st.opts.output_later_repeated {
        usage_fail(Some(
            b"printing all duplicated lines and repeat counts is meaningless",
        ));
    }

    run_uniq(&st)
}

/// case 1 of getopt RETURN_IN_ORDER: non-option argument.
fn operand_case1(st: &mut State, a: &[u8], orig: &OsString) {
    // Obsolete +N skip-chars syntax (not under strict POSIX.2-1992).
    if a.first() == Some(&b'+') && !strict_posix2() {
        if let (NumErr::Ok, size) = xstrtoumax(a) {
            if size <= u64::MAX as u128 {
                st.opts.skip_chars = size as usize;
                return;
            }
        }
    }
    if st.nfiles == 2 {
        let mut m = b"extra operand ".to_vec();
        m.extend_from_slice(&sigmaos_uniq::quote_locale(a));
        usage_fail(Some(&m));
    }
    st.file[st.nfiles] = orig.clone();
    st.nfiles += 1;
}

fn no_arg(attached: &Option<Vec<u8>>, name: &str) {
    if attached.is_some() {
        let m = format!("option '{}' doesn't allow an argument", name).into_bytes();
        usage_fail(Some(&m));
    }
}

fn req_arg(
    attached: &Option<Vec<u8>>,
    args: &[OsString],
    i: &mut usize,
    typed_name: &[u8],
    n: usize,
) -> Vec<u8> {
    match attached {
        Some(v) => v.clone(),
        None => {
            *i += 1;
            if *i >= n {
                let mut m = b"option '--".to_vec();
                m.extend_from_slice(typed_name);
                m.extend_from_slice(b"' requires an argument");
                usage_fail(Some(&m));
            }
            os_bytes(&args[*i]).to_vec()
        }
    }
}

// ---------------------------------------------------------------------------
// check_file + close_stdout equivalent
// ---------------------------------------------------------------------------

fn errno_text(e: &io::Error) -> Vec<u8> {
    let s = e.to_string();
    match s.rfind(" (os error") {
        Some(i) => s.as_bytes()[..i].to_vec(),
        None => s.into_bytes(),
    }
}

fn run_uniq(st: &State) -> ExitCode {
    // check_file(infile, outfile): open input, then output.
    let infile = os_bytes(&st.file[0]);
    let outfile = os_bytes(&st.file[1]);

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input: Box<dyn io::BufRead + '_> = if infile == b"-" {
        Box::new(stdin.lock())
    } else {
        match File::open(std::ffi::OsStr::from_bytes(infile)) {
            Ok(f) => Box::new(BufReader::new(f)),
            Err(e) => {
                let mut m = diag_prog();
                m.extend_from_slice(&sigmaos_uniq::quotef(infile));
                m.extend_from_slice(b": ");
                m.extend_from_slice(&errno_text(&e));
                m.push(b'\n');
                stderr_write(&m);
                return ExitCode::from(1);
            }
        }
    };

    let mut output: Box<dyn Write + '_> = if outfile == b"-" {
        Box::new(stdout.lock())
    } else {
        match File::create(std::ffi::OsStr::from_bytes(outfile)) {
            Ok(f) => Box::new(BufWriter::new(f)),
            Err(e) => {
                let mut m = diag_prog();
                m.extend_from_slice(&sigmaos_uniq::quotef(outfile));
                m.extend_from_slice(b": ");
                m.extend_from_slice(&errno_text(&e));
                m.push(b'\n');
                stderr_write(&m);
                return ExitCode::from(1);
            }
        }
    };

    let res = uniq_stream(&mut *input, &mut *output, &st.opts);
    // close_stdout: flush + report write errors.
    let flush_res = output.flush();
    match (res, flush_res) {
        (Err(UniqError::Read(e)), _) => {
            let mut m = diag_prog();
            m.extend_from_slice(b"error reading ");
            m.extend_from_slice(&sigmaos_uniq::quoteaf(infile));
            m.extend_from_slice(b": ");
            m.extend_from_slice(&errno_text(&e));
            m.push(b'\n');
            stderr_write(&m);
            ExitCode::from(1)
        }
        (Err(UniqError::Write(e)), _) | (Ok(()), Err(e)) => write_error_exit(e),
        (Err(UniqError::TooMany), _) => {
            let mut m = diag_prog();
            m.extend_from_slice(b"too many repeated lines\n");
            stderr_write(&m);
            ExitCode::from(1)
        }
        (Ok(()), Ok(())) => ExitCode::SUCCESS,
    }
}

/// close_stdout write-error path: EPIPE -> SIGPIPE death (141, silent);
/// other errors -> "uniq: write error: ERR" exit 1.
fn write_error_exit(e: io::Error) -> ExitCode {
    if e.raw_os_error() == Some(32) {
        return ExitCode::from(141);
    }
    let mut m = diag_prog();
    m.extend_from_slice(b"write error: ");
    m.extend_from_slice(&errno_text(&e));
    m.push(b'\n');
    stderr_write(&m);
    ExitCode::from(1)
}
