//! What can be done at a place. Everything goes through `Git::write`, and only from a button.

use std::path::PathBuf;

use super::{Place, Places, count_of, ignored_note, short};
use crate::git::Git;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    ApplyStash {
        commit: String,
    },
    /// The stash as one commit on a new branch. Touches no files.
    StashToBranch {
        commit: String,
        name: String,
    },
    DropStash {
        commit: String,
    },
    /// Puts a deleted stash back in the list.
    KeepStash {
        commit: String,
        message: String,
    },
    MakeBranch {
        commit: String,
        name: String,
    },
    DeleteBranch {
        name: String,
    },
    RemoveWorktree {
        path: PathBuf,
    },
}

impl Action {
    /// The same action with another branch name.
    pub fn named(mut self, new: &str) -> Self {
        if let Self::StashToBranch { name, .. } | Self::MakeBranch { name, .. } = &mut self {
            *name = new.trim().to_owned();
        }
        self
    }
}

/// A button for a place, or the reason there is none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Offer {
    Can {
        action: Action,
        button: &'static str,
        /// What it will do.
        sentence: String,
        /// Asked before it runs, when it can lose something.
        confirm: Option<String>,
        /// A name for the new branch, for the actions that need one.
        name: Option<String>,
    },
    Cannot(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Done {
    pub said: String,
    /// Takes it back.
    pub undo: Option<Action>,
}

pub fn offers(places: &Places, place: &Place, ignored: &[String]) -> Vec<Offer> {
    match place {
        Place::Worktree(path) => worktree(places, path, ignored).into_iter().collect(),
        Place::Branch(name) => branch(places, name).into_iter().collect(),
        Place::Stash(commit) => stash(places, commit),
        Place::Loose(commit) => loose(places, commit).into_iter().collect(),
    }
}

fn worktree(places: &Places, path: &PathBuf, ignored: &[String]) -> Option<Offer> {
    let worktree = places.worktree(path)?;
    if worktree.here || worktree.first {
        return None;
    }
    let cannot = |why: String| Some(Offer::Cannot(why));
    if worktree.missing {
        return cannot("Its folder is gone. Run git worktree prune to take it off the list.".into());
    }
    if worktree.locked {
        return cannot("It is locked, so git will not remove it.".into());
    }
    if let Some(why) = &worktree.failed {
        return cannot(format!("Its files could not be read: {why}"));
    }
    if let Some(busy) = worktree.busy {
        return cannot(format!("It is in the middle of a {}. Finish or stop that before removing it.", busy.name()));
    }
    if worktree.changed > 0 {
        let files = count_of(worktree.changed, "file");
        return cannot(format!("Git only removes a clean worktree, and {files} here are not committed."));
    }
    if places.loose.iter().any(|loose| loose.held.as_ref() == Some(&worktree.folder())) {
        return cannot("It is on commits that no branch holds. Make a branch there before removing it.".into());
    }
    let kept = match &worktree.branch {
        Some(branch) => format!("The branch {branch} and its commits stay."),
        None => "Its commit is on a branch and stays.".to_owned(),
    };
    Some(Offer::Can {
        action: Action::RemoveWorktree { path: path.clone() },
        button: "Remove worktree",
        sentence: format!("Deletes the folder {}. {kept}{}", path.display(), ignored_note(ignored)),
        confirm: Some(format!("Delete the folder {}?", worktree.folder())),
        name: None,
    })
}

fn branch(places: &Places, name: &str) -> Option<Offer> {
    let branch = places.branch(name)?;
    let default = places.default.as_ref()?;
    if !branch.merged() {
        return None;
    }
    if let Some(home) = places.home(name) {
        return Some(Offer::Cannot(format!(
            "Everything in it is in {default}. Git will not delete it while it is checked out in {}.",
            home.folder()
        )));
    }
    if let Some(upstream) = branch.upstream.as_ref().filter(|upstream| upstream.ahead > 0) {
        let commits = count_of(upstream.ahead, "commit");
        return Some(Offer::Cannot(format!(
            "Everything in it is in {default}, but git keeps it because {} lacks {commits} of it.",
            upstream.name
        )));
    }
    Some(Offer::Can {
        action: Action::DeleteBranch { name: name.to_owned() },
        button: "Delete branch",
        sentence: format!("Deletes the name {name} here. Every commit in it is in {default} too."),
        confirm: Some(format!("Delete the branch {name}?")),
        name: None,
    })
}

fn stash(places: &Places, commit: &str) -> Vec<Offer> {
    let Some(stash) = places.stash(commit) else { return Vec::new() };
    let files = count_of(stash.files.len(), "file");
    let dirty = places.worktrees.iter().find(|worktree| worktree.here).map_or(0, |worktree| worktree.changed);
    let on_top = match dirty {
        0 => String::new(),
        count => format!(" next to the {} not committed here", count_of(count, "file")),
    };
    let commit = commit.to_owned();
    vec![
        Offer::Can {
            action: Action::ApplyStash { commit: commit.clone() },
            button: "Apply here",
            sentence: format!("Writes its {files} into this folder{on_top}. The stash stays in the list."),
            confirm: None,
            name: None,
        },
        Offer::Can {
            action: Action::StashToBranch { commit: commit.clone(), name: String::new() },
            button: "Make a branch",
            sentence: "Saves it as one commit on a new branch. No file here changes and the stash stays.".into(),
            confirm: None,
            name: Some(slug(&stash.message, "stash")),
        },
        Offer::Can {
            action: Action::DropStash { commit },
            button: "Delete stash",
            sentence: format!("Takes it off the list. Its {files} are then in no list of git's."),
            confirm: Some(format!("Delete this stash with {files}?")),
            name: None,
        },
    ]
}

fn loose(places: &Places, commit: &str) -> Option<Offer> {
    let loose = places.left(commit)?;
    let commits = count_of(loose.count, "commit");
    Some(Offer::Can {
        action: Action::MakeBranch { commit: commit.to_owned(), name: String::new() },
        button: "Make a branch",
        sentence: format!("Puts a new branch on {}, which keeps {commits}. No file here changes.", short(commit)),
        confirm: None,
        name: Some(slug(&loose.subject, "kept")),
    })
}

/// A branch name from a sentence: `kept/slow-down-repeated-sign-ins`.
fn slug(words: &str, folder: &str) -> String {
    // The type in front of a commit subject says little in a name.
    let words = words.split_once(": ").map_or(words, |(_, rest)| rest);
    let mut name = String::new();
    for word in words.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty()) {
        if name.len() + word.len() > 40 {
            break;
        }
        if !name.is_empty() {
            name.push('-');
        }
        name.push_str(&word.to_ascii_lowercase());
    }
    if name.is_empty() {
        name.push_str("work");
    }
    format!("{folder}/{name}")
}

