//! Checks a repository's written rules without compiling anything.

mod rules;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, bail, ensure};
use clap::{Parser, Subcommand};

use rules::{Base, Rules, Scope};

#[derive(Parser)]
#[command(name = "repo-rules", version, about, after_help = "Exit codes: 0 clean, 1 a rule is broken, 2 can't check.")]
struct Cli {
    /// The repository to check.
    #[arg(long, short = 'C', default_value = ".")]
    root: PathBuf,
    /// The rules file, relative to the repository.
    #[arg(long, default_value = "repo-rules.toml")]
    rules: PathBuf,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Check every rule, or only those named.
    Check {
        /// Check only this rule (repeatable).
        #[arg(long = "rule", value_name = "ID")]
        only: Vec<String>,
        /// The commit to compare with, for rules about change (`ratchet`). There is no default.
        #[arg(long, value_name = "REV")]
        base: Option<String>,
    },
    /// List the rules and why each exists.
    List,
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("repo-rules: {e:#}");
            ExitCode::from(2)
        }
    }
}

fn run(cli: Cli) -> anyhow::Result<ExitCode> {
    let path = cli.root.join(&cli.rules);
    let text = std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let rules = Rules::parse(&text).with_context(|| format!("{}", path.display()))?;
    let (only, base_rev) = match cli.command {
        Cmd::List => {
            for (id, why) in rules.list() {
                println!("{id}: {why}");
            }
            return Ok(ExitCode::SUCCESS);
        }
        Cmd::Check { only, base } => (only, base),
    };
    let known = rules.list().count();
    if let Some(id) = only.iter().find(|id| !rules.list().any(|(known, _)| known == id.as_str())) {
        bail!("no rule is called `{id}`: see `repo-rules list`");
    }
    // A bad `--base` is an error even when no rule uses it.
    let sha = base_rev.as_deref().map(|rev| resolve(&cli.root, rev)).transpose()?;
    let paths = tracked(&cli.root, &rules.scope(&only)?)?;
    let mut read = BTreeMap::new();
    let mut at_base = BTreeMap::new();
    let mut read_at_base = |path: &str| {
        let sha = sha.as_deref().context("no base")?;
        if !at_base.contains_key(path) {
            at_base.insert(path.to_owned(), show(&cli.root, sha, path)?);
        }
        Ok(at_base[path].clone())
    };
    let base = base_rev.as_deref().map(|rev| Base { rev, read: &mut read_at_base });
    let found = rules.check(
        &only,
        &paths,
        &mut |path| {
            // Read each file once, however many rules look at it.
            if !read.contains_key(path) {
                let bytes = std::fs::read(cli.root.join(path)).with_context(|| format!("read {path}"))?;
                read.insert(path.to_owned(), String::from_utf8_lossy(&bytes).into_owned());
            }
            Ok(read[path].clone())
        },
        base,
    )?;
    for p in &found.problems {
        println!("{p}");
    }
    for note in &found.notes {
        eprintln!("repo-rules: note: {note}");
    }
    let checked = if only.is_empty() { known } else { only.len() };
    eprintln!("repo-rules: {checked} rule(s), {} problem(s)", found.problems.len());
    Ok(if found.problems.is_empty() { ExitCode::SUCCESS } else { ExitCode::from(1) })
}

/// Runs git in `root` and returns what it printed.
fn git(root: &Path, args: &[&str]) -> anyhow::Result<Vec<u8>> {
    // `-C` alone says which repository. A git hook exports GIT_DIR and friends, which would override it and
    // read another repository's files. GIT_NO_LAZY_FETCH keeps a partial clone from fetching: the tool never does.
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_NO_LAZY_FETCH", "1")
        // A path that starts with `:` is a path, not a pattern.
        .env("GIT_LITERAL_PATHSPECS", "1")
        .output()
        .context("start git")?;
    ensure!(out.status.success(), "git {}: {}", args[0], String::from_utf8_lossy(&out.stderr).trim());
    Ok(out.stdout)
}

/// The commit `rev` names. It is never fetched: a shallow checkout may not have it.
fn resolve(root: &Path, rev: &str) -> anyhow::Result<String> {
    let commit = format!("{rev}^{{commit}}");
    let sha = git(root, &["rev-parse", "--verify", "--end-of-options", &commit])
        .with_context(|| format!("`--base {rev}` is not a commit here (is the checkout shallow? fetch more history)"))?;
    Ok(String::from_utf8_lossy(&sha).trim().to_owned())
}

/// A file's text in a commit, or none if the commit doesn't have it. `path` is relative to `root`, which
/// may be below the top of the repository.
fn show(root: &Path, sha: &str, path: &str) -> anyhow::Result<Option<String>> {
    let prefix = String::from_utf8(git(root, &["rev-parse", "--show-prefix"])?).context("a directory name isn't UTF-8")?;
    let full = format!("{}{path}", prefix.trim_end_matches('\n'));
    // From the top down: behind a symlink or a submodule the file may have existed, so it isn't new.
    for (end, _) in full.match_indices('/').chain([(full.len(), "")]) {
        let (part, last) = (&full[..end], end == full.len());
        let entry = git(root, &["ls-tree", "--full-tree", "-z", sha, "--", part])?;
        let (is_file, is_dir) = (entry.starts_with(b"100"), entry.starts_with(b"040000"));
        if entry.is_empty() || (is_file && !last) {
            return Ok(None);
        }
        ensure!(if last { is_file } else { is_dir }, "{part} at {sha} is a symlink, a submodule or a directory, not a file");
    }
    // Git stores what a filter such as LFS made of the file, which needn't hold the number.
    let attr = git(root, &["check-attr", "-z", "--source", sha, "filter", "--", path])?;
    let filter = attr.split(|&b| b == 0).nth(2).context("git check-attr said nothing")?;
    ensure!(matches!(filter, b"unspecified" | b"unset"), "{full} at {sha} goes through a git filter, so it can't be compared");
    let text = git(root, &["cat-file", "blob", &format!("{sha}:{full}")])?;
    Ok(Some(String::from_utf8_lossy(&text).into_owned()))
}

/// The files in scope that git tracks, and new ones it doesn't ignore, so a rule also holds before `git add`.
fn tracked(root: &Path, scope: &Scope) -> anyhow::Result<Vec<String>> {
    if scope.under.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec!["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--deduplicate", "--"];
    // Looking for new files walks every folder git is asked about, so ask only about those the rules name.
    if !scope.under.iter().any(String::is_empty) {
        args.extend(scope.under.iter().map(String::as_str));
        // A name at the top makes git walk down from there and print each name as the disk has it. Asked about one
        // folder alone, it repeats what it was asked, and where case doesn't count `CI/x` passes for a new file.
        args.push("repo-rules.toml");
    }
    let out = git(root, &args)?;
    let names = String::from_utf8(out).context("a file name isn't UTF-8")?;
    // A deleted file stays listed until the deletion is staged; a symlink is checked at its target.
    let is_file = |p: &&str| root.join(p).symlink_metadata().is_ok_and(|m| m.is_file());
    Ok(names.split_terminator('\0').filter(|p| scope.has(p)).filter(is_file).map(str::to_owned).collect())
}
