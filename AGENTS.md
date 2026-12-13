# repo-rules

Checks a repository's written rules without compiling anything.

## Map

- `src/rules.rs`: the rules file and checking it. Files come in through a closure, so tests need no disk.
- `src/main.rs`: commands; lists files with `git ls-files` and reads each at most once.
- `repo-rules.toml`: this repository's own rules, checked by `tests/cli.rs`.
- `ci-verdict.toml`: which CI steps a pull request may skip.
- `.github/workflows/release.yml`: releases each new version in `Cargo.toml`.

A new kind of rule must earn its place: it can't be said with `forbid` or `agree`, and ast-grep can't do it. Every
kind needs an answer to "how does this rule go stale, and who notices?".

## Rules

- Work on a branch and open a pull request. Never push to `main`.
- A check answers in under a second. Work grows with the change or the named target, never with the
  size of the repository.
- Never report success for work that didn't happen: no match, no input or an unreadable file is an
  error with its own exit code.
- A new dependency needs a reason: `default-features = false`, only the features used, one version
  of every crate (`deny.toml`).
- No `unsafe`.
- Unit tests live in the module. `tests/cli.rs` runs the built binary. Tests write only under
  `CARGO_TARGET_TMPDIR`.
- A number in the README names the machine, the date and the command that reproduces it.

## Validate

```bash
cargo fmt --check && cargo lint && cargo t
```

CI also runs `cargo deny`, `cargo shear`, actionlint, zizmor, shellcheck and typos. `ci` is the one check to
require.

## Releasing

Merging a version change publishes it. Do it without asking once the version is ready and has proven its value:
[RELEASING.md](RELEASING.md), which is the same in every tool, says what that takes.

## Main is red

The run summary lists the merges it covers. Run the failed test alone at a commit in that range
until you find the one that broke it, then fix forward:

```bash
gh workflow run ci.yml -f job=rust -f ref=<full sha> -f test='test(=name)'
```

If it also fails on your machine, [one-unit](https://github.com/kaeawc/one-unit) finds the merge in seconds:

```bash
one-unit test repo-rules::bin/repo-rules rules::tests::<name> --range <last green sha>..origin/main
one-unit test repo-rules::cli <name> --range <last green sha>..origin/main
```
