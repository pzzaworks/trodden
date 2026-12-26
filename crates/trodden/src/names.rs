//! What became of a name that is no longer in the code: the commit that took it
//! out shows what stands in its place.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;

use crate::git::output;
use crate::miss::{is_tellable, tokens};

/// All the time one search may cost.
const PATIENCE: Duration = Duration::from_secs(2);
/// Commits to look into for each name, and names to follow from one to the next.
const COMMITS: usize = 5;
const STEPS: usize = 4;

static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z_$][\w$]*").expect("a valid pattern"));
/// `\b`, `\w+` and `\s*` in a search are no part of a name.
static ESCAPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\[A-Za-z<>]").expect("a valid pattern"));

#[derive(Debug, PartialEq, Eq)]
pub enum Fate {
    /// Called `now` today, for example in `file`.
    Renamed { old: String, now: String, file: String },
    /// Taken out by a commit, with nothing in its place.
    Removed { old: String, commit: String, day: String },
}

/// Files that speak about code. A name in a changelog is not in the code.
const PROSE: &[&str] = &[".", ":(exclude)*.md", ":(exclude)*.mdx", ":(exclude)*.txt", ":(exclude)*.json", ":(exclude)*.lock", ":(exclude)*.svg", ":(exclude)*.csv", ":(exclude)*.snap", ":(exclude)*.map"];

/// The names a search asks for that only code would have: `getUser`,
/// `max_tries`, `Walker`. Plain words are in too many places to say anything.
fn asked(pattern: &str) -> Vec<String> {
    let bare = ESCAPE.replace_all(pattern, " ");
    let telling = |word: &str| word.len() > 3 && (word.trim_matches('_').contains('_') || (word.contains(char::is_uppercase) && word.contains(char::is_lowercase)));
    let mut out: Vec<String> = Vec::new();
    for word in WORD.find_iter(&bare).map(|word| word.as_str()).filter(|word| telling(word)) {
        if !out.iter().any(|known| known == word) {
            out.push(word.to_owned());
        }
    }
    // More of them are a sweep over the code, not a question about one name.
    if out.len() > 3 { Vec::new() } else { out }
}

/// What became of the names in a search that found nothing in `repo`.
pub fn fates(repo: &Path, pattern: &str) -> Vec<Fate> {
    if !repo.join(".git").exists() {
        return Vec::new();
    }
    let end = Instant::now() + PATIENCE;
    // Git puts a name with a line break in quotes.
    let tellable = |fate: &Fate| !matches!(fate, Fate::Renamed { file, .. } if file.starts_with('"') || !is_tellable(file));
    asked(pattern).into_iter().filter_map(|old| fate(repo, old, end)).filter(tellable).collect()
}

fn fate(repo: &Path, old: String, end: Instant) -> Option<Fate> {
    // The search may have looked in one folder only.
    if place(repo, &old, end)?.is_some() {
        return None;
    }
    let mut name = old.clone();
    let mut removed = None;
    for _ in 0..STEPS {
        let Some((commit, day, now)) = last(repo, &name, end) else { break };
        removed.get_or_insert((commit, day));
        let Some(now) = now else { break };
        name = now;
        if name == old {
            return None;
        }
        if let Some(file) = place(repo, &name, end)? {
            return Some(Fate::Renamed { old, now: name, file });
        }
    }
    let (commit, day) = removed?;
    Some(Fate::Removed { old, commit, day })
}

/// A file that has the name today, the one that declares it first. The outer
/// `None` says that there was no time to look.
fn place(repo: &Path, name: &str, end: Instant) -> Option<Option<String>> {
    let found = output(repo, &[&["grep", "-nwFI", "--untracked", "-e", name, "--"], PROSE].concat(), end).ok()?;
    if Instant::now() >= end {
        return None;
    }
    let found = String::from_utf8_lossy(&found);
    let hits = || found.lines().filter_map(|line| line.split_once(':')).filter_map(|(file, rest)| Some((file, rest.split_once(':')?.1)));
    let declares = |code: &str| {
        let before = code.split(name).next().unwrap_or_default().trim_end().trim_end_matches('*');
        ["fn", "function", "def", "func", "class", "struct", "enum", "trait", "type", "interface", "const", "static", "let", "var"].contains(&before.rsplit(char::is_whitespace).next().unwrap_or_default())
    };
    let best = hits().find(|(_, code)| declares(code)).or_else(|| hits().next());
    Some(best.map(|(file, _)| file.to_owned()))
}

