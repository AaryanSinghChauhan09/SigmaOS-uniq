#![forbid(unsafe_code)]
use sigmaos_uniq::{uniq_lines, UniqOpts};
use std::env;
use std::fs;
use std::io::{self, Read};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "--version") {
        println!("Usage: uniq [OPTION]... [INPUT [OUTPUT]]\n\nFilter adjacent matching lines from INPUT (or standard input),\nwriting to OUTPUT (or standard output).\n\n  -c, --count           prefix lines by the number of occurrences\n  -d, --repeated        only print duplicate lines, one for each group\n  -D                    print all duplicate lines\n  -f, --skip-fields=N   avoid comparing the first N fields\n  -i, --ignore-case     ignore differences in case when comparing\n  -s, --skip-chars=N    avoid comparing the first N characters\n  -u, --unique          only print unique lines\n      --help        display this help and exit\n      --version     output version information and exit");
        return ExitCode::SUCCESS;
    }
    let mut o = UniqOpts::default();
    let mut pos: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "-c" | "--count" => o.count = true,
            "-d" | "--repeated" => o.repeated = true,
            "-D" => o.all_repeated = true,
            "-i" | "--ignore-case" => o.ignore_case = true,
            "-u" | "--unique" => o.unique = true,
            "-f" | "--skip-fields" => {
                i += 1;
                o.skip_fields = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(0);
            }
            "-s" | "--skip-chars" => {
                i += 1;
                o.skip_chars = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(0);
            }
            s if s.starts_with("--skip-fields=") => o.skip_fields = s[14..].parse().unwrap_or(0),
            s if s.starts_with("--skip-chars=") => o.skip_chars = s[13..].parse().unwrap_or(0),
            s if s.starts_with('-') && s.len() > 1 => {
                let mut ok = true;
                for c in s[1..].chars() {
                    match c {
                        'c' => o.count = true,
                        'd' => o.repeated = true,
                        'D' => o.all_repeated = true,
                        'i' => o.ignore_case = true,
                        'u' => o.unique = true,
                        'f' | 's' => {
                            eprintln!("uniq: option requires an argument -- '{c}'");
                            return ExitCode::from(1);
                        }
                        _ => ok = false,
                    }
                }
                if !ok {
                    eprintln!("uniq: invalid option -- '{}'", &s[1..2]);
                    eprintln!("Try 'uniq --help' for more information.");
                    return ExitCode::from(1);
                }
            }
            _ => pos.push(a.clone()),
        }
        i += 1;
    }
    let input_text = if pos.is_empty() || pos[0] == "-" {
        let mut s = String::new();
        io::stdin().read_to_string(&mut s).ok();
        s
    } else {
        match fs::read_to_string(&pos[0]) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("uniq: {e}");
                return ExitCode::from(1);
            }
        }
    };
    // split preserving lines; drop the phantom line after trailing newline
    let mut lines: Vec<String> = if input_text.is_empty() {
        Vec::new()
    } else {
        input_text.split('\n').map(|s| s.to_string()).collect()
    };
    if input_text.ends_with('\n') {
        lines.pop();
    }
    let out = uniq_lines(&lines, &o);
    let result = out.join("\n");
    if !out.is_empty() {
        println!("{result}");
    }
    if pos.len() > 1 {
        if let Err(e) = fs::write(&pos[1], format!("{}\n", result)) {
            eprintln!("uniq: {}: {e}", pos[1]);
            return ExitCode::from(1);
        }
    }
    ExitCode::SUCCESS
}
