//! The repository asked about, and which of its files a path means.

use std::cmp::Reverse;
use std::fs::{read_dir, read_to_string};
use std::ops::Deref;
use std::path::{Path, PathBuf};

/// One checkout of a repository. It knows the other worktrees, because what
/// agents learned in one of them holds in all.
#[derive(Debug)]
pub struct Repo {
    root: PathBuf,
    /// This checkout and the others, the deepest first: one may lie in another.
    checkouts: Vec<PathBuf>,
}

impl Repo {
    pub fn open(root: &Path) -> Self {
        let mut checkouts: Vec<PathBuf> = worktrees(root).unwrap_or_default().iter().filter_map(|path| path.canonicalize().ok()).collect();
        checkouts.push(root.to_path_buf());
        checkouts.sort_by_key(|path| (Reverse(path.components().count()), path.clone()));
        checkouts.dedup();
        Self { root: root.to_path_buf(), checkouts }
    }

    pub fn checkouts(&self) -> &[PathBuf] {
        &self.checkouts
    }

    /// `path` as seen from the root of the checkout that holds it.
    pub fn relative<'a>(&self, path: &'a Path) -> Option<&'a Path> {
        self.checkouts.iter().find_map(|root| path.strip_prefix(root).ok())
    }

    /// The repository inside this folder that `path` belongs to, or nothing
    /// for this one. A folder of projects holds many.
    pub fn owner(&self, path: &str) -> String {
        let inner = |dir: &&Path| !dir.as_os_str().is_empty() && self.root.join(dir).join(".git").exists();
        Path::new(path).ancestors().find(inner).map(|dir| dir.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

impl Deref for Repo {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.root
    }
}

/// The main checkout and every linked worktree, read from git's own files.
fn worktrees(root: &Path) -> Option<Vec<PathBuf>> {
    let mut git = root.join(".git");
    if git.is_file() {
        let own = root.join(read_to_string(&git).ok()?.trim().strip_prefix("gitdir:")?.trim());
        // A submodule has no `commondir`; it is no worktree.
        git = own.join(read_to_string(own.join("commondir")).ok()?.trim()).canonicalize().ok()?;
    } else if !git.exists() {
        return None;
    }
    // A bare repository has no files of its own beside it.
    let bare = read_to_string(git.join("config")).is_ok_and(|text| text.lines().any(|line| line.split_whitespace().collect::<String>() == "bare=true"));
    if bare && git.parent() == Some(root) {
        return None;
    }
    let main = git.parent().filter(|_| !bare && git.ends_with(".git")).map(Path::to_path_buf);
    let linked = read_dir(git.join("worktrees")).into_iter().flatten().filter_map(|entry| {
        let entry = entry.ok()?.path();
        Some(entry.join(read_to_string(entry.join("gitdir")).ok()?.trim()).parent()?.to_path_buf())
    });
    Some(main.into_iter().chain(linked).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktrees_know_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        for (name, place) in [("beside", "beside"), ("inner", "main/.trees/inner"), ("gone", "gone")] {
            write(&format!("main/.git/worktrees/{name}/commondir"), "../..\n");
            write(&format!("main/.git/worktrees/{name}/gitdir"), &format!("{}\n", root.join(place).join(".git").display()));
            if name != "gone" {
                write(&format!("{place}/.git"), &format!("gitdir: {}\n", root.join("main/.git/worktrees").join(name).display()));
            }
        }
        let all = ["main/.trees/inner", "beside", "main"].map(|path| root.join(path));
        for from in &all {
            assert_eq!(Repo::open(from).checkouts(), all);
        }
        let repo = Repo::open(&all[2]);
        assert_eq!(repo.relative(&root.join("main/.trees/inner/src/a.ts")), Some(Path::new("src/a.ts")));
        assert_eq!(repo.relative(&root.join("elsewhere/a.ts")), None);
    }

    #[test]
    fn a_bare_repository_is_no_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let tree = root.join("main");
        std::fs::create_dir_all(root.join(".git/worktrees/main")).unwrap();
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::write(root.join(".git/config"), "[core]\n\tbare = true\n").unwrap();
        std::fs::write(root.join(".git/worktrees/main/commondir"), "../..\n").unwrap();
        std::fs::write(root.join(".git/worktrees/main/gitdir"), format!("{}\n", tree.join(".git").display())).unwrap();
        std::fs::write(tree.join(".git"), format!("gitdir: {}\n", root.join(".git/worktrees/main").display())).unwrap();
        assert_eq!(Repo::open(&tree).checkouts(), std::slice::from_ref(&tree));
        assert_eq!(Repo::open(&root).checkouts(), std::slice::from_ref(&root));
    }

    #[test]
    fn a_submodule_or_a_plain_folder_stands_alone() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("sub");
        std::fs::create_dir_all(dir.path().join(".git/modules/sub")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join(".git"), "gitdir: ../.git/modules/sub\n").unwrap();
        assert_eq!(Repo::open(&root).checkouts(), std::slice::from_ref(&root));
        assert_eq!(Repo::open(&root.join("src")).checkouts(), [root.join("src")]);
        assert_eq!((Repo::open(dir.path()).owner("sub/src/a.ts"), Repo::open(dir.path()).owner("src/a.ts")), ("sub".into(), String::new()));
    }
}
