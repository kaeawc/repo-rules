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
    #[serde(default)]
    limit: Vec<Limit>,
    #[serde(default)]
    ratchet: Vec<Ratchet>,
}

/// Text that must not appear, outside the listed exceptions.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Forbid {
    id: String,
    why: String,
    files: Vec<String>,
    pattern: String,
    /// A line that also matches this is fine.
    unless: Option<String>,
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

/// A size, in bytes on disk, no matching file may go over.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Limit {
    id: String,
    why: String,
    files: Vec<String>,
    max_bytes: u64,
}

/// A number that may only move one way since the base commit.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ratchet {
    id: String,
    why: String,
    file: String,
    /// The one group is the number.
    pattern: String,
    may: Way,
    #[serde(default)]
    allow: Vec<Move>,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Way {
    Rise,
    Fall,
}

/// One move, from exactly this number to exactly that one, that is let through.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Move {
    from: f64,
    to: f64,
    why: String,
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
/// A file's size on disk. The text `Read` gives can differ: bytes that aren't UTF-8 are replaced.
type Size<'a> = dyn FnMut(&str) -> anyhow::Result<u64> + 'a;

/// The commit to compare with. The reader gives `None` for a file that isn't there.
pub(crate) struct Base<'a> {
    /// As the user named it, for messages.
    pub(crate) rev: &'a str,
    pub(crate) read: &'a mut (dyn FnMut(&str) -> anyhow::Result<Option<String>> + 'a),
}

/// What a check found. Notes aren't problems: they say what was not compared.
#[derive(Default)]
pub(crate) struct Checked {
    pub(crate) problems: Vec<Problem>,
    pub(crate) notes: Vec<String>,
}

/// The base, or the error every rule that compares with it gives when there is none.
fn need<'a, 'b>(base: &'a mut Option<Base<'b>>) -> anyhow::Result<&'a mut Base<'b>> {
    base.as_mut().context("needs `--base <rev>`, the commit to compare with")
}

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
        let agree = self.agree.iter().map(|r| (r.id.as_str(), r.why.as_str()));
        let limit = self.limit.iter().map(|r| (r.id.as_str(), r.why.as_str()));
        let ratchet = self.ratchet.iter().map(|r| (r.id.as_str(), r.why.as_str()));
        forbid.chain(agree).chain(limit).chain(ratchet)
    }

    /// Checks the rules named in `only` (all of them if empty).
    pub(crate) fn check(
        &self,
        only: &[String],
        paths: &[String],
        read: &mut Read<'_>,
        size: &mut Size<'_>,
        mut base: Option<Base<'_>>,
    ) -> anyhow::Result<Checked> {
        let on = |id: &String| only.is_empty() || only.contains(id);
        let mut out = Checked::default();
        for r in self.forbid.iter().filter(|r| on(&r.id)) {
            r.check(paths, read, &mut out).with_context(|| format!("rule `{}`", r.id))?;
        }
        for r in self.agree.iter().filter(|r| on(&r.id)) {
            r.check(read, &mut out.problems).with_context(|| format!("rule `{}`", r.id))?;
        }
        for r in self.limit.iter().filter(|r| on(&r.id)) {
            r.check(paths, size, &mut out.problems).with_context(|| format!("rule `{}`", r.id))?;
        }
        for r in self.ratchet.iter().filter(|r| on(&r.id)) {
            let base = need(&mut base).with_context(|| format!("rule `{}`", r.id))?;
            // The base is read from git, so the file must be one git lists: not ignored, not a symlink.
            ensure!(
                paths.contains(&r.file),
                "rule `{}`: {} is not a file git tracks or would add (symlinks and ignored files don't count)",
                r.id,
                r.file
            );
            r.check(read, base, &mut out).with_context(|| format!("rule `{}`", r.id))?;
        }
        Ok(out)
    }
}

