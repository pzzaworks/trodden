//! A map of a project: the files that sessions needed most, with the names in
//! each and the lines they are on.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Write;
use std::path::Path;
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use agent_sessions::seek::{heard, stems};
use agent_sessions::words::{cut, line, typed};
use rayon::prelude::*;
use regex::Regex;

use crate::errand::{is_chore, is_place};
use crate::git::{collect, command};
use crate::miss::is_tellable;
use crate::repo::Repo;
use crate::trail::{self, Trail, named, telling};

/// With fewer files than this a look around is as short as a map.
const FEW: usize = 3;
/// The names of one file may not push out all the others.
const NAMES: usize = 1_100;
/// A larger file was made by a tool.
const LARGE: u64 = 1_000_000;

/// From so many thousand characters on, the size of a file is told.
const SIZED: usize = 5;

/// The first rows of the map are read. Those further down need a reminder when a request is about them.
const SEEN: usize = 10;
/// So many files go with a request, and so many are looked into for it.
const FITTING: usize = 6;
const LOOKED: usize = 300;
/// A file fits when some words of the request lead to it, or a single one that is rarer.
const FITS: f64 = 2.2;
const ALONE: f64 = 2.9;
/// Beside one that fits well, one that fits half as well is only noise.
const BESIDE: f64 = 0.5;
/// In a small project every word is rare. It is weighed as if it had this many files.
const YOUNG: usize = 30;

/// How a language starts something that has a name.
fn names(extension: &str) -> Option<&'static Regex> {
    macro_rules! pattern {
        ($text:expr) => {{
            static PATTERN: LazyLock<Regex> = LazyLock::new(|| Regex::new($text).expect("a valid pattern"));
            Some(&*PATTERN)
        }};
    }
    match extension {
        "rs" => pattern!(r"^(?:pub(?:\([^)]*\))? )?(?:async |unsafe |const )*(?:fn|struct|enum|trait|const|static|type|macro_rules!) (\w+)"),
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" | "vue" | "svelte" => pattern!(r"^(?:export )?(?:default )?(?:declare )?(?:abstract )?(?:async )?(?:function\*?|class|interface|type|enum) (\w+)|^export (?:const|let) (\w+)"),
        "py" => pattern!(r"^(?:async )?(?:def|class) (\w+)"),
        "go" => pattern!(r"^(?:func (?:\([^)]*\) )?|type )(\w+)"),
        "rb" | "php" | "java" | "kt" | "swift" | "cs" | "scala" | "dart" => {
            pattern!(r"^\s{0,4}(?:(?:public|private|protected|internal|static|final|open|override|abstract|sealed|data|async|suspend|export) )*(?:class|interface|enum|struct|protocol|record|object|trait|extension|fun|func|function|def|module) (?:self\.)?(\w+)")
        }
        "ex" | "exs" => pattern!(r"^\s*(?:defmodule|defp?|defmacro) ([\w.]+)"),
        "md" | "mdx" | "toml" | "json" | "yml" | "yaml" | "sh" | "sql" | "css" | "scss" | "html" | "c" | "h" | "cc" | "cpp" | "hpp" | "zig" | "lua" | "nix" | "tf" | "proto" | "graphql" | "prisma" | "astro" => pattern!(r"^\x00()"),
        _ => None,
    }
}

/// What a file says about itself in its first lines.
fn about(text: &str) -> Option<String> {
    const STARTS: [&str; 7] = ["//!", "///", "/**", "//", "\"\"\"", "# ", "*"];
    let mut lines = text.lines().map(str::trim).skip_while(|line| line.is_empty() || line.starts_with("#!"));
    let own = |line: &str| STARTS.iter().find_map(|start| line.strip_prefix(start)).map(str::to_owned);
    let mut said = own(lines.next()?)?;
    // A sentence may go on over the next lines.
    for more in lines.take(3).map_while(own) {
        if said.trim_end().ends_with(['.', '/', '"']) || more.trim().is_empty() {
            break;
        }
        said = format!("{said} {}", more.trim());
    }
    let said = said.split_once(". ").map_or(said.as_str(), |(first, _)| first);
    let said = line(said.trim_end().trim_end_matches("*/").trim_end_matches("\"\"\""));
    let told = said.contains(' ') && !said.to_lowercase().contains("copyright") && !said.contains("SPDX") && !said.contains("eslint") && !said.contains("@ts-");
    told.then(|| cut(&said, 140))
}

