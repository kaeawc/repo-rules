# repo-rules

Checks a repository's written rules without compiling anything: text that must not appear, and values that must
match across files.

```console
$ repo-rules check
src/worker.rs:41: [sleep] wait on the event, not on time
clippy.toml:2: [msrv] `1.98` here, `1.99` at Cargo.toml:6: clippy must lint for the Rust version we promise
repo-rules: 2 rule(s), 2 problem(s)
```

## Install

```bash
cargo binstall repo-rules    # a prebuilt binary
```

Or unpack `repo-rules-<target>-v<version>.tar.gz` from the
[releases](https://github.com/kaeawc/repo-rules/releases): Linux on x86_64 and arm64, macOS on Apple silicon.
Elsewhere, build it with `cargo install --locked --git https://github.com/kaeawc/repo-rules`.

## Use

```bash
repo-rules check                 # every rule
repo-rules check --rule sleep    # one rule
repo-rules list                  # the rules, and why each exists
```

Rules live in `repo-rules.toml`:

```toml
[[forbid]]
id = "sleep"
why = "wait on the event, not on time"
files = ["src/**/*.rs"]
pattern = 'thread::sleep\('
allow = [{ files = "src/clock.rs", why = "the one place that sleeps" }]

[[agree]]
id = "msrv"
why = "clippy must lint for the Rust version we promise"
at = [
    { file = "Cargo.toml", pattern = '^rust-version = "(.+)"' },
    { file = "clippy.toml", pattern = '^msrv = "(.+)"' },
]
```

Patterns are [regular expressions](https://docs.rs/regex/latest/regex/#syntax), matched a line at a time. In
globs, `*` stops at `/` and `**` doesn't. It checks the files git tracks and new ones git doesn't ignore.

A rule can't go quietly out of date. An exception nothing needs any more is a problem, and a rule whose files or
values are gone is an error.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Every rule holds |
| 1 | A rule is broken, or an exception is out of date |
| 2 | Can't check: a bad rules file, an unknown rule, a missing file |

## Limits

- It reads text, not Rust: a match in a comment or a string counts.
- For rules about the shape of code, use [ast-grep](https://ast-grep.github.io).

## License

MIT or Apache-2.0, at your option.