/// The newest commit that took the name out, its day, and the name that took
/// its place.
fn last(repo: &Path, name: &str, end: Instant) -> Option<(String, String, Option<String>)> {
    let (count, changed) = (format!("-{COMMITS}"), format!("-S{name}"));
    let commits = output(repo, &[&["log", &count, "--format=%h %cs", &changed, "HEAD", "--"], PROSE].concat(), end).ok()?;
    for line in String::from_utf8_lossy(&commits).lines() {
        let (commit, day) = line.split_once(' ')?;
        let diff = output(repo, &[&["show", "--format=", "-U0", "-M", "--no-color", "--no-ext-diff", commit, "--"], PROSE].concat(), end).ok()?;
        if let Some(now) = successor(&String::from_utf8_lossy(&diff), name) {
            let now = now.filter(|now| alike(name, now) || is_new(repo, commit, now, end));
            return Some((commit.to_owned(), day.to_owned(), now));
        }
    }
    None
}

/// Whether two names have most of their words in common: `verifyFromJwks` and
/// `verifyWithJwks`. One word alone, such as `value`, is no name to compare.
fn alike(old: &str, now: &str) -> bool {
    let (old, now) = (tokens(old), tokens(now));
    now.len() > 1 && old.intersection(&now).count() * 2 > old.len().max(now.len())
}

/// Whether a commit brought this name. One that was in the code before did
/// something else, so a line that uses it now was rewritten, not renamed.
fn is_new(repo: &Path, commit: &str, now: &str, end: Instant) -> bool {
    let before = format!("{commit}^");
    let found = output(repo, &[&["grep", "-lwFI", "-e", now, &before, "--"], PROSE].concat(), end);
    found.is_ok_and(|found| found.is_empty()) && Instant::now() < end
}

/// The word that stands where `name` stood, in a diff without context: lines
/// that changed in nothing else, when most of them agree on it. The outer
/// `None` says that the diff did not take the name out.
fn successor(diff: &str, name: &str) -> Option<Option<String>> {
    let has = |line: &str| WORD.find_iter(line).any(|word| word.as_str() == name);
    let (mut lost, mut kept) = (0, 0);
    let mut votes: BTreeMap<&str, usize> = BTreeMap::new();
    for file in diff.split("\ndiff --git ") {
        // What comes before the first hunk names the files.
        for hunk in file.split("\n@@ ").skip(1) {
            let side = |mark: char| hunk.lines().skip(1).filter_map(move |line| line.strip_prefix(mark));
            kept += side('+').filter(|line| has(line)).count();
            for old in side('-').filter(|line| has(line)) {
                lost += 1;
                if let Some(now) = side('+').find_map(|new| swapped(old, new, name)) {
                    *votes.entry(now).or_default() += 1;
                }
            }
        }
    }
    if lost <= kept {
        return None;
    }
    let all: usize = votes.values().sum();
    Some(votes.into_iter().max_by_key(|(_, count)| *count).filter(|(_, count)| count * 2 > all).map(|(now, _)| now.to_owned()))
}

