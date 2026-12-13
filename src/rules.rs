//! The rules file, and checking it against the files' text.

use std::fmt;

use anyhow::{Context, bail, ensure};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use regex::Regex;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Rules {
    #[serde(default)]
    forbid: Vec<Forbid>,
    #[serde(default)]
    agree: Vec<Agree>,
}

/// Text that must not appear, outside the listed exceptions.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Forbid {
    id: String,
    why: String,
    files: Vec<String>,
    pattern: String,
    #[serde(default)]
    allow: Vec<Allow>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Allow {
    files: String,
    why: String,
}

/// One value written in several places that must be the same in all of them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Agree {
    id: String,
    why: String,
    at: Vec<Place>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Place {
    file: String,
    /// The first group is the value.
    pattern: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Problem {
    /// `path:line`, or the rules file's entry that is out of date.
    at: String,
    id: String,
    message: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: [{}] {}", self.at, self.id, self.message)
    }
}

type Read<'a> = dyn FnMut(&str) -> anyhow::Result<String> + 'a;

impl Rules {
    pub(crate) fn parse(text: &str) -> anyhow::Result<Self> {
        let rules: Self = toml::from_str(text)?;
        let mut ids: Vec<&str> = rules.list().map(|(id, _)| id).collect();
        ensure!(!ids.is_empty(), "no rules");
        ids.sort_unstable();
        if let Some([id, _]) = ids.windows(2).find(|w| w[0] == w[1]) {
            bail!("two rules are called `{id}`");
        }
        for a in &rules.agree {
            ensure!(a.at.len() > 1, "{}: needs two or more places to compare", a.id);
        }
        Ok(rules)
    }

    /// Every rule's id and reason.
    pub(crate) fn list(&self) -> impl Iterator<Item = (&str, &str)> {
        let forbid = self.forbid.iter().map(|r| (r.id.as_str(), r.why.as_str()));
        forbid.chain(self.agree.iter().map(|r| (r.id.as_str(), r.why.as_str())))
    }

    /// Checks the rules named in `only` (all of them if empty).
    pub(crate) fn check(&self, only: &[String], paths: &[String], read: &mut Read<'_>) -> anyhow::Result<Vec<Problem>> {
        let on = |id: &String| only.is_empty() || only.contains(id);
        let mut problems = Vec::new();
        for r in self.forbid.iter().filter(|r| on(&r.id)) {
            r.check(paths, read, &mut problems).with_context(|| format!("rule `{}`", r.id))?;
        }
        for r in self.agree.iter().filter(|r| on(&r.id)) {
            r.check(read, &mut problems).with_context(|| format!("rule `{}`", r.id))?;
        }
        Ok(problems)
    }
}

impl Forbid {
    fn check(&self, paths: &[String], read: &mut Read<'_>, problems: &mut Vec<Problem>) -> anyhow::Result<()> {
        let files = globs(&self.files)?;
        let allow = globs(self.allow.iter().map(|a| &a.files))?;
        let pattern = Regex::new(&self.pattern)?;
        let mut used = vec![false; self.allow.len()];
        let mut looked = false;
        for path in paths.iter().filter(|p| files.is_match(p)) {
            looked = true;
            let allowed = allow.matches(path);
            for (n, line) in (1..).zip(read(path)?.lines()) {
                if !pattern.is_match(line) {
                    continue;
                }
                for &i in &allowed {
                    used[i] = true;
                }
                if allowed.is_empty() {
                    problems.push(Problem { at: format!("{path}:{n}"), id: self.id.clone(), message: self.why.clone() });
                }
            }
        }
        // A rule that looks at nothing would pass forever.
        ensure!(looked, "`files` matches no file");
        for (a, _) in self.allow.iter().zip(used).filter(|(_, used)| !used) {
            problems.push(Problem {
                at: format!("allow `{}`", a.files),
                id: self.id.clone(),
                message: format!("nothing there needs this exception any more; delete it ({})", a.why),
            });
        }
        Ok(())
    }
}