pub fn perform(git: &Git, action: &Action) -> Result<Done, String> {
    match action {
        Action::ApplyStash { commit } => apply(git, commit),
        Action::StashToBranch { commit, name } => stash_to_branch(git, commit, name),
        Action::DropStash { commit } => {
            let (label, message) = find(git, commit)?;
            git.write(&["stash", "drop", "--quiet", &label], None)?;
            Ok(Done {
                said: format!("Deleted the stash \"{message}\"."),
                undo: Some(Action::KeepStash { commit: commit.clone(), message }),
            })
        }
        Action::KeepStash { commit, message } => {
            git.write(&["stash", "store", "--message", message, commit], None)?;
            Ok(Done { said: "The stash is back in the list.".into(), undo: None })
        }
        Action::MakeBranch { commit, name } => {
            make_branch(git, name, commit)?;
            Ok(Done { said: format!("Made the branch {name} at {}.", short(commit)), undo: None })
        }
        Action::DeleteBranch { name } => delete_branch(git, name),
        Action::RemoveWorktree { path } => {
            let text = path.display().to_string();
            git.write(&["worktree", "remove", &text], None)?;
            Ok(Done { said: format!("Removed the worktree {text}."), undo: None })
        }
    }
}

/// Where a stash is in the list now, because other sessions stash too.
fn find(git: &Git, commit: &str) -> Result<(String, String), String> {
    let list = git.read(&["stash", "list", "--no-show-signature", "--format=%H%x00%gs"])?;
    list.lines()
        .enumerate()
        .filter_map(|(ix, line)| Some((ix, line.split_once('\0')?)))
        .find(|(_, (hash, _))| *hash == commit)
        .map(|(ix, (_, message))| (format!("stash@{{{ix}}}"), message.to_owned()))
        .ok_or_else(|| "That stash is no longer in the list.".to_owned())
}

