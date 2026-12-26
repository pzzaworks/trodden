//! Where git says files went: the renames in its recent history, followed to
//! paths that exist today.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use crate::git::{collect, command};
use crate::miss::is_tellable;

/// How far back to look. Renames are found by comparing contents, so every
/// commit costs something.
const COMMITS: usize = 3000;
/// An agent waits for the answer, so a slow repository gets a shorter history.
const PATIENCE: Duration = Duration::from_secs(3);
/// Files moved together before their folder counts as moved.
const TOGETHER: usize = 2;
/// The time to follow one path, and how many renames it may take.
const MOMENT: Duration = Duration::from_secs(1);
const STEPS: usize = 6;

/// Old path to the path of the same file today, for files and whole folders.
pub fn moves(repo: &Path) -> BTreeMap<String, String> {
    let list = ["rev-list", "--no-merges", &format!("--max-count={COMMITS}"), "HEAD"];
    resolve(&renames(repo, &list, Instant::now() + PATIENCE).unwrap_or_default(), repo)
}

/// The same answer for one path only, without reading the whole history: the
/// commits that took it away say where it went.
pub fn moved(repo: &Path, path: &str) -> Option<String> {
    let end = Instant::now() + MOMENT;
    let mut known: Vec<(String, String)> = Vec::new();
    let mut asked = vec![path.to_owned()];
    for _ in 0..STEPS {
        let places: Vec<String> = asked.iter().map(|path| format!(":(literal){path}")).collect();
        let places: Vec<&str> = places.iter().map(String::as_str).collect();
        let list = [&["log", "--no-merges", "--no-renames", "--diff-filter=D", "--format=%H", "HEAD", "--"], &places[..]].concat();
        let mut found = renames(repo, &list, end).ok()?;
        if Instant::now() >= end {
            return None;
        }
        found.retain(|rename| asked.iter().any(|asked| Path::new(&rename.0).starts_with(asked)) && !known.contains(rename));
        asked = found.iter().map(|(_, new)| new.clone()).filter(|new| !repo.join(new).exists()).collect();
        // What a path became is newer than the path.
        known.splice(0..0, found);
        if asked.is_empty() {
            break;
        }
    }
    resolve(&known, repo).remove(path)
}

/// The renames in the commits that `list` prints, in their order.
fn renames(repo: &Path, list: &[&str], end: Instant) -> std::io::Result<Vec<(String, String)>> {
    let mut list = command(repo, list).spawn()?;
    let commits = list.stdout.take().map_or_else(Stdio::null, Stdio::from);
    let compare = command(repo, &["diff-tree", "--stdin", "-r", "-M70%", "-l400", "--diff-filter=R", "--name-status", "--no-commit-id", "--relative", "-z"]).stdin(commits).spawn();
    let text = compare.and_then(|mut compare| collect(&mut compare, end));
    // It has nobody left to write to. An error here only says that it was
    // already gone.
    list.kill().ok();
    list.wait()?;
    let text = text?;
    // Without the last piece, which may be cut in the middle of a name.
    let whole = text.iter().rposition(|byte| *byte == 0).unwrap_or(0);
    let fields: Vec<String> = text[..whole].split(|byte| *byte == 0).map(|field| String::from_utf8_lossy(field).into_owned()).collect();
    Ok(fields.as_chunks::<3>().0.iter().map(|[_, old, new]| (old.clone(), new.clone())).collect())
}

fn resolve(renames: &[(String, String)], repo: &Path) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for (old, new) in renames {
        // Newer renames are known already, so a chain ends where the file is.
        let today = if repo.join(new).exists() { Some(new.clone()) } else { out.get(new).cloned() };
        if let Some(today) = today.filter(|today| is_tellable(today) && !out.contains_key(old) && !repo.join(old).exists()) {
            out.insert(old.clone(), today);
        }
    }
    let folders = folders(&out, repo);
    out.extend(folders);
    out
}