/// How long a session may wait for git as it starts.
const PATIENCE: Duration = Duration::from_secs(1);

/// Those of the files that git ignores. A tracked file never is.
fn ignored(repo: &Path, files: &[&str]) -> HashSet<String> {
    let asked = || {
        let mut git = command(repo, &["check-ignore", "-z", "--stdin"]).stdin(Stdio::piped()).spawn().ok()?;
        let mut input = git.stdin.take()?;
        let list = files.join("\0");
        // Git answers while it reads, so a long list is written beside it.
        let writer = std::thread::spawn(move || input.write_all(list.as_bytes()));
        let out = collect(&mut git, Instant::now() + PATIENCE).ok()?;
        writer.join().ok()?.ok()?;
        Some(String::from_utf8_lossy(&out).split('\0').filter(|file| !file.is_empty()).map(str::to_owned).collect())
    };
    asked().unwrap_or_default()
}

/// Whether a tool made the file, by its name or by what it says at its top.
fn is_made(file: &str, text: &str) -> bool {
    const MARKS: [&str; 5] = ["@generated", "do not edit", "auto-generated", "autogenerated", "automatically generated"];
    let name = file.rsplit('/').next().unwrap_or(file);
    let top = text.lines().take(5).map(|line| cut(line, 300).to_lowercase()).collect::<Vec<_>>().join("\n");
    name.contains(".min.") || name.contains("-lock.") || MARKS.iter().any(|mark| top.contains(mark))
}

/// What the map says about a file.
struct Sketch {
    lines: usize,
    size: usize,
    about: Option<String>,
    names: Vec<(String, usize)>,
}

fn sketch(repo: &Path, file: &str) -> Option<Sketch> {
    let path = repo.join(file);
    let names = names(path.extension()?.to_str()?)?;
    if path.metadata().ok()?.len() > LARGE {
        return None;
    }
    let text = std::fs::read_to_string(&path).ok()?;
    if is_made(file, &text) {
        return None;
    }
    let mut found = Vec::new();
    for (at, line) in text.lines().enumerate() {
        // What follows in a Rust file are its tests.
        if line == "#[cfg(test)]" {
            break;
        }
        let Some(name) = names.captures(line).and_then(|found| found.iter().skip(1).flatten().next()) else { continue };
        found.push((name.as_str().to_owned(), at + 1));
    }
    Some(Sketch { lines: text.lines().count(), size: text.chars().count() / 1000, about: about(&text), names: found })
}

fn row(repo: &Path, file: &str) -> Option<String> {
    let sketch = sketch(repo, file)?;
    let mut found = String::new();
    for (name, at) in &sketch.names {
        if found.len() > NAMES {
            found.push_str(" […]");
            break;
        }
        found.push_str(&format!(" {name}:{at}"));
    }
    let about = sketch.about.map(|about| format!(" {about}")).unwrap_or_default();
    let found = if found.is_empty() { found } else { format!("\n {found}") };
    // Only a file that fills much of an answer needs its size told.
    let size = if sketch.size >= SIZED { format!(", {}k", sketch.size) } else { String::new() };
    Some(format!("{file} ({}{size}){about}{found}", sketch.lines))
}

/// The files that sessions needed, most first.
fn worn(trail: &Trail) -> Vec<&str> {
    let mut worn: Vec<(&str, usize)> = trail.worn().into_iter().filter(|(file, _)| is_tellable(file)).collect();
    worn.sort_by_key(|(file, count)| (std::cmp::Reverse(*count), *file));
    worn.into_iter().map(|(file, _)| file).collect()
}

/// The map, in at most `room` characters.
pub fn draw(repo: &Repo, trail: &Trail, room: usize) -> Option<String> {
    const HEAD: &str = "Map of this project, the files that earlier sessions needed most first. Each name is followed by its line, as the files are now, so go straight to the place instead of searching for it first. In brackets are the lines of a file and, when it is long, its characters. When one call prints more than 30k characters, most of them are not shown and have to be read again, so add the sizes up first and read long files by line range.";
    let mut worn = worn(trail);
    let ignored = ignored(repo, &worn);
    worn.retain(|file| !ignored.contains(*file));
    let mut left = room.checked_sub(HEAD.len())?;
    let mut rows = Vec::new();
    // Where case does not count, one file may have been opened under two names.
    let mut known = HashSet::new();
    for file in worn {
        if !known.insert(file.to_lowercase()) {
            continue;
        }
        let Some(row) = row(repo, file) else { continue };
        let size = row.chars().count() + 1;
        if size <= left {
            left -= size;
            rows.push(row);
        }
        if left < 60 {
            break;
        }
    }
    (rows.len() >= FEW).then(|| format!("{HEAD}\n{}", rows.join("\n")))
}

