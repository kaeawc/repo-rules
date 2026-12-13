//! Checks a repository's written rules without compiling anything.

mod rules;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

use anyhow::{Context, bail, ensure};
use clap::{Parser, Subcommand};

use rules::Rules;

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
    let only = match cli.command {
        Cmd::List => {
            for (id, why) in rules.list() {
                println!("{id}: {why}");
            }
            return Ok(ExitCode::SUCCESS);
        }
        Cmd::Check { only } => only,
    };
    let known = rules.list().count();
    if let Some(id) = only.iter().find(|id| !rules.list().any(|(known, _)| known == id.as_str())) {
        bail!("no rule is called `{id}`: see `repo-rules list`");
    }
    let paths = tracked(&cli.root)?;
    let mut read = BTreeMap::new();
    let problems = rules.check(&only, &paths, &mut |path| {
        // Read each file once, however many rules look at it.
        if !read.contains_key(path) {
            let bytes = std::fs::read(cli.root.join(path)).with_context(|| format!("read {path}"))?;
            read.insert(path.to_owned(), String::from_utf8_lossy(&bytes).into_owned());
        }
        Ok(read[path].clone())
    })?;
    for p in &problems {
        println!("{p}");
    }
    let checked = if only.is_empty() { known } else { only.len() };
    eprintln!("repo-rules: {checked} rule(s), {} problem(s)", problems.len());
    Ok(if problems.is_empty() { ExitCode::SUCCESS } else { ExitCode::from(1) })
}

/// Files git tracks, and new ones it doesn't ignore, so a rule also holds before `git add`.
fn tracked(root: &std::path::Path) -> anyhow::Result<Vec<String>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--deduplicate"])
        .output()
        .context("start git")?;
    ensure!(out.status.success(), "git ls-files: {}", String::from_utf8_lossy(&out.stderr).trim());
    let names = String::from_utf8(out.stdout).context("a file name isn't UTF-8")?;
    // A deleted file stays listed until the deletion is staged; a symlink is checked at its target.
    let is_file = |p: &&str| root.join(p).symlink_metadata().is_ok_and(|m| m.is_file());
    Ok(names.split_terminator('\0').filter(is_file).map(str::to_owned).collect())
}
