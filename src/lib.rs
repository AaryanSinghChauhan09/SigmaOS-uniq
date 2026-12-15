//! uniq — faithful port of GNU coreutils uniq(1).
//!
//! Clean-room reimplementation of uniq.c observable behaviour:
//!   - adjacent-duplicate filtering with -c/-d/-D/-u output modes
//!   - --all-repeated[=METHOD] group delimiters (none/prepend/separate)
//!   - --group[=METHOD] grouping (prepend/append/separate/both)
//!   - -f fields / -s chars / -w check-chars comparison window, -i case
//!   - obsolete -N skip-fields syntax and +N skip-chars operand
//!   - -z NUL line delimiter
//!   - POSIXLY_CORRECT / _POSIX2_VERSION handling
#![forbid(unsafe_code)]

use std::io::{self, BufRead, Write};
use std::sync::OnceLock;

pub fn is_utf8_locale() -> bool {
    static UTF8: OnceLock<bool> = OnceLock::new();
    *UTF8.get_or_init(|| {
        // gnulib resolves the codeset via setlocale(LC_ALL, "") +
        // nl_langinfo(CODESET); locale names like "en_IN" carry no
        // codeset suffix yet resolve to UTF-8 through the locale
        // archive, so ask `locale charmap` when available and fall
        // back to the environment otherwise.
        if let Ok(out) = std::process::Command::new("locale")
            .arg("charmap")
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
        {
            if out.status.success() {
                let cs = String::from_utf8_lossy(&out.stdout).to_ascii_uppercase();
                let cs = cs.trim();
                if cs.contains("UTF-8") || cs.contains("UTF8") {
                    return true;
                }
                if !cs.is_empty() {
                    return false;
                }
            }
        }
        for var in ["LC_ALL", "LC_CTYPE", "LANG"] {
            if let Ok(v) = std::env::var(var) {
                if v.is_empty() {
                    continue;
                }
                let u = v.to_ascii_uppercase();
                return u.contains("UTF-8") || u.contains("UTF8");
            }
        }
        false
    })
}

fn unibyte_locale() -> bool {
    !is_utf8_locale()
}

// ------------------------------------------------------------------
// quotearg: faithful port of quotearg_buffer_restyled for the styles
// pathchk needs (shell_escape+colon, shell_escape_always, locale).
// ------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum QStyle {
    /// Resolved shell_always_quoting_style (all shell styles resolve
    /// to this inside quotearg_buffer_restyled).
    ShellAlways,
    /// c_quoting_style (single-quote restyle).
    CQuote,
    /// locale_quoting_style.
    Locale,
}

struct QState {
    out: Vec<u8>,
    elide: bool,
    style: QStyle,
    escaping: bool,
    pending_shell_escape_end: bool,
    encountered_single_quote: bool,
    all_compat: bool,
    unibyte: bool,
    qtt_colon: bool,
}

impl QState {
    #[inline]
    fn store(&mut self, c: u8) {
        self.out.push(c);
    }

    /// START_ESC — Err means C `goto force_outer_quoting_style`.
    fn start_esc(&mut self) -> Result<(), ()> {
        if self.elide {
            return Err(());
        }
        self.escaping = true;
        if self.style == QStyle::ShellAlways && !self.pending_shell_escape_end {
            self.store(b'\'');
            self.store(b'$');
            self.store(b'\'');
            self.pending_shell_escape_end = true;
        }
        self.store(b'\\');
        Ok(())
    }

    /// END_ESC — runs before every store_c.
    fn end_esc(&mut self) {
        if self.pending_shell_escape_end && !self.escaping {
            self.store(b'\'');
            self.store(b'\'');
            self.pending_shell_escape_end = false;
        }
    }
}

/// UTF-8 quote marks for locale_quoting_style (gettext_quote fallback).
fn locale_quotes() -> (&'static [u8], &'static [u8]) {
    if is_utf8_locale() {
        ("\u{2018}".as_bytes(), "\u{2019}".as_bytes())
    } else {
        (b"'", b"'")
    }
}

