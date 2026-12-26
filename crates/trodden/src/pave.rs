//! Turns worn lines into signposts an agent reads before it guesses.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::bail;
use serde::{Deserialize, Serialize};

use crate::miss::Kind;
use crate::order::{stands, works_again};
use crate::survey::Line;

const START: &str = "<!-- trodden:start -->";
const END: &str = "<!-- trodden:end -->";

/// One guess and where it leads, as it is kept between two surveys.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sign {
    kind: Kind,
    wanted: String,
    landing: String,
    walkers: BTreeSet<usize>,
}

impl Sign {
    /// The sign for a line, when it leads somewhere.
    pub fn of(line: &Line) -> Option<Self> {
        let kind = if line.kind == Kind::Name { Kind::Search } else { line.kind };
        Some(Self { kind, wanted: line.wanted.clone(), landing: line.landing.clone()?, walkers: line.walkers.clone() })
    }

    pub fn holds(&self, repo: &Path) -> bool {
        problems(&list(std::slice::from_ref(self)), repo).is_empty()
    }
}

/// The Markdown block for every line that has a landing.
pub fn signposts(lines: &[&Line]) -> String {
    let signs: Vec<Sign> = lines.iter().filter_map(|line| Sign::of(line)).collect();
    format!("{START}\n## Where things are\n\n{}{END}\n", list(&signs))
}

/// The guesses one landing answers, and the sessions that made them.
#[derive(Default)]
struct Place<'a> {
    wanted: Vec<&'a str>,
    walkers: BTreeSet<usize>,
}

