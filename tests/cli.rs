//! Runs the built binary on throwaway git repositories, and on this one.

use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_rules(root: &Path, args: &[&str]) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_repo-rules")).arg("-C").arg(root).args(args).output().expect("run repo-rules");
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned())
}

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
fn this_repository_keeps_its_own_rules() {
    assert_eq!(repo_rules(Path::new(env!("CARGO_MANIFEST_DIR")), &["check"]), (Some(0), String::new()));
}