/// scan one char / multibyte sequence: (length, printable)
fn scan_mb(arg: &[u8], i: usize, unibyte: bool) -> (usize, bool) {
    if unibyte {
        let c = arg[i];
        return (1, (0x20..=0x7e).contains(&c));
    }
    let rest = &arg[i..];
    match std::str::from_utf8(rest) {
        Ok(s) => {
            let ch = s.chars().next().unwrap();
            (ch.len_utf8(), is_c32print(ch))
        }
        Err(e) => {
            let v = e.valid_up_to();
            if v > 0 {
                let ch = std::str::from_utf8(&rest[..v])
                    .unwrap()
                    .chars()
                    .next()
                    .unwrap();
                (ch.len_utf8(), is_c32print(ch))
            } else {
                (1, false)
            }
        }
    }
}

/// gnulib c32isprint on glibc/Linux resolves to the system iswprint(3)
/// under the (already set) locale.
fn is_c32print(ch: char) -> bool {
    !ch.is_control()
}

/// Result of one quotearg_buffer_restyled pass: output bytes plus the
/// state variables that persist across C's `goto process_input`
/// re-run (pending_shell_escape_end, encountered_single_quote,
/// all_c_and_shell_quote_compat are declared before the label in
/// coreutils 9.4's quotearg.c and therefore carry over).
#[derive(Default)]
pub struct QResult {
    out: Vec<u8>,
    pending_end: bool,
    all_compat: bool,
    encountered_sq: bool,
}