/// The signs as Markdown, one line for each landing.
pub fn list(signs: &[Sign]) -> String {
    let mut places: BTreeMap<(Kind, &str), Place> = BTreeMap::new();
    for sign in signs {
        let place = places.entry((sign.kind, &sign.landing)).or_default();
        place.wanted.push(&sign.wanted);
        place.walkers.extend(&sign.walkers);
    }
    let mut out = String::new();
    for ((kind, landing), Place { wanted, walkers }) in places {
        let wanted: Vec<String> = wanted.iter().map(|name| format!("`{}`", name.replace('`', ""))).collect();
        let wanted = wanted.join(", ");
        let seen = format!("{} session{}", walkers.len(), if walkers.len() == 1 { "" } else { "s" });
        out.push_str(&match kind {
            Kind::Path => format!("- `{landing}` (not {wanted}; {seen})\n"),
            Kind::Name | Kind::Search => format!("- `{landing}` (searching for {wanted} finds nothing; {seen})\n"),
            Kind::Command => format!("- Run `{landing}` (not {wanted}; {seen})\n"),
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

/// The block in a text, cut out of what comes before and after it.
fn cut(text: &str) -> Option<(&str, &str, &str)> {
    let (before, rest) = text.split_once(START)?;
    let (block, after) = rest.split_once(END)?;
    Some((before, block, after))
}

/// Takes the signposts that no longer hold out of a file, and the block with
/// the last of them. Returns how many went.
pub fn prune(file: &Path, places: &[PathBuf]) -> anyhow::Result<usize> {
    let text = if file.exists() { std::fs::read_to_string(file)? } else { return Ok(0) };
    let Some((before, block, after)) = cut(&text) else { return Ok(0) };
    let (stale, sound): (Vec<&str>, Vec<&str>) = block.lines().partition(|line| !wrong(line, places).is_empty());
    if stale.is_empty() {
        return Ok(0);
    }
    let next = if sound.iter().any(|line| line.starts_with("- ")) {
        format!("{before}{START}{}\n{END}{after}", sound.join("\n"))
    } else {
        let kept = [before.trim_end(), after.trim_start()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n\n");
        if kept.is_empty() || kept.ends_with('\n') { kept } else { format!("{kept}\n") }
    };
    std::fs::write(file, next)?;
    Ok(stale.len())
}

/// Signposts that lead nowhere, or warn about something that works by now.
pub fn stale(text: &str, places: &[PathBuf]) -> Vec<String> {
    cut(text).into_iter().flat_map(|(_, block, _)| block.lines()).flat_map(|line| wrong(line, places)).collect()
}

/// What is wrong with a sign in the first of these places, unless it holds in
/// one of them.
fn wrong(line: &str, places: &[PathBuf]) -> Vec<String> {
    let mut found = places.iter().map(|place| problems(line, place));
    let first = found.next().unwrap_or_default();
    if first.is_empty() || found.any(|problems| problems.is_empty()) { Vec::new() } else { first }
}

fn problems(line: &str, repo: &Path) -> Vec<String> {
    let command = line.starts_with("- Run `");
    if !command && !line.starts_with("- `") {
        return Vec::new();
    }
    let names: Vec<&str> = line.split('`').skip(1).step_by(2).collect();
    let Some((landing, wanted)) = names.split_first() else { return Vec::new() };
    let mut out = Vec::new();
    if !(if command { stands(landing, repo) } else { repo.join(landing).exists() }) {
        out.push(format!("{landing} is gone"));
    }
    if command {
        out.extend(wanted.iter().filter(|name| works_again(name, Some(landing), repo)).map(|name| format!("{name} works now")));
    } else if line.contains("(not `") {
        out.extend(wanted.iter().filter(|path| repo.join(path).exists()).map(|path| format!("{path} exists now")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(kind: Kind, wanted: &str, landing: &str) -> Line {
        Line { kind, wanted: wanted.into(), landing: Some(landing.into()), also: Vec::new(), moved: false, by_crowd: false, sessions: 2, walkers: BTreeSet::from([0, 1]), agents: BTreeSet::new(), calls: 4, bytes: 0, ghost: false }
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
        assert!(text.starts_with("# Notes\n") && text.contains("- `guard.ts` (not `auth.ts`, `session.ts`; 2 sessions)"));
        assert!(stale(&text, &[dir.path().into()]).is_empty());
        std::fs::rename(dir.path().join("guard.ts"), dir.path().join("auth.ts")).unwrap();
        assert_eq!(stale(&text, &[dir.path().into()]), ["guard.ts is gone", "auth.ts exists now"]);
    }

    #[test]
    fn a_command_goes_stale_with_its_script() {
        let dir = tempfile::tempdir().unwrap();
        let scripts = |text: &str| std::fs::write(dir.path().join("package.json"), format!("{{\"scripts\":{{{text}}}}}")).unwrap();
        let (one, two) = (line(Kind::Command, "npm test", "pnpm test:unit"), line(Kind::Command, "yarn lint", "npm run lint"));
        let block = signposts(&[&one, &two]);
        assert!(block.contains("- Run `pnpm test:unit` (not `npm test`; 2 sessions)\n"), "{block}");
        scripts(r#""test:unit":"x","lint":"x""#);
        assert!(stale(&block, &[dir.path().into()]).is_empty(), "the lint script is there, but yarn is not");
        scripts(r#""test":"x","lint":"x""#);
        assert_eq!(stale(&block, &[dir.path().into()]), ["pnpm test:unit is gone", "npm test works now"]);
    }

    #[test]
    fn pruning_keeps_what_still_holds() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("NOTES.md");
        std::fs::write(dir.path().join("guard.ts"), "").unwrap();
        std::fs::write(&file, "# Notes\n").unwrap();
        write(&file, &signposts(&[&line(Kind::Path, "auth.ts", "guard.ts"), &line(Kind::Path, "pay.ts", "till.ts")])).unwrap();
        assert_eq!(prune(&file, &[dir.path().into()]).unwrap(), 1);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("## Where things are\n\n- `guard.ts`") && !text.contains("till.ts"), "{text}");
        assert_eq!(prune(&file, &[dir.path().into()]).unwrap(), 0);
        std::fs::remove_file(dir.path().join("guard.ts")).unwrap();
        assert_eq!(prune(&file, &[dir.path().into()]).unwrap(), 1);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "# Notes\n");
    }
}