fn apply(git: &Git, commit: &str) -> Result<Done, String> {
    let (label, _) = find(git, commit)?;
    let before = conflicts(git);
    let Err(why) = git.write(&["stash", "apply", "--quiet", &label], None) else {
        return Ok(Done { said: "Applied the stash here. It is still in the list.".into(), undo: None });
    };
    // Git reports conflicts on its other output, so the reason it gave says nothing.
    let after = conflicts(git);
    if after.len() > before.len() {
        return Err(format!(
            "Applied with conflicts in {}. Solve them in the files. The stash is still in the list.",
            after.join(", ")
        ));
    }
    if git.read(&["rev-parse", "--verify", "--quiet", &format!("{commit}^3")]).is_ok() {
        return Err(format!("{why}\nNew files from the stash may already be in this folder. The stash is unchanged."));
    }
    Err(why)
}

fn conflicts(git: &Git) -> Vec<String> {
    let names = git.read(&["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default();
    names.lines().map(str::to_owned).collect()
}

fn stash_to_branch(git: &Git, commit: &str, name: &str) -> Result<Done, String> {
    let (_, message) = find(git, commit)?;
    let (_, message) = super::stash_name(&message);
    let base = format!("{commit}^1");
    let save = |tree: &str| {
        let saved = git.write(&["commit-tree", tree, "-p", &base, "-F", "-"], Some(&message))?;
        Ok::<_, String>(saved.trim().to_owned())
    };
    check_name(git, name)?;
    let mut saved = save(&format!("{commit}^{{tree}}"))?;
    let new_files = format!("{commit}^3");
    if git.read(&["rev-parse", "--verify", "--quiet", &new_files]).is_ok() {
        // Git keeps new files in a commit of their own that shares nothing with the edits.
        let merge = ["merge-tree", "--write-tree", "--allow-unrelated-histories", &saved, &new_files];
        let tree = git.write(&merge, None)?;
        saved = save(tree.lines().next().unwrap_or_default())?;
    }
    make_branch(git, name, &saved)?;
    Ok(Done { said: format!("Made the branch {name} with the stash as one commit. The stash stays."), undo: None })
}

fn check_name(git: &Git, name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("Type a name for the branch.".into());
    }
    if name.starts_with('-') || git.read(&["check-ref-format", "--branch", name]).is_err() {
        return Err(format!("Git does not take \"{name}\" as a branch name. Leave out spaces and signs like ~ ^ : ?"));
    }
    if git.read(&["show-ref", "--verify", "--quiet", &format!("refs/heads/{name}")]).is_ok() {
        return Err(format!("There is already a branch named {name}. Type another name."));
    }
    Ok(())
}

fn make_branch(git: &Git, name: &str, commit: &str) -> Result<(), String> {
    check_name(git, name)?;
    git.write(&["branch", "--no-track", name, commit], None).map(drop)
}

fn delete_branch(git: &Git, name: &str) -> Result<Done, String> {
    let full = format!("refs/heads/{name}");
    let commit = git.read(&["rev-parse", "--verify", &full])?.trim().to_owned();
    // Without an upstream, `-d` only accepts what the current folder's HEAD holds, so ask from a folder that does.
    let holds = |git: &Git| git.read(&["merge-base", "--is-ancestor", &full, "HEAD"]).is_ok();
    let folders = super::listed(&git.read(&["worktree", "list", "--porcelain"])?);
    let from = std::iter::once(git.clone())
        .chain(folders.into_iter().filter(|folder| folder.path.is_dir()).map(|folder| Git { root: folder.path }))
        .find(|git| holds(git))
        .unwrap_or_else(|| git.clone());
    from.write(&["branch", "-d", "--", name], None)?;
    Ok(Done {
        said: format!("Deleted the branch {name}. It was at {}.", short(&commit)),
        undo: Some(Action::MakeBranch { commit, name: name.to_owned() }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_branch_names_from_sentences() {
        assert_eq!(slug("try: berths sorted by length", "stash"), "stash/berths-sorted-by-length");
        assert_eq!(slug("été ??", "kept"), "kept/t");
        assert_eq!(slug("???", "kept"), "kept/work");
        assert!(slug(&"long word ".repeat(20), "kept").len() < 50);
    }
}