/// One pass of quotearg_buffer_restyled.
/// `pending0` seeds pending_shell_escape_end (nonzero only on the
/// C-faithful re-run after the single-quote scan pass).
/// Err(()) == C `goto force_outer_quoting_style`.
fn quotearg_pass(
    arg: &[u8],
    elide: bool,
    style: QStyle,
    qtt_colon: bool,
    pending0: bool,
) -> Result<QResult, ()> {
    let n = arg.len();
    let (left_quote, right_quote) = if style == QStyle::Locale {
        locale_quotes()
    } else {
        (&b"'"[..], &b"'"[..])
    };
    // quote_string: c/shell styles use "'" (shell) or "\"" (c);
    // locale uses right_quote.
    let quote_string: &[u8] = match style {
        QStyle::CQuote => b"\"",
        QStyle::Locale => right_quote,
        _ => b"'",
    };
    // is_shell: C `quoting_style == shell_always_quoting_style` after
    // style resolution — true for both ShellAlways and CQuote? No:
    // CQuote is the literal c_quoting_style, not shell_always.
    let is_shell = style == QStyle::ShellAlways;

    let mut q = QState {
        out: Vec::new(),
        elide,
        style,
        escaping: false,
        pending_shell_escape_end: pending0,
        encountered_single_quote: false,
        all_compat: true,
        unibyte: unibyte_locale(),
        qtt_colon,
    };

    // ---- style-resolution switch ----
    match style {
        QStyle::CQuote => {
            if !elide {
                q.store(b'"');
            }
        }
        QStyle::Locale => {
            if !elide {
                for &b in left_quote {
                    q.store(b);
                }
            }
        }
        QStyle::ShellAlways => {
            if !elide {
                q.store(b'\'');
            }
        }
    }

    let mut i = 0usize;
    while i < n {
        q.escaping = false;
        let mut is_right_quote = false;
        // backslash_escapes && style != shell_always && quote_string_len
        // && memeq(arg+i, quote_string)
        if style != QStyle::ShellAlways
            && !quote_string.is_empty()
            && arg[i..].starts_with(quote_string)
        {
            if elide {
                return Err(());
            }
            is_right_quote = true;
        }

        let c = arg[i];
        let mut compat = false;
        let mut esc: Option<u8> = None;
        let mut mb: Option<(usize, bool)> = None;
        let mut pre: Option<&'static [u8]> = None;

        match c {
            0 => {
                q.start_esc()?;
                if style != QStyle::ShellAlways && i + 1 < n && arg[i + 1].is_ascii_digit() {
                    q.store(b'0');
                    q.store(b'0');
                }
                // c = '0' → store_c stores '0' after the escape prefix
                q.end_esc();
                q.store(b'0');
                if !compat {
                    q.all_compat = false;
                }
                i += 1;
                continue;
            }
            b'?' => {
                // trigraph split only for c_quoting_style with
                // QA_SPLIT_TRIGRAPHS — never set for our callers.
                if is_shell && elide {
                    return Err(());
                }
            }
            0x07 => esc = Some(b'a'),
            0x08 => esc = Some(b'b'),
            0x0c => esc = Some(b'f'),
            b'\n' => {
                if is_shell && elide {
                    return Err(());
                }
                esc = Some(b'n');
            }
            b'\r' => {
                if is_shell && elide {
                    return Err(());
                }
                esc = Some(b'r');
            }
            b'\t' => {
                if is_shell && elide {
                    return Err(());
                }
                esc = Some(b't');
            }
            0x0b => esc = Some(b'v'),
            b'\\' => {
                if is_shell {
                    if elide {
                        return Err(());
                    }
                    // goto store_c: raw backslash
                } else {
                    esc = Some(b'\\');
                }
            }
            b'{' | b'}' => {
                if n == 1 {
                    // isolated → falls into #/~ group → i==0 →
                    // space/special group
                    compat = true;
                    if is_shell && elide {
                        return Err(());
                    }
                }
            }
            b'#' | b'~' => {
                if i == 0 {
                    compat = true;
                    if is_shell && elide {
                        return Err(());
                    }
                }
            }
            b' ' => {
                compat = true;
                if is_shell && elide {
                    return Err(());
                }
            }
            b'!' | b'"' | b'$' | b'&' | b'(' | b')' | b'*' | b';' | b'<' | b'=' | b'>' | b'['
            | b'^' | b'`' | b'|' => {
                if is_shell && elide {
                    return Err(());
                }
            }
            b'\'' => {
                q.encountered_single_quote = true;
                compat = true;
                if is_shell {
                    if elide {
                        return Err(());
                    }
                    pre = Some(b"'\\'");
                    q.pending_shell_escape_end = false;
                }
            }
            b'%'
            | b'+'
            | b','
            | b'-'
            | b'.'
            | b'/'
            | b'0'..=b'9'
            | b'A'..=b'Z'
            | b']'
            | b'_'
            | b'a'..=b'z'
            | b':' => {
                compat = true;
            }
            _ => {
                mb = Some(scan_mb(arg, i, q.unibyte));
            }
        }

        if let Some((m, printable)) = mb {
            compat = printable;
            if 1 < m || (!printable) {
                // multibyte sequence or unprintable unibyte char
                let ilim = i + m;
                let mut j = i;
                let mut cc = arg[j];
                loop {
                    if !printable {
                        q.start_esc()?;
                        q.store(b'0' + (cc >> 6));
                        q.store(b'0' + ((cc >> 3) & 7));
                        cc = b'0' + (cc & 7);
                    } else if is_right_quote {
                        q.store(b'\\');
                        is_right_quote = false;
                    }
                    if ilim <= j + 1 {
                        break;
                    }
                    q.end_esc();
                    q.store(cc);
                    j += 1;
                    cc = arg[j];
                }
                q.end_esc();
                q.store(cc);
                if !compat {
                    q.all_compat = false;
                }
                i = j + 1;
                continue;
            }
        }

        // quote_these_too escape: consulted when
        // ((backslash_escapes && style != shell_always) || elide)
        // && quote_these_too && bit(c).  backslash_escapes and
        // quote_string_len are always true for our styles; only ':'
        // is ever flagged.
        if !is_right_quote && (!is_shell || elide) && q.qtt_colon && c == b':' {
            q.start_esc()?;
            q.end_esc();
            q.store(b':');
            if !compat {
                q.all_compat = false;
            }
            i += 1;
            continue;
        }

        if let Some(p) = pre {
            for &b in p {
                q.store(b);
            }
        }
        if esc.is_some() {
            q.start_esc()?;
        }
        q.end_esc();
        q.store(esc.unwrap_or(c));
        if !compat {
            q.all_compat = false;
        }
        i += 1;
    }

    if q.out.is_empty() && is_shell && elide {
        return Err(());
    }

    // closing quote_string
    if !elide {
        for &b in quote_string {
            q.store(b);
        }
    }
    Ok(QResult {
        out: q.out,
        pending_end: q.pending_shell_escape_end,
        all_compat: q.all_compat,
        encountered_sq: q.encountered_single_quote,
    })
}

