//! Runs the built binary on throwaway git repositories, and on this one.

use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_rules(root: &Path, args: &[&str]) -> (Option<i32>, String) {
    let (code, stdout, _) = repo_rules_err(root, args);
    (code, stdout)
}

fn repo_rules_err(root: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_repo-rules")).arg("-C").arg(root).args(args).output().expect("run repo-rules");
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// Commits everything, whatever the user's git config says.
fn commit(root: &Path) {
    let ok = |args: &[&str]| assert!(Command::new("git").args(args).current_dir(root).status().expect("git").success());
    ok(&["add", "-A"]);
    ok(&["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "x"]);
}

const RATCHET: &str = "[[ratchet]]\nid = 'coverage'\nwhy = 'coverage only goes up'\nfile = 'codecov.yml'\n\
    pattern = '^\\s*target: (\\d+(?:\\.\\d+)?)%'\nmay = 'rise'\n";

fn repo(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&root);
    for (path, text) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
        std::fs::write(path, text).expect("write");
    }
    assert!(Command::new("git").args(["init", "-q"]).current_dir(&root).status().expect("git").success());
    root
}

const RULES: &str = "[[forbid]]\nid = 'todo'\nwhy = 'file an issue'\nfiles = ['**/*.rs']\npattern = 'TODO'\n";

#[test]
fn new_files_count_and_ignored_ones_do_not() {
    let files = [("repo-rules.toml", RULES), (".gitignore", "/target"), ("src/a.rs", "// TODO\n"), ("target/b.rs", "// TODO\n")];
    let root = repo("broken", &files);
    assert_eq!(repo_rules(&root, &["check"]), (Some(1), "src/a.rs:1: [todo] file an issue\n".into()));
    std::fs::write(root.join("src/a.rs"), "").expect("write");
    assert_eq!(repo_rules(&root, &["check"]), (Some(0), String::new()));
}

#[test]
fn what_cannot_be_checked_is_not_a_pass() {
    let root = repo("unknown", &[("repo-rules.toml", RULES), ("a.rs", "")]);
    assert_eq!(repo_rules(&root, &["check", "--rule", "no-such-rule"]).0, Some(2));
    assert_eq!(repo_rules(&root, &["--rules", "missing.toml", "check"]).0, Some(2));
}

#[test]
fn forbid_and_agree_need_no_base() {
    let rules = format!(
        "{RULES}[[agree]]\nid = 'same'\nwhy = 'one'\nat = [{{ file = 'a', pattern = '(.+)' }}, {{ file = 'b', pattern = '(.+)' }}]\n"
    );
    let root = repo("no-base", &[("repo-rules.toml", &rules), ("a", "1"), ("b", "1"), ("a.rs", "")]);
    assert_eq!(repo_rules(&root, &["check"]), (Some(0), String::new()));
    commit(&root);
    assert_eq!(repo_rules(&root, &["check", "--base", "HEAD"]), (Some(0), String::new()), "a base nobody uses is fine");
}

#[test]
fn a_ratchet_needs_a_base_that_is_a_commit() {
    let root = repo("ratchet-base", &[("repo-rules.toml", RATCHET), ("codecov.yml", "  target: 80%\n")]);
    commit(&root);
    let (code, out, err) = repo_rules_err(&root, &["check"]);
    assert_eq!((code, out.as_str()), (Some(2), ""));
    assert!(err.contains("--base"), "{err}");
    let (code, _, err) = repo_rules_err(&root, &["check", "--base", "no-such-rev"]);
    assert_eq!(code, Some(2));
    assert!(err.contains("shallow"), "{err}");
    assert_eq!(repo_rules(&root, &["check", "--base", "--help"]).0, Some(2), "a rev is never an option");
    // Even a rule that doesn't use the base can't hide a bad one.
    let root = repo("forbid-bad-base", &[("repo-rules.toml", RULES), ("a.rs", "")]);
    commit(&root);
    assert_eq!(repo_rules(&root, &["check", "--base", "no-such-rev"]).0, Some(2));
}

#[test]
fn a_number_that_moved_the_wrong_way_is_reported() {
    let root = repo("ratchet-move", &[("repo-rules.toml", RATCHET), ("codecov.yml", "a:\n  target: 80%\n")]);
    commit(&root);
    assert_eq!(repo_rules(&root, &["check", "--base", "HEAD"]), (Some(0), String::new()));
    std::fs::write(root.join("codecov.yml"), "\n\n  target: 78%\n").expect("write");
    let (code, out, _) = repo_rules_err(&root, &["check", "--base", "HEAD"]);
    assert_eq!((code, out.as_str()), (Some(1), "codecov.yml:3: [coverage] `78` here, `80` at HEAD: coverage only goes up\n"));
    std::fs::write(root.join("codecov.yml"), "  target: 81.5%\n").expect("write");
    assert_eq!(repo_rules(&root, &["check", "--base", "HEAD"]), (Some(0), String::new()));
}

#[test]
fn a_new_file_holds_with_a_note_on_stderr() {
    let root = repo("ratchet-new", &[("repo-rules.toml", RATCHET), ("other", "1")]);
    commit(&root);
    std::fs::write(root.join("codecov.yml"), "  target: 10%\n").expect("write");
    let (code, out, err) = repo_rules_err(&root, &["check", "--base", "HEAD"]);
    assert_eq!((code, out.as_str()), (Some(0), ""));
    assert!(err.contains("note: [coverage] codecov.yml is new, nothing was compared"), "{err}");
}

#[test]
fn the_base_is_read_relative_to_a_root_below_the_repository() {
    let root =
        repo("ratchet-sub", &[("sub/repo-rules.toml", RATCHET), ("sub/codecov.yml", "  target: 80%\n"), ("codecov.yml", "  target: 1%\n")]);
    commit(&root);
    let sub = root.join("sub");
    std::fs::write(sub.join("codecov.yml"), "  target: 79%\n").expect("write");
    let (code, out, _) = repo_rules_err(&sub, &["check", "--base", "HEAD"]);
    assert_eq!((code, out.as_str()), (Some(1), "codecov.yml:1: [coverage] `79` here, `80` at HEAD: coverage only goes up\n"));
}

#[test]
fn this_repository_keeps_its_own_rules() {
    assert_eq!(repo_rules(Path::new(env!("CARGO_MANIFEST_DIR")), &["check"]), (Some(0), String::new()));
}