impl Forbid {
    fn check(&self, paths: &[String], read: &mut Read<'_>, out: &mut Checked) -> anyhow::Result<()> {
        let files = globs(&self.files)?;
        let allow = globs(self.allow.iter().map(|a| &a.files))?;
        let pattern = Regex::new(&self.pattern)?;
        let unless = self.unless.as_deref().map(Regex::new).transpose()?;
        // An empty pattern, say: it would excuse every line.
        ensure!(!unless.as_ref().is_some_and(|u| u.is_match("")), "`unless` matches an empty line");
        let mut found = false;
        let mut used = vec![false; self.allow.len()];
        let mut looked = false;
        for path in paths.iter().filter(|p| files.is_match(p)) {
            looked = true;
            let allowed = allow.matches(path);
            for (n, line) in (1..).zip(read(path)?.lines()) {
                if !pattern.is_match(line) {
                    continue;
                }
                found = true;
                if unless.as_ref().is_some_and(|u| u.is_match(line)) {
                    continue;
                }
                for &i in &allowed {
                    used[i] = true;
                }
                if allowed.is_empty() {
                    out.problems.push(Problem { at: format!("{path}:{n}"), id: self.id.clone(), message: self.why.clone() });
                }
            }
        }
        // A rule that looks at nothing would pass forever.
        ensure!(looked, "`files` matches no file");
        // With `unless`, lines that match are expected, so none at all is worth saying.
        if unless.is_some() && !found {
            out.notes.push(format!("[{}] `{}` matches nothing, so `unless` was not needed", self.id, self.pattern));
        }
        for (a, _) in self.allow.iter().zip(used).filter(|(_, used)| !used) {
            out.problems.push(Problem {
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
            let pattern = one_group(&place.pattern)?;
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

impl Limit {
    fn check(&self, paths: &[String], size: &mut Size<'_>, problems: &mut Vec<Problem>) -> anyhow::Result<()> {
        let files = globs(&self.files)?;
        let mut used = vec![false; self.files.len()];
        for path in paths {
            let matched = files.matches(path);
            if matched.is_empty() {
                continue;
            }
            for i in matched {
                used[i] = true;
            }
            let size = size(path)?;
            if size > self.max_bytes {
                problems.push(Problem {
                    at: path.clone(),
                    id: self.id.clone(),
                    message: format!("{size} bytes, {} over the limit of {}: {}", size - self.max_bytes, self.max_bytes, self.why),
                });
            }
        }
        // Files are usually named one by one here, so each name must still be a file.
        ensure!(!used.is_empty(), "`files` is empty");
        if let Some((gone, _)) = self.files.iter().zip(used).find(|(_, used)| !used) {
            bail!("`{gone}` in `files` matches no file");
        }
        Ok(())
    }
}

impl Ratchet {
    fn check(&self, read: &mut Read<'_>, base: &mut Base<'_>, out: &mut Checked) -> anyhow::Result<()> {
        let pattern = one_group(&self.pattern)?;
        let file = &self.file;
        let (line, now_text, now) =
            number(&pattern, file, &read(file)?)?.with_context(|| format!("`{}` matches nothing in {file}", self.pattern))?;
        match (base.read)(file)? {
            None => out.notes.push(format!("[{}] {file} is new, nothing was compared", self.id)),
            Some(text) => match number(&pattern, file, &text)? {
                None => out.notes.push(format!("[{}] the number is new in {file}, nothing was compared", self.id)),
                Some((_, was_text, was)) => {
                    let wrong = match self.may {
                        Way::Rise => now < was,
                        Way::Fall => now > was,
                    };
                    if wrong && !self.allow.iter().any(|a| same(a.from, was) && same(a.to, now)) {
                        out.problems.push(Problem {
                            at: format!("{file}:{line}"),
                            id: self.id.clone(),
                            message: format!("`{now_text}` here, `{was_text}` at {}: {}", base.rev, self.why),
                        });
                    }
                }
            },
        }
        for a in self.allow.iter().filter(|a| !same(a.to, now)) {
            out.problems.push(Problem {
                at: format!("allow `{}` to `{}`", a.from, a.to),
                id: self.id.clone(),
                message: format!("the number is not `{}` any more; delete it ({})", a.to, a.why),
            });
        }
        Ok(())
    }
}

/// The one number the pattern finds in `text`, with its line and as written; none if it finds nothing.
/// Several matches are an error, even on one line.
fn number(pattern: &Regex, file: &str, text: &str) -> anyhow::Result<Option<(usize, String, f64)>> {
    let mut found = Vec::new();
    for (n, line) in (1..).zip(text.lines()) {
        for value in pattern.captures_iter(line).filter_map(|c| c.get(1)) {
            let number = value.as_str().parse::<f64>().ok().filter(|n| n.is_finite());
            found.push((
                n,
                value.as_str().to_owned(),
                number.with_context(|| format!("`{}` at {file}:{n} isn't a finite number", value.as_str()))?,
            ));
        }
    }
    ensure!(found.len() < 2, "`{}` matches {} times in {file}, not once", pattern.as_str(), found.len());
    Ok(found.pop())
}

fn same(a: f64, b: f64) -> bool {
    a.total_cmp(&b).is_eq()
}

fn one_group(pattern: &str) -> anyhow::Result<Regex> {
    let regex = Regex::new(pattern)?;
    ensure!(regex.captures_len() == 2, "`{pattern}` needs exactly one group");
    Ok(regex)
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

    fn run(rules: &str, files: &[(&str, &str)], base: Option<&[(&str, &str)]>) -> anyhow::Result<Checked> {
        let paths: Vec<String> = files.iter().map(|(p, _)| (*p).to_owned()).collect();
        let mut read = |path: &str| {
            let file = files.iter().find(|(p, _)| *p == path).with_context(|| format!("no {path}"))?;
            Ok(file.1.to_owned())
        };
        let mut at_base = |path: &str| Ok(base.and_then(|b| b.iter().find(|(p, _)| *p == path)).map(|f| f.1.to_owned()));
        let base = base.map(|_| Base { rev: "abc123", read: &mut at_base });
        let mut size = |path: &str| Ok(files.iter().find(|(p, _)| *p == path).with_context(|| format!("no {path}"))?.1.len() as u64);
        Rules::parse(rules)?.check(&[], &paths, &mut read, &mut size, base)
    }

    fn check(rules: &str, files: &[(&str, &str)]) -> anyhow::Result<Vec<String>> {
        Ok(run(rules, files, None)?.problems.iter().map(ToString::to_string).collect())
    }

    /// Problems and notes of one ratchet, comparing the file `f` now and at the base.
    fn ratchet(extra: &str, now: &str, base: Option<&[(&str, &str)]>) -> anyhow::Result<(Vec<String>, usize)> {
        let rules = format!("[[ratchet]]\nid = 'cov'\nwhy = 'only up'\nfile = 'f'\npattern = '^target: (.+)%'\nmay = 'rise'\n{extra}");
        let got = run(&rules, &[("f", now)], base)?;
        Ok((got.problems.iter().map(ToString::to_string).collect(), got.notes.len()))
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
    fn a_line_can_excuse_itself() {
        let rules = "[[forbid]]\nid = 'pin'\nwhy = 'pin it'\nfiles = ['*.toml']\npattern = 'path = '\nunless = 'version = \"='\n";
        let pinned = "a = { path = 'a', version = \"=1\" }";
        assert_eq!(check(rules, &[("a.toml", pinned)]).unwrap(), [""; 0]);
        let got = check(rules, &[("a.toml", pinned), ("b.toml", "version = \"=1\"\nb = { path = 'b' }")]).unwrap();
        assert_eq!(got, ["b.toml:2: [pin] pin it"], "the exception must be on the same line");
        let got = run(rules, &[("a.toml", "version = \"=1\"")], None).unwrap();
        assert_eq!((got.problems.len(), got.notes.len()), (0, 1), "nothing to excuse holds, and says so");
        assert_eq!(run(rules, &[("a.toml", pinned)], None).unwrap().notes.len(), 0);
        // A line that excuses itself doesn't need an `allow` entry as well.
        let both = format!("{rules}allow = [{{ files = 'a.toml', why = 'old' }}]\n");
        assert_eq!(check(&both, &[("a.toml", pinned)]).unwrap().len(), 1);
        for bad in ["(", "", "x*"] {
            assert!(check(&rules.replace("version = \"=", bad), &[("a.toml", pinned)]).is_err(), "{bad:?}");
        }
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
    fn a_file_over_its_limit_is_reported_with_how_far() {
        let rules = "[[limit]]\nid = 'size'\nwhy = 'read on every turn'\nfiles = ['**/AGENTS.md']\nmax_bytes = 4\n";
        assert_eq!(check(rules, &[("AGENTS.md", "abcd"), ("README.md", "abcdefgh")]).unwrap(), [""; 0], "at the limit");
        let got = check(rules, &[("AGENTS.md", "abcd"), ("web/AGENTS.md", "ab\nc\u{e9}d")]).unwrap();
        assert_eq!(got, ["web/AGENTS.md: [size] 7 bytes, 3 over the limit of 4: read on every turn"]);
        assert!(check(rules, &[("README.md", "")]).is_err(), "no file matches");
        let two = rules.replace("['**/AGENTS.md']", "['**/AGENTS.md', 'GONE.md']");
        let err = check(&two, &[("AGENTS.md", "")]).unwrap_err();
        assert_eq!(format!("{err:#}"), "rule `size`: `GONE.md` in `files` matches no file");
        assert!(check(&rules.replace("'**/AGENTS.md'", ""), &[("AGENTS.md", "")]).is_err(), "no files named");
        assert!(Rules::parse(&rules.replace("= 4", "= -1")).is_err());
    }

    #[test]
    fn a_number_may_only_move_one_way() {
        let was: Option<&[(&str, &str)]> = Some(&[("f", "x\ntarget: 80%")]);
        assert_eq!(ratchet("", "target: 80%", was).unwrap(), (vec![], 0), "unchanged");
        assert_eq!(ratchet("", "\n\ntarget: 81.5%", was).unwrap(), (vec![], 0), "the right way");
        let got = ratchet("", "\n\ntarget: 78%", was).unwrap();
        assert_eq!(got.0, ["f:3: [cov] `78` here, `80` at abc123: only up"]);
        let fall = "[[ratchet]]\nid = 'size'\nwhy = 'only down'\nfile = 'f'\npattern = '^target: (.+)%'\nmay = 'fall'\n";
        assert_eq!(run(fall, &[("f", "target: 81%")], Some(&[("f", "target: 80%")])).unwrap().problems.len(), 1);
        assert_eq!(run(fall, &[("f", "target: 79%")], Some(&[("f", "target: 80%")])).unwrap().problems.len(), 0);
    }

    #[test]
    fn an_exception_is_one_exact_move_and_goes_stale() {
        let was: Option<&[(&str, &str)]> = Some(&[("f", "target: 80%")]);
        let allow = "allow = [{ from = 80, to = 78.0, why = 'generated code' }]\n";
        assert_eq!(ratchet(allow, "target: 78%", was).unwrap(), (vec![], 0));
        let got = ratchet(allow, "target: 77%", was).unwrap();
        assert_eq!(got.0.len(), 2, "another move is not excused, and the entry is out of date: {got:?}");
        assert!(got.0[0].starts_with("f:1: [cov] `77` here"));
        assert_eq!(got.0[1], "allow `80` to `78`: [cov] the number is not `78` any more; delete it (generated code)");
        let got = ratchet(allow, "target: 79%", Some(&[("f", "target: 81%")])).unwrap();
        assert_eq!(got.0.len(), 2, "from must match too");
        assert_eq!(ratchet(allow, "target: 90%", was).unwrap().0.len(), 1, "stale after it rose");
    }

    #[test]
    fn nothing_to_compare_with_holds_but_says_so() {
        assert_eq!(ratchet("", "target: 1%", Some(&[])).unwrap(), (vec![], 1), "no file at the base");
        assert_eq!(ratchet("", "target: 1%", Some(&[("f", "nothing")])).unwrap(), (vec![], 1), "no number at the base");
    }

    #[test]
    fn several_matches_are_an_error_even_on_one_line() {
        let was: Option<&[(&str, &str)]> = Some(&[("f", "target: 80%")]);
        assert!(ratchet("", "target: 80%", was).is_ok());
        let both = "[[ratchet]]\nid = 'a'\nwhy = ''\nfile = 'f'\npattern = '(\\d+)%'\nmay = 'rise'\n";
        assert!(run(both, &[("f", "80% 90%")], Some(&[("f", "80%")])).is_err(), "two now, on one line");
        assert!(run(both, &[("f", "80%")], Some(&[("f", "80% 90%")])).is_err(), "two at the base, on one line");
    }

    #[test]
    fn a_ratchet_file_must_be_one_git_tracks() {
        let rules = Rules::parse("[[ratchet]]\nid = 'a'\nwhy = ''\nfile = 'f'\npattern = '(\\d+)%'\nmay = 'rise'\n").unwrap();
        let mut read = |_: &str| Ok("80%".to_owned());
        let mut at_base = |_: &str| Ok(None);
        let base = Some(Base { rev: "abc123", read: &mut at_base });
        let err = rules.check(&[], &[], &mut read, &mut |_| Ok(0), base).err().expect("an error");
        assert!(format!("{err:#}").contains("symlinks"), "{err:#}");
    }

    #[test]
    fn a_ratchet_that_cannot_compare_is_an_error() {
        let was: Option<&[(&str, &str)]> = Some(&[("f", "target: 80%")]);
        assert!(ratchet("", "target: 80%", None).is_err(), "no base");
        assert!(ratchet("", "nothing", was).is_err(), "missing now");
        assert!(ratchet("", "target: 80%\ntarget: 81%", was).is_err(), "two now");
        assert!(ratchet("", "target: 80%", Some(&[("f", "target: 1%\ntarget: 2%")])).is_err(), "two at the base");
        for bad in ["target: NaN%", "target: inf%", "target: high%"] {
            assert!(ratchet("", bad, was).is_err(), "{bad} now");
            assert!(ratchet("", "target: 80%", Some(&[("f", bad)])).is_err(), "{bad} at the base");
        }
        let ids = "[[ratchet]]\nid = 'a'\nwhy = ''\nfile = 'f'\npattern = '(.)'\nmay = 'rise'\n";
        assert!(Rules::parse(&format!("{ids}{ids}")).is_err(), "ids are unique across the kinds");
        assert!(Rules::parse(&ids.replace("rise", "stay")).is_err());
        assert!(run(&ids.replace("(.)", "."), &[("f", "1")], Some(&[])).is_err(), "no group");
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
