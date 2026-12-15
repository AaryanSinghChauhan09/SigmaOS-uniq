# SigmaOS-uniq

uniq(1)-compatible adjacent-duplicate filter — faithful port of GNU
coreutils uniq.c.

- `-c`/`-d`/`-u`/`-D` output modes, `--all-repeated[=METHOD]` group
  delimiters (none/prepend/separate)
- `--group[=METHOD]` grouping (prepend/append/separate/both)
- `-f` fields / `-s` chars / `-w` check-chars comparison window, `-i`
  ASCII case folding; `-z` NUL delimiter
- Obsolete `-N` skip-fields and `+N` skip-chars operand syntax
- `_POSIX2_VERSION`/`POSIXLY_CORRECT` handling, argmatch-style
  long-option abbreviation, quotearg diagnostics, SIGPIPE death (141)

## Build & Test

```sh
cargo build
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

Differential contract: byte-identical stdout/stderr/exit-code vs GNU
`uniq` 9.4 (see `tests/integration_test.rs`; ~5000-case fuzz clean).

## License

GPL-3.0-or-later — see [LICENSE](LICENSE).