/// Non-elide shell_always pass with the C-faithful single-quote
/// handling: a scan pass detects whether every character is compatible
/// with both C and shell quoting; if so the result is restyled to
/// c_quoting_style, otherwise the pass re-runs with
/// pending_shell_escape_end carried over from the scan.
fn quotearg_shell_full(arg: &[u8], qtt_colon: bool) -> Vec<u8> {
    let r = quotearg_pass(arg, false, QStyle::ShellAlways, qtt_colon, false).unwrap_or_default();
    if !r.encountered_sq {
        return r.out;
    }
    if r.all_compat {
        return quotearg_pass(arg, false, QStyle::CQuote, qtt_colon, false)
            .map(|x| x.out)
            .unwrap_or_default();
    }
    quotearg_pass(arg, false, QStyle::ShellAlways, qtt_colon, r.pending_end)
        .map(|x| x.out)
        .unwrap_or_default()
}

/// quotef(): shell-escape quoting with ':' in quote_these_too.
/// Used for file-name diagnostics (coreutils quotef).
pub fn quotef(name: &[u8]) -> Vec<u8> {
    match quotearg_pass(name, true, QStyle::ShellAlways, true, false) {
        Ok(v) => v.out,
        Err(()) => quotearg_shell_full(name, false),
    }
}

/// quoteaf(): shell_escape_always_quoting_style — always '…' quoted,
/// restyled to "…" when a single quote is the only problem.
pub fn quoteaf(name: &[u8]) -> Vec<u8> {
    quotearg_shell_full(name, false)
}

/// quote(): locale_quoting_style — always quoted, C-style escapes.
pub fn quote_locale(name: &[u8]) -> Vec<u8> {
    quotearg_pass(name, false, QStyle::Locale, false, false)
        .map(|x| x.out)
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// uniq engine (check_file / writeline / find_field / different in uniq.c)
// ---------------------------------------------------------------------------

/// --all-repeated[=METHOD] delimiter methods (delimit_method).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelimMethod {
    None,
    Prepend,
    Separate,
}

/// --group[=METHOD] grouping methods (grouping_method).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grouping {
    None,
    Prepend,
    Append,
    Separate,
    Both,
}

#[derive(Debug, Clone)]
pub struct UniqOpts {
    /// -c: prefix lines by the number of occurrences.
    pub count: bool,
    pub output_unique: bool,
    pub output_first_repeated: bool,
    pub output_later_repeated: bool,
    pub ignore_case: bool,
    pub skip_fields: usize,
    pub skip_chars: usize,
    /// -w: compare no more than N characters (usize::MAX = unlimited).
    pub check_chars: usize,
    pub grouping: Grouping,
    pub delimit_groups: DelimMethod,
    /// Line delimiter ('\n' or '\0' with -z).
    pub delimiter: u8,
}

impl Default for UniqOpts {
    fn default() -> Self {
        Self {
            count: false,
            output_unique: true,
            output_first_repeated: true,
            output_later_repeated: false,
            ignore_case: false,
            skip_fields: 0,
            skip_chars: 0,
            check_chars: usize::MAX,
            grouping: Grouping::None,
            delimit_groups: DelimMethod::None,
            delimiter: b'\n',
        }
    }
}

