//! Where git says files went: the renames in its recent history, followed to
//! paths that exist today.

use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How far back to look. Renames are found by comparing contents, so every
/// commit costs something.
const COMMITS: usize = 3000;
/// An agent waits for the answer, so a slow repository gets a shorter history.
const PATIENCE: Duration = Duration::from_secs(3);
/// Files moved together before their folder counts as moved.
const TOGETHER: usize = 2;

/// Old path to the path of the same file today, for files and whole folders.
pub fn moves(repo: &Path) -> BTreeMap<String, String> {
    resolve(&renames(repo).unwrap_or_default(), repo)
}

/// The renames in the history, the newest first.
fn renames(repo: &Path) -> std::io::Result<Vec<(String, String)>> {
    let git = |args: &[&str]| {
        let mut command = Command::new("git");
        command.arg("-C").arg(repo).args(args).stderr(Stdio::null()).stdout(Stdio::piped());
        command
    };
    let mut list = git(&["rev-list", "--no-merges", &format!("--max-count={COMMITS}"), "HEAD"]).stdin(Stdio::null()).spawn()?;
    let commits = list.stdout.take().map_or_else(Stdio::null, Stdio::from);
    let compare = git(&["diff-tree", "--stdin", "-r", "-M70%", "-l400", "--diff-filter=R", "--name-status", "--no-commit-id", "--relative", "-z"]).stdin(commits).spawn();
    let mut compare = match compare {
        Ok(compare) => compare,
        Err(error) => {
            list.kill()?;
            list.wait()?;
            return Err(error);
        }
    };
    let mut output = compare.stdout.take().expect("a piped output");
    let (send, receive) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut part = vec![0; 1 << 16];
        while let Ok(count @ 1..) = output.read(&mut part) {
            if send.send(part[..count].to_vec()).is_err() {
                break;
            }
        }
    });
    let end = Instant::now() + PATIENCE;
    let mut text = Vec::new();
    while let Ok(part) = receive.recv_timeout(end.saturating_duration_since(Instant::now())) {
        text.extend(part);
    }
    // Both have ended by now, or have had their time. An error here only says
    // that they were already gone.
    for child in [&mut compare, &mut list] {
        child.kill().ok();
        child.wait()?;
    }
    drop(receive);
    reader.join().ok();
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
        if let Some(today) = today.filter(|_| !out.contains_key(old) && !repo.join(old).exists()) {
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

    #[test]
    fn a_folder_without_git_has_no_moves() {
        assert!(moves(repo(&["a.ts"]).path()).is_empty());
    }
}