/// Folders that are gone and whose files all went to one other folder.
fn folders(files: &BTreeMap<String, String>, repo: &Path) -> Vec<(String, String)> {
    let mut found: HashMap<&str, (usize, Option<&str>)> = HashMap::new();
    for (old, new) in files {
        let (mut old, mut new) = (old.as_str(), new.as_str());
        // Up the tree, for as long as both ends keep the same name below.
        while let (Some((old_dir, old_name)), Some((new_dir, new_name))) = (old.rsplit_once('/'), new.rsplit_once('/')) {
            let kept = old_name == new_name;
            let entry = found.entry(old_dir).or_insert((0, Some(new_dir)));
            entry.0 += 1;
            if !kept || entry.1 != Some(new_dir) {
                entry.1 = None;
            }
            if !kept {
                break;
            }
            (old, new) = (old_dir, new_dir);
        }
    }
    let moved = found.into_iter().filter_map(|(old, (count, new))| Some((old, new.filter(|_| count >= TOGETHER)?)));
    moved.filter(|(old, new)| old != new && !repo.join(old).exists() && repo.join(new).is_dir()).map(|(old, new)| (old.to_owned(), new.to_owned())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(files: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for file in files {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        dir
    }

    fn known(renames: &[(&str, &str)], files: &[&str]) -> Vec<(String, String)> {
        let renames: Vec<_> = renames.iter().map(|(old, new)| ((*old).to_owned(), (*new).to_owned())).collect();
        resolve(&renames, repo(files).path()).into_iter().collect()
    }

    #[test]
    fn a_chain_of_renames_ends_at_todays_file() {
        let found = known(&[("b.ts", "c.ts"), ("gone.ts", "gone2.ts"), ("a.ts", "b.ts"), ("back.ts", "c.ts")], &["c.ts", "back.ts"]);
        assert_eq!(found, [("a.ts".into(), "c.ts".into()), ("b.ts".into(), "c.ts".into())]);
    }

    #[test]
    fn a_folder_moved_when_its_files_went_together() {
        let found = known(&[("src/auth/a.ts", "server/gate/a.ts"), ("src/auth/b.ts", "server/gate/b.ts")], &["server/gate/a.ts", "server/gate/b.ts", "src/x.ts"]);
        assert!(found.contains(&("src/auth".into(), "server/gate".into())), "{found:?}");
        let apart = known(&[("old/a.ts", "x/a.ts"), ("old/b.ts", "y/b.ts")], &["x/a.ts", "y/b.ts"]);
        assert!(apart.iter().all(|(old, _)| old != "old"), "{apart:?}");
    }

    /// Every path the whole history knows gets the same answer when it is asked
    /// for alone.
    #[test]
    fn one_path_is_answered_like_all_of_them() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let run = std::process::Command::new("git").env("GIT_CONFIG_GLOBAL", "/dev/null").arg("-C").arg(dir.path()).args(["-c", "user.name=dev", "-c", "user.email=dev@example.com"]).args(args).output().unwrap();
            assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
        };
        let commit = || {
            git(&["add", "-A"]);
            git(&["commit", "-qm", "x"]);
        };
        let shift = |old: &str, new: &str| std::fs::rename(dir.path().join(old), dir.path().join(new)).unwrap();
        git(&["init", "-q"]);
        std::fs::create_dir(dir.path().join("src")).unwrap();
        for name in ["a", "b", "[c]"] {
            std::fs::write(dir.path().join(format!("src/{name}.ts")), format!("export const one = '{name}';\n").repeat(9)).unwrap();
        }
        commit();
        shift("src", "lib");
        commit();
        shift("lib", "größe");
        commit();
        shift("größe/a.ts", "größe/first.ts");
        commit();
        std::fs::create_dir(dir.path().join("docs")).unwrap();
        for name in ["one", "two"] {
            std::fs::write(dir.path().join(format!("docs/{name}.md")), format!("All about {name}.\n").repeat(9)).unwrap();
        }
        commit();
        shift("docs", "notes");
        commit();
        let all = moves(dir.path());
        assert_eq!((all.len(), all["src/a.ts"].as_str(), all["docs"].as_str()), (10, "größe/first.ts", "notes"), "{all:?}");
        for (old, new) in &all {
            assert_eq!(moved(dir.path(), old).as_ref(), Some(new), "{old}");
        }
        assert_eq!((moved(dir.path(), "src/d.ts"), moved(dir.path(), "größe/b.ts")), (None, None));
    }

    #[test]
    fn a_folder_without_git_has_no_moves() {
        assert!(moves(repo(&["a.ts"]).path()).is_empty());
    }
}