/// Why the run ended abnormally.
#[derive(Debug)]
pub enum UniqError {
    /// Input read failure (reported as "error reading %s").
    Read(io::Error),
    /// Output write failure.
    Write(io::Error),
    /// -c with more than UINTMAX_MAX repeated lines.
    TooMany,
}

/// field_sep(): isblank(ch) || ch == '\n'  (single-byte isblank = space/tab).
fn field_sep(c: u8) -> bool {
    c == b' ' || c == b'\t' || c == b'\n'
}

/// find_field(): offset of the first compared byte within `line`
/// (which includes the trailing delimiter; the delimiter itself and
/// everything after `size = len - 1` is excluded).
fn find_field(line: &[u8], skip_fields: usize, skip_chars: usize) -> usize {
    let size = line.len() - 1;
    let mut i = 0usize;
    for _ in 0..skip_fields {
        if i >= size {
            break;
        }
        while i < size && field_sep(line[i]) {
            i += 1;
        }
        while i < size && !field_sep(line[i]) {
            i += 1;
        }
    }
    i += skip_chars.min(size - i);
    i
}

fn ascii_toupper(c: u8) -> u8 {
    if c.is_ascii_lowercase() {
        c - 32
    } else {
        c
    }
}

/// different(): true when the compared fields differ.
/// `old`/`new` are the field slices (delimiter already excluded).
fn different(old: &[u8], new: &[u8], check_chars: usize, ignore_case: bool) -> bool {
    let oldlen = old.len().min(check_chars);
    let newlen = new.len().min(check_chars);
    if oldlen != newlen {
        return true;
    }
    if ignore_case {
        old[..oldlen]
            .iter()
            .zip(new[..newlen].iter())
            .any(|(&a, &b)| ascii_toupper(a) != ascii_toupper(b))
    } else {
        old[..oldlen] != new[..newlen]
    }
}

/// readlinebuffer_delim(): next line including its delimiter.
/// An unterminated final line gets the delimiter appended.
/// Returns Ok(false) at EOF before any byte.
fn read_line_delim<R: BufRead + ?Sized>(
    r: &mut R,
    delim: u8,
    buf: &mut Vec<u8>,
) -> Result<bool, io::Error> {
    buf.clear();
    loop {
        let avail = r.fill_buf()?;
        if avail.is_empty() {
            if buf.is_empty() {
                return Ok(false);
            }
            if *buf.last().unwrap() == delim {
                return Ok(true);
            }
            buf.push(delim);
            return Ok(true);
        }
        match avail.iter().position(|&c| c == delim) {
            Some(pos) => {
                buf.extend_from_slice(&avail[..=pos]);
                r.consume(pos + 1);
                return Ok(true);
            }
            None => {
                buf.extend_from_slice(avail);
                let n = avail.len();
                r.consume(n);
            }
        }
    }
}

fn field_slice(line: &[u8], off: usize) -> &[u8] {
    &line[off..line.len() - 1]
}

/// writeline(): emit `line` (with delimiter) subject to the output
/// mode gates; `linecount` is the group's match count, `match_` whether
/// the following line matched.
fn writeline<W: Write + ?Sized>(
    out: &mut W,
    line: &[u8],
    match_: bool,
    linecount: u64,
    o: &UniqOpts,
) -> Result<(), io::Error> {
    let emit = if linecount == 0 {
        o.output_unique
    } else if !match_ {
        o.output_first_repeated
    } else {
        o.output_later_repeated
    };
    if !emit {
        return Ok(());
    }
    if o.count {
        write!(out, "{:7} ", linecount + 1)?;
    }
    out.write_all(line)
}

