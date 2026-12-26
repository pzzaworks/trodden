//! A map of a project: the files that sessions needed most, with the names in
//! each and the lines they are on.

use std::collections::HashSet;
use std::path::Path;
use std::sync::LazyLock;

use agent_sessions::words::{cut, line};
use regex::Regex;

use crate::miss::is_tellable;
use crate::repo::Repo;
use crate::trail::Trail;

/// With fewer files than this a look around is as short as a map.
const FEW: usize = 3;
/// The names of one file may not push out all the others.
const NAMES: usize = 1_100;
/// A larger file was made by a tool.
const LARGE: u64 = 1_000_000;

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

fn row(repo: &Path, file: &str) -> Option<String> {
    let path = repo.join(file);
    let names = names(path.extension()?.to_str()?)?;
    if path.metadata().ok()?.len() > LARGE {
        return None;
    }
    let text = std::fs::read_to_string(&path).ok()?;
    let mut found = String::new();
    for (at, line) in text.lines().enumerate() {
        // What follows in a Rust file are its tests.
        if line == "#[cfg(test)]" {
            break;
        }
        let Some(name) = names.captures(line).and_then(|found| found.iter().skip(1).flatten().next()) else { continue };
        if found.len() > NAMES {
            found.push_str(" […]");
            break;
        }
        found.push_str(&format!(" {}:{}", name.as_str(), at + 1));
    }
    let about = about(&text).map(|about| format!(" {about}")).unwrap_or_default();
    let found = if found.is_empty() { found } else { format!("\n {found}") };
    Some(format!("{file} ({}){about}{found}", text.lines().count()))
}

/// The map, in at most `room` characters.
pub fn draw(repo: &Repo, trail: &Trail, room: usize) -> Option<String> {
    const HEAD: &str = "Map of this project, the files that earlier sessions needed most first. Each name is followed by its line, as the files are now, so go straight to the place instead of searching for it first.";
    let mut worn: Vec<(&str, usize)> = trail.worn().into_iter().filter(|(file, _)| is_tellable(file)).collect();
    worn.sort_by_key(|(file, count)| (std::cmp::Reverse(*count), *file));
    let mut left = room.checked_sub(HEAD.len())?;
    let mut rows = Vec::new();
    // Where case does not count, one file may have been opened under two names.
    let mut known = HashSet::new();
    for (file, _) in worn {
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
        assert_eq!(row("g.png", "x"), None);
    }
}