/// The word in `new` where `old` has `name`, when the lines are alike otherwise.
fn swapped<'a>(old: &str, new: &'a str, name: &str) -> Option<&'a str> {
    static PART: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\w$]+|[^\w\s]").expect("a valid pattern"));
    let (mut old, mut new) = (PART.find_iter(old), PART.find_iter(new));
    let mut now = None;
    loop {
        match (old.next().map(|part| part.as_str()), new.next().map(|part| part.as_str())) {
            (None, None) => return now,
            (Some(before), Some(after)) if before == name && after != name && WORD.is_match(after) && now.is_none_or(|now| now == after) => now = Some(after),
            (Some(before), Some(after)) if before == after && before != name => {}
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(repo: &Path, args: &[&str]) {
        let status = std::process::Command::new("git").arg("-C").arg(repo).args(["-c", "user.name=dev", "-c", "user.email=dev@example.com", "-c", "commit.gpgsign=false"]).args(args).env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
        assert!(status.status.success(), "{}", String::from_utf8_lossy(&status.stderr));
    }

    fn history(steps: &[&[(&str, &str)]]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q"]);
        for files in steps {
            for (path, text) in *files {
                std::fs::write(dir.path().join(path), text).unwrap();
            }
            git(dir.path(), &["add", "-A"]);
            git(dir.path(), &["commit", "-qm", "x"]);
        }
        dir
    }

    #[test]
    fn a_renamed_function_is_followed_to_its_name_today() {
        let dir = history(&[
            &[("user.ts", "export function getUser(id: string) {\n  return id;\n}\n"), ("a.ts", "import { getUser } from './user';\nconst me = getUser('a');\n")],
            &[("user.ts", "export function loadUser(id: string) {\n  return id;\n}\n"), ("a.ts", "import { loadUser } from './user';\nconst me = loadUser('a');\n")],
            &[("user.ts", "export function fetchUser(id: string) {\n  return id;\n}\n"), ("a.ts", "import { fetchUser } from './user';\nconst me = fetchUser('a');\n"), ("NEWS.md", "getUser is fetchUser now\n")],
        ]);
        let found = Fate::Renamed { old: "getUser".into(), now: "fetchUser".into(), file: "user.ts".into() };
        assert_eq!(fates(dir.path(), r"function getUser\("), [found]);
        assert!(fates(dir.path(), "fetchUser").is_empty(), "it is there, the search looked elsewhere");
        assert!(fates(dir.path(), "neverThere").is_empty());
    }

    #[test]
    fn a_line_that_was_rewritten_names_no_successor() {
        let before = [("url.ts", "export const stripPrefix = (path: string) => path.slice(1);\nexport const tryDecode = decodeURI;\n"), ("a.ts", "import { stripPrefix } from './url';\nconst old = tryDecode(b);\n")];
        let after = [("url.ts", "export const tryDecode = decodeURI;\n"), ("a.ts", "import { tryDecode } from './url';\nconst old = tryDecode(b);\n")];
        assert!(matches!(&fates(history(&[&before, &after]).path(), "stripPrefix")[..], [Fate::Removed { .. }]), "the other name was there before");
        let both = [("jwt.ts", "export const verifyFromKeys = 1;\nexport const verifyWithKeys = 2;\nrun(verifyFromKeys);\n")];
        let one = [("jwt.ts", "export const verifyWithKeys = 2;\nrun(verifyWithKeys);\n")];
        assert!(matches!(&fates(history(&[&both, &one]).path(), "verifyFromKeys")[..], [Fate::Renamed { now, .. }] if now == "verifyWithKeys"), "two that were nearly the same became one");
        assert!(!alike("deserializedData", "data") && !alike("errorToThrow", "httpError"));
    }

    #[test]
    fn a_file_is_named_as_people_write_it() {
        let dir = history(&[&[("größe.ts", "const oldSize = 1;\n")], &[("größe.ts", "const newSize = 1;\n")]]);
        assert!(matches!(&fates(dir.path(), "oldSize")[..], [Fate::Renamed { file, .. }] if file == "größe.ts"));
    }

    #[test]
    fn a_name_that_was_taken_out_is_not_searched_for_again() {
        let dir = history(&[&[("a.ts", "const oldFlag = 1;\nrun(oldFlag);\n")], &[("a.ts", "run();\n")]]);
        assert!(matches!(&fates(dir.path(), "oldFlag")[..], [Fate::Removed { old, day, .. }] if old == "oldFlag" && day.len() == 10));
    }

    #[test]
    fn only_lines_alike_but_for_the_name_say_what_it_became() {
        assert_eq!(swapped("  getUser(id, getUser);", "  fetchUser(id, fetchUser);", "getUser"), Some("fetchUser"));
        assert_eq!(swapped("getUser(id);", "fetchUser(id, 2);", "getUser"), None);
        assert_eq!(swapped("const getUser = 1;", "const 2 = 1;", "getUser"), None);
        let moved = "diff --git a/a.ts b/b.ts\n--- a/a.ts\n+++ b/b.ts\n@@ -1 +0,0 @@\n-getUser();\n@@ -0,0 +4 @@\n+getUser();\n";
        assert_eq!(successor(moved, "getUser"), None);
    }

    #[test]
    fn only_names_are_looked_up() {
        assert_eq!(asked(r"\bgetUser\b|MAX_TRIES"), ["getUser", "MAX_TRIES"]);
        assert!(asked("export default function retry").is_empty() && asked("oneName|twoName|threeName|fourName").is_empty());
    }
}
