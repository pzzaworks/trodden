//! Turns worn lines into signposts an agent reads before it guesses.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::bail;

use crate::miss::Kind;
use crate::survey::Line;

const START: &str = "<!-- trodden:start -->";
const END: &str = "<!-- trodden:end -->";

/// The Markdown block for every line that has a landing.
pub fn signposts(lines: &[&Line]) -> String {
    format!("{START}\n## Where things are\n\n{}{END}\n", list(lines))
}

/// The same list for a hook's answer.
pub fn plain(lines: &[&Line]) -> String {
    format!("Where things are:\n{}", list(lines).trim_end())
}

fn list(lines: &[&Line]) -> String {
    let mut places: BTreeMap<(Kind, &str), Vec<&str>> = BTreeMap::new();
    for line in lines {
        if let Some(landing) = &line.landing {
            places.entry((line.kind, landing)).or_default().push(&line.wanted);
        }
    }
    let mut out = String::new();
    for ((kind, landing), wanted) in places {
        let wanted: Vec<String> = wanted.iter().map(|name| format!("`{}`", name.replace('`', ""))).collect();
        let wanted = wanted.join(", ");
        out.push_str(&match kind {
            Kind::Path => format!("- `{landing}` (not {wanted})\n"),
            Kind::Search => format!("- `{landing}` (searching for {wanted} finds nothing)\n"),
            Kind::Command => format!("- Run `{landing}` (there is no {wanted})\n"),
        });
    }
    out
}

/// Puts the block into a file, replacing an earlier one.
pub fn write(file: &Path, block: &str) -> anyhow::Result<()> {
    let text = if file.exists() { std::fs::read_to_string(file)? } else { String::new() };
    let next = match (text.find(START), text.find(END)) {
        (Some(start), Some(end)) if start < end => {
            format!("{}{}{}", &text[..start], block.trim_end(), &text[end + END.len()..])
        }
        (None, None) if text.is_empty() => block.to_owned(),
        (None, None) => format!("{}\n\n{block}", text.trim_end()),
        _ => bail!("{} has only one of the two trodden markers; fix it by hand first", file.display()),
    };
    std::fs::write(file, next)?;
    Ok(())
}

/// Signposts that point nowhere, or warn about a path that exists by now.
pub fn stale(text: &str, repo: &Path) -> Vec<String> {
    let Some(block) = text.split_once(START).and_then(|(_, rest)| rest.split_once(END)).map(|(block, _)| block) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in block.lines().filter(|line| line.starts_with("- `")) {
        let names: Vec<&str> = line.split('`').skip(1).step_by(2).collect();
        let Some((landing, wanted)) = names.split_first() else { continue };
        if !repo.join(landing).exists() {
            out.push(format!("{landing} is gone"));
        }
        if line.contains("(not `") {
            out.extend(wanted.iter().filter(|path| repo.join(path).exists()).map(|path| format!("{path} exists now")));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn line(kind: Kind, wanted: &str, landing: &str) -> Line {
        Line { kind, wanted: wanted.into(), landing: Some(landing.into()), also: Vec::new(), by_crowd: false, sessions: 2, agents: BTreeSet::new(), calls: 4, bytes: 0, ghost: false }
    }

    #[test]
    fn paves_replaces_and_checks() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("NOTES.md");
        std::fs::write(&file, "# Notes\n").unwrap();
        std::fs::write(dir.path().join("guard.ts"), "").unwrap();
        let (one, two) = (line(Kind::Path, "auth.ts", "guard.ts"), line(Kind::Path, "session.ts", "guard.ts"));
        write(&file, &signposts(&[&one, &two])).unwrap();
        write(&file, &signposts(&[&one, &two])).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text.matches(START).count(), 1);
        assert!(text.starts_with("# Notes\n") && text.contains("- `guard.ts` (not `auth.ts`, `session.ts`)"));
        assert!(stale(&text, dir.path()).is_empty());
        std::fs::rename(dir.path().join("guard.ts"), dir.path().join("auth.ts")).unwrap();
        assert_eq!(stale(&text, dir.path()), ["guard.ts is gone", "auth.ts exists now"]);
    }
}