/// check_file(): run uniq over `input`, writing to `output`.
pub fn uniq_stream<R: BufRead + ?Sized, W: Write + ?Sized>(
    input: &mut R,
    output: &mut W,
    o: &UniqOpts,
) -> Result<(), UniqError> {
    let delim = o.delimiter;
    let mut rd_err = None;
    macro_rules! read_line {
        ($buf:expr) => {
            match read_line_delim(input, delim, &mut $buf) {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => {
                    rd_err = Some(e);
                    break;
                }
            }
        };
    }

    if o.output_unique && o.output_first_repeated && !o.count {
        // Fast path: every input line is printed (grouping mode), or
        // only first-of-group lines (plain mode).
        let mut prev: Vec<u8> = Vec::new();
        let mut cur: Vec<u8> = Vec::new();
        let mut prev_off = 0usize;
        let mut have_prev = false;
        let mut first_group_printed = false;
        loop {
            read_line!(cur);
            let off = find_field(&cur, o.skip_fields, o.skip_chars);
            let new_group = !have_prev
                || different(
                    field_slice(&cur, off),
                    field_slice(&prev, prev_off),
                    o.check_chars,
                    o.ignore_case,
                );
            if new_group
                && o.grouping != Grouping::None
                && (o.grouping == Grouping::Prepend
                    || o.grouping == Grouping::Both
                    || (first_group_printed
                        && (o.grouping == Grouping::Append || o.grouping == Grouping::Separate)))
            {
                output.write_all(&[delim]).map_err(UniqError::Write)?;
            }
            if new_group || o.grouping != Grouping::None {
                output.write_all(&cur).map_err(UniqError::Write)?;
                std::mem::swap(&mut prev, &mut cur);
                prev_off = off;
                have_prev = true;
                first_group_printed = true;
            }
        }
        if (o.grouping == Grouping::Both || o.grouping == Grouping::Append) && first_group_printed {
            output.write_all(&[delim]).map_err(UniqError::Write)?;
        }
    } else {
        let mut prev: Vec<u8> = Vec::new();
        let mut cur: Vec<u8> = Vec::new();
        // First line must exist or there is nothing to do.
        match read_line_delim(input, delim, &mut prev) {
            Ok(true) => {}
            Ok(false) => {
                if let Some(e) = rd_err.take() {
                    return Err(UniqError::Read(e));
                }
                return Ok(());
            }
            Err(e) => return Err(UniqError::Read(e)),
        }
        let mut prev_off = find_field(&prev, o.skip_fields, o.skip_chars);
        let mut match_count: u64 = 0;
        let mut first_delimiter = true;
        loop {
            match read_line_delim(input, delim, &mut cur) {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => {
                    rd_err = Some(e);
                    break;
                }
            }
            let this_off = find_field(&cur, o.skip_fields, o.skip_chars);
            let match_ = !different(
                field_slice(&cur, this_off),
                field_slice(&prev, prev_off),
                o.check_chars,
                o.ignore_case,
            );
            match_count += match_ as u64;
            if match_count == u64::MAX {
                if o.count {
                    return Err(UniqError::TooMany);
                }
                match_count -= 1;
            }

            if o.delimit_groups != DelimMethod::None {
                if !match_ {
                    if match_count != 0 {
                        first_delimiter = false;
                    }
                } else if match_count == 1
                    && (o.delimit_groups == DelimMethod::Prepend
                        || (o.delimit_groups == DelimMethod::Separate && !first_delimiter))
                {
                    output.write_all(&[delim]).map_err(UniqError::Write)?;
                }
            }

            if !match_ || o.output_later_repeated {
                writeline(output, &prev, match_, match_count, o).map_err(UniqError::Write)?;
                std::mem::swap(&mut prev, &mut cur);
                prev_off = this_off;
                if !match_ {
                    match_count = 0;
                }
            }
        }
        writeline(output, &prev, false, match_count, o).map_err(UniqError::Write)?;
    }
    if let Some(e) = rd_err {
        return Err(UniqError::Read(e));
    }
    Ok(())
}