/// How well a file fits the words of a request, by its own name, by its folders or by what is in it.
struct Leaf<'a> {
    file: &'a str,
    sketch: Sketch,
    own: BTreeSet<String>,
    around: BTreeSet<String>,
    inside: BTreeSet<String>,
}

impl<'a> Leaf<'a> {
    fn of(repo: &Path, file: &'a str) -> Option<Self> {
        let sketch = sketch(repo, file)?;
        let (folders, name) = file.rsplit_once('/').unwrap_or(("", file));
        let inside = sketch.names.iter().flat_map(|(name, _)| stems(name)).chain(sketch.about.iter().flat_map(|about| stems(about))).collect();
        Some(Self { file, own: stems(name.rsplit_once('.').map_or(name, |(name, _)| name)), around: stems(folders), inside, sketch })
    }

    fn holds(&self, word: &String) -> f64 {
        if self.own.contains(word) {
            1.0
        } else if self.around.contains(word) {
            0.7
        } else if self.inside.contains(word) {
            0.5
        } else {
            0.0
        }
    }

    /// The file on one line, with the names in it that the request is about.
    fn line(&self, words: &BTreeMap<String, f64>) -> String {
        let fitting = self.sketch.names.iter().filter(|(name, _)| stems(name).iter().any(|word| words.contains_key(word)));
        let names: Vec<String> = fitting.take(4).map(|(name, at)| format!("{name}:{at}")).collect();
        let about = self.sketch.about.as_ref().map(|about| format!(" {}", cut(about, 90))).unwrap_or_default();
        let names = if names.is_empty() { String::new() } else { format!(" - {}", names.join(" ")) };
        format!("- {} ({}){about}{names}", self.file, self.sketch.lines)
    }
}

/// The files further down the map that a request is about. The first request with a subject gets them.
pub fn fitting(repo: &Repo, trail: &Trail, asked: &str, needed: &BTreeMap<&str, f64>, log: &str) -> Option<String> {
    const HEAD: &str = "Files on the map that this request may be about, as they are now:";
    let asked = line(&typed(asked));
    let words = telling(&asked);
    // `moves.rs` may be meant by a word that says nothing alone.
    let plain = |word: &String| is_chore(word) || is_place(word);
    if stems(&asked).len() < 3 || words.iter().all(plain) || heard(log, HEAD) {
        return None;
    }
    let rows = closest(repo, trail, &asked, needed, SEEN, |score, hits| score >= if hits > 1 { FITS } else { ALONE });
    (!rows.is_empty()).then(|| format!("{HEAD}\n{}", rows.join("\n")))
}

/// The files on the map that fit these words best, for an agent that asks.
pub fn find(repo: &Repo, trail: &Trail, asked: &str) -> Vec<String> {
    closest(repo, trail, asked, &trail::recall(trail, "", asked, "").needed, 0, |_, _| true)
}