impl Agree {
    fn check(&self, read: &mut Read<'_>, problems: &mut Vec<Problem>) -> anyhow::Result<()> {
        let mut first: Option<(String, String)> = None;
        for place in &self.at {
            let pattern = Regex::new(&place.pattern)?;
            ensure!(pattern.captures_len() == 2, "`{}` needs exactly one group", place.pattern);
            let mut found = false;
            for (n, line) in (1..).zip(read(&place.file)?.lines()) {
                let Some(value) = pattern.captures(line).and_then(|c| c.get(1)) else { continue };
                found = true;
                let (value, at) = (value.as_str(), format!("{}:{n}", place.file));
                match &first {
                    None => first = Some((value.to_owned(), at)),
                    Some((want, _)) if want == value => {}
                    Some((want, from)) => problems.push(Problem {
                        at,
                        id: self.id.clone(),
                        message: format!("`{value}` here, `{want}` at {from}: {}", self.why),
                    }),
                }
            }
            ensure!(found, "`{}` matches nothing in {}", place.pattern, place.file);
        }
        Ok(())
    }
}

/// `*` stops at `/`; `**` doesn't.
fn globs<S: AsRef<str>>(patterns: impl IntoIterator<Item = S>) -> anyhow::Result<GlobSet> {
    let mut set = GlobSetBuilder::new();
    for p in patterns {
        set.add(GlobBuilder::new(p.as_ref()).literal_separator(true).build()?);
    }
    Ok(set.build()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(rules: &str, files: &[(&str, &str)]) -> anyhow::Result<Vec<String>> {
        let paths: Vec<String> = files.iter().map(|(p, _)| (*p).to_owned()).collect();
        let mut read = |path: &str| {
            let file = files.iter().find(|(p, _)| *p == path).with_context(|| format!("no {path}"))?;
            Ok(file.1.to_owned())
        };
        Ok(Rules::parse(rules)?.check(&[], &paths, &mut read)?.iter().map(ToString::to_string).collect())
    }

    const NO_SLEEP: &str = "[[forbid]]\nid = 'sleep'\nwhy = 'wait on the event'\nfiles = ['src/**/*.rs']\npattern = 'sleep\\('\n";

    #[test]
    fn forbidden_text_is_reported_where_it_is() {
        let got = check(NO_SLEEP, &[("src/a/b.rs", "fn f() {\n    sleep(1);\n}"), ("tests/x.rs", "sleep(1)")]).unwrap();
        assert_eq!(got, ["src/a/b.rs:2: [sleep] wait on the event"]);
    }

    #[test]
    fn an_exception_covers_its_files_and_goes_stale() {
        let rules = format!("{NO_SLEEP}allow = [{{ files = 'src/clock.rs', why = 'the one clock' }}]\n");
        assert_eq!(check(&rules, &[("src/clock.rs", "sleep(1)")]).unwrap(), [""; 0]);
        let got = check(&rules, &[("src/clock.rs", "fn f() {}")]).unwrap();
        assert_eq!(got, ["allow `src/clock.rs`: [sleep] nothing there needs this exception any more; delete it (the one clock)"]);
    }

    #[test]
    fn values_that_must_agree_are_compared_with_the_first() {
        let rules = "[[agree]]\nid = 'msrv'\nwhy = 'one version'\nat = [\n\
            { file = 'Cargo.toml', pattern = '^rust-version = \"(.+)\"' },\n\
            { file = 'clippy.toml', pattern = '^msrv = \"(.+)\"' },\n]\n";
        assert_eq!(check(rules, &[("Cargo.toml", "rust-version = \"1.99\""), ("clippy.toml", "msrv = \"1.99\"")]).unwrap(), [""; 0]);
        let got = check(rules, &[("Cargo.toml", "\nrust-version = \"1.99\""), ("clippy.toml", "msrv = \"1.98\"")]).unwrap();
        assert_eq!(got, ["clippy.toml:1: [msrv] `1.98` here, `1.99` at Cargo.toml:2: one version"]);
        assert!(check(rules, &[("Cargo.toml", "rust-version = \"1.99\""), ("clippy.toml", "")]).is_err(), "a value that went missing");
    }

    #[test]
    fn a_rule_that_can_check_nothing_is_an_error() {
        assert!(check(NO_SLEEP, &[("lib/a.rs", "")]).is_err(), "no file matches");
        for rules in [
            "",
            "[[forbid]]\nid = 'a'\n",
            "[[agree]]\nid = 'a'\nwhy = ''\nat = [{ file = 'a', pattern = '(.)' }]",
            &format!("{NO_SLEEP}{NO_SLEEP}"),
            &format!("{NO_SLEEP}typo = 1"),
        ] {
            assert!(Rules::parse(rules).is_err(), "{rules}");
        }
    }
}