/// The files that have the most to do with a text: by their names, by what is
/// in them, or because sessions with such a request needed them, as `needed`
/// has it. Those among the first `seen` of the map are left out.
fn closest(repo: &Repo, trail: &Trail, asked: &str, needed: &BTreeMap<&str, f64>, seen: usize, fits: impl Fn(f64, usize) -> bool) -> Vec<String> {
    let words = telling(asked);
    let plain = |word: &String| is_chore(word) || is_place(word);
    let mut known = HashSet::new();
    let mut worn: Vec<&str> = worn(trail).into_iter().filter(|file| known.insert(file.to_lowercase())).collect();
    let first: Vec<&str> = worn.iter().take(seen).copied().collect();
    // In a folder of several projects, one that names a project is about the files of that one.
    let owners: Vec<String> = worn.iter().map(|file| repo.owner(file)).collect();
    let (meant, names) = named(asked, &owners.iter().filter(|owner| !owner.is_empty()).map(String::as_str).collect());
    if !meant.is_empty() {
        let mut owner = owners.iter();
        worn.retain(|_| owner.next().is_some_and(|owner| meant.contains(owner.as_str())));
    }
    let leaves: Vec<Leaf> = worn[..worn.len().min(LOOKED)].par_iter().filter_map(|file| Leaf::of(repo, file)).collect();
    let all = leaves.len().max(YOUNG) as f64;
    let worth = |word: &String| {
        let count = leaves.iter().filter(|leaf| leaf.holds(word) > 0.0).count();
        if count == 0 { 0.0 } else { (all / count as f64).ln() * if plain(word) { 0.5 } else { 1.0 } }
    };
    let words: BTreeMap<String, f64> = words.into_iter().filter(|word| !names.contains(word)).map(|word| (worth(&word), word)).filter(|(worth, _)| *worth > 0.0).map(|(worth, word)| (word, worth)).collect();
    let score = |leaf: &Leaf| {
        let hits: Vec<f64> = words.iter().map(|(word, worth)| worth * leaf.holds(word)).chain(needed.get(leaf.file).copied()).filter(|hit| *hit > 0.0).collect();
        let score = hits.iter().sum::<f64>();
        (score > 0.0 && fits(score, hits.len())).then_some(score)
    };
    let mut found: Vec<(f64, &Leaf)> = leaves.iter().filter_map(|leaf| Some((score(leaf)?, leaf))).collect();
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    let least = found.first().map_or(0.0, |best| best.0) * BESIDE;
    found.retain(|(score, leaf)| *score >= least && !first.contains(&leaf.file));
    let ignored = ignored(repo, &found.iter().map(|(_, leaf)| leaf.file).collect::<Vec<_>>());
    found.iter().filter(|(_, leaf)| !ignored.contains(leaf.file)).take(FITTING).map(|(_, leaf)| leaf.line(&words)).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_row_names_what_is_in_a_file() {
        let repo = tempfile::tempdir().unwrap();
        let row = |file: &str, text: &str| {
            std::fs::write(repo.path().join(file), text).unwrap();
            super::row(repo.path(), file)
        };
        assert_eq!(row("a.rs", "//! Reads the cart.\n\npub fn cart() {\n    fn inner() {}\n}\n#[cfg(test)]\nmod tests {}\n").unwrap(), "a.rs (7) Reads the cart.\n  cart:3");
        assert_eq!(row("a.rs", "//! Reads the cart, and what\n//! is in it. Then more.\nuse b;\n").unwrap(), "a.rs (3) Reads the cart, and what is in it");
        assert_eq!(row("b.ts", "import a from 'a';\nexport const cart = 1;\nfunction pay() {}\nconst own = 2;\n").unwrap(), "b.ts (4)\n  cart:2 pay:3");
        assert_eq!(row("c.py", "\"\"\"Pays the bill.\"\"\"\nclass Bill:\n    def pay(self): ...\n").unwrap(), "c.py (3) Pays the bill.\n  Bill:2");
        assert_eq!(row("d.go", "package d\nfunc (b *Bill) Pay() {}\ntype Bill struct{}\n").unwrap(), "d.go (3)\n  Pay:2 Bill:3");
        assert_eq!(row("E.java", "// Copyright 2026 Somebody\npublic final class E {\n    private static class In {}\n}\n").unwrap(), "E.java (4)\n  E:2 In:3");
        assert_eq!(row("f.md", "# Title\n").unwrap(), "f.md (1)");
        assert_eq!(row("h.md", &"1234 6789\n".repeat(1200)).unwrap(), "h.md (1200, 12k)");
        assert_eq!(row("g.png", "x"), None);
        assert_eq!(row("made.ts", "// Code generated by a tool. DO NOT EDIT.\nexport const a = 1;\n"), None);
        assert_eq!(row("package-lock.json", "{}\n"), None);
        assert!(row("own.ts", "// Reads a list.\nexport const a = 1;\n\n\n\n\n// do not edit the list\n").is_some());
    }

    #[test]
    fn what_git_ignores_is_known() {
        let repo = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(repo.path()).args(args).output().unwrap().status.success());
        let ask = || super::ignored(repo.path(), &["out/a.js", "src/a.js", "out/kept.js"]);
        assert!(ask().is_empty(), "without git nothing is ignored");
        git(&["init", "-q"]);
        std::fs::create_dir_all(repo.path().join("out")).unwrap();
        std::fs::write(repo.path().join(".gitignore"), "out/\n").unwrap();
        std::fs::write(repo.path().join("out/kept.js"), "").unwrap();
        git(&["add", "-f", "out/kept.js"]);
        assert_eq!(ask(), ["out/a.js".to_owned()].into());
    }
}
