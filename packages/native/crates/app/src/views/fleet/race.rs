//! Race bookkeeping that does not need the screen: finding races again from
//! session metadata, choosing what a merge would change, and applying it.

use std::io::Write;
use std::process::{Command, Stdio};

use banyan_client::model::*;

/// One lane of a race, as found in a session's metadata.
#[derive(Clone, Debug, PartialEq)]
pub struct LaneRef {
    pub lane: u32,
    pub session: Id,
}

/// A race grouped from session metadata, lanes in lane order.
#[derive(Clone, Debug, PartialEq)]
pub struct RaceSummary {
    pub id: String,
    pub lanes: Vec<LaneRef>,
}

/// The `race` and `lane` metadata a race session carries, if it is in a race.
pub fn race_of(info: &SessionInfo) -> Option<(String, u32)> {
    let id = info.metadata.get("race")?.as_str()?.trim().to_owned();
    if id.is_empty() {
        return None;
    }
    let lane = match info.metadata.get("lane") {
        Some(value) => value
            .as_u64()
            .map(|lane| lane as u32)
            .or_else(|| value.as_str().and_then(|lane| lane.parse().ok()))
            .unwrap_or(0),
        None => 0,
    };
    Some((id, lane))
}

/// Groups sessions by race id, first race first, lanes in lane order.
pub fn group_races<'a>(sessions: impl Iterator<Item = &'a SessionInfo>) -> Vec<RaceSummary> {
    let mut races: Vec<RaceSummary> = Vec::new();
    for info in sessions {
        let Some((id, lane)) = race_of(info) else { continue };
        let ix = match races.iter().position(|race| race.id == id) {
            Some(ix) => ix,
            None => {
                races.push(RaceSummary { id: id.clone(), lanes: Vec::new() });
                races.len() - 1
            }
        };
        let race = &mut races[ix];
        if race.lanes.iter().any(|known| known.session == info.id) {
            continue;
        }
        race.lanes.push(LaneRef { lane, session: info.id.clone() });
    }
    for race in &mut races {
        race.lanes.sort_by_key(|lane| lane.lane);
    }
    races
}

/// The project's main folder, from its `canonical` path in the projects
/// list. This is the only folder a race may start from or merge into: the
/// open session's folder may be a race lane's own worktree.
pub fn main_dir_for_project(projects: &[Project], project_id: &str) -> Option<String> {
    if project_id.trim().is_empty() {
        return None;
    }
    let canonical = projects.iter().find(|project| project.id == project_id)?.canonical.trim();
    (!canonical.is_empty()).then(|| canonical.to_owned())
}

/// A path folded for comparison: trimmed, slashes unified, repeated
/// separators collapsed, trailing separator dropped and case folded, so
/// `C:\Work\Harbor\` and `c:/work/harbor` compare equal on Windows.
pub fn normalize_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut last_was_slash = false;
    for ch in path.trim().chars().flat_map(|ch| ch.to_lowercase()) {
        let ch = if ch == '\\' { '/' } else { ch };
        if ch == '/' {
            if last_was_slash {
                continue;
            }
            last_was_slash = true;
        } else {
            last_was_slash = false;
        }
        out.push(ch);
    }
    while out.len() > 1 && out.ends_with('/') {
        out.pop();
    }
    out
}

pub fn same_path(a: &str, b: &str) -> bool {
    let (a, b) = (normalize_path(a), normalize_path(b));
    !a.is_empty() && a == b
}

/// Folders that may be removed: every non-empty folder except the protected
/// ones (the main folder and the winner's folder), compared by normalized
/// path, with duplicates dropped.
pub fn removal_dirs(dirs: &[String], protected: &[&str]) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for dir in dirs {
        if dir.trim().is_empty() || protected.iter().any(|folder| same_path(folder, dir)) {
            continue;
        }
        if kept.iter().any(|folder| same_path(folder, dir)) {
            continue;
        }
        kept.push(dir.clone());
    }
    kept
}

/// A short unique id for a new race, from the clock.
pub fn race_id(now: Millis) -> String {
    format!("r{:.0}", now.max(0.0))
}

/// Added and deleted lines across a set of diffs.
pub fn diff_totals(diffs: &[FileDiff]) -> (u32, u32) {
    diffs.iter().fold((0, 0), |(additions, deletions), diff| (additions + diff.additions, deletions + diff.deletions))
}

/// What applying a winner's diff would change, and what it would skip.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MergeChoice {
    pub apply: Vec<FileDiff>,
    pub skipped: Vec<(String, String)>,
}

/// Chooses the files a merge would apply. A file is skipped when the diff has
/// no patch text to apply, or when your folder already changed that file, so
/// applying it would silently overwrite work you can see.
pub fn choose_merge_files(diffs: &[FileDiff], main_changed: &[String]) -> MergeChoice {
    let mut choice = MergeChoice::default();
    for diff in diffs {
        if diff.patch.trim().is_empty() {
            choice.skipped.push((diff.file.clone(), "No patch text to apply.".to_owned()));
            continue;
        }
        if main_changed.iter().any(|file| same_path(file, &diff.file)) {
            choice.skipped.push((diff.file.clone(), "Already changed in your folder.".to_owned()));
            continue;
        }
        choice.apply.push(diff.clone());
    }
    choice
}

/// The chosen patches joined as one patch for `git apply`.
pub fn merge_patch(files: &[FileDiff]) -> String {
    let mut patch = String::new();
    for file in files {
        patch.push_str(file.patch.trim_end());
        patch.push('\n');
    }
    patch
}

fn run_git(dir: &str, args: &[&str], patch: &str) -> Result<(), String> {
    let mut command = Command::new("git");
    // CREATE_NO_WINDOW, so no console window flashes on Windows.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = command
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("Could not start git: {error}"))?;
    // Write the patch on its own thread and drop the handle before waiting,
    // so a large patch cannot fill the pipes and deadlock against git.
    let writer = child.stdin.take().map(|mut stdin| {
        let patch = patch.to_owned();
        std::thread::spawn(move || stdin.write_all(patch.as_bytes()))
    });
    let output = child.wait_with_output().map_err(|error| format!("Could not run git: {error}"))?;
    let write_error = match writer {
        Some(writer) => match writer.join() {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(format!("Could not send the patch to git: {error}")),
            Err(_) => Some("Could not send the patch to git.".to_owned()),
        },
        None => None,
    };
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        let first = detail.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("git failed");
        return Err(format!("git {} failed: {first}", args.join(" ")));
    }
    match write_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// Checks a patch applies cleanly in `dir`, then applies it. Blocking: call
/// from a background executor, never from the UI thread.
pub fn apply_patch(dir: &str, patch: &str) -> Result<(), String> {
    run_git(dir, &["apply", "--check", "-"], patch)?;
    run_git(dir, &["apply", "-"], patch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use indexmap::IndexMap;
    use serde_json::json;

    fn info(id: &str, race: Option<&str>, lane: Option<u64>) -> SessionInfo {
        let mut metadata = IndexMap::new();
        if let Some(race) = race {
            metadata.insert("race".to_owned(), json!(race));
        }
        if let Some(lane) = lane {
            metadata.insert("lane".to_owned(), json!(lane));
        }
        SessionInfo {
            id: Id::from(id),
            parent: None,
            project: String::new(),
            agent: None,
            model: None,
            cost: 0.0,
            tokens: Tokens::default(),
            outcome: None,
            time: SessionTime::default(),
            title: None,
            metadata,
            revert: None,
            location: Location { directory: String::new() },
        }
    }

    #[test]
    fn fleet_race_metadata_groups_lanes() {
        let sessions = [
            info("ses_b2", Some("r2"), Some(2)),
            info("ses_a1", Some("r1"), Some(1)),
            info("ses_b1", Some("r2"), Some(1)),
            info("ses_plain", None, None),
            info("ses_a2", Some("r1"), Some(2)),
            info("ses_b2", Some("r2"), Some(2)),
        ];
        let races = group_races(sessions.iter());
        assert_eq!(races.len(), 2);
        assert_eq!(races[0].id, "r2");
        assert_eq!(
            races[0].lanes.iter().map(|lane| lane.session.as_ref()).collect::<Vec<_>>(),
            vec!["ses_b1", "ses_b2"]
        );
        assert_eq!(races[1].lanes.iter().map(|lane| lane.lane).collect::<Vec<_>>(), vec![1, 2]);
    }

    fn diff(file: &str, patch: &str) -> FileDiff {
        FileDiff {
            file: file.to_owned(),
            patch: patch.to_owned(),
            additions: 3,
            deletions: 1,
            status: "modified".to_owned(),
        }
    }

    #[test]
    fn fleet_merge_choice_skips_what_would_be_lost() {
        let diffs = vec![
            diff("src/login.tsx", "--- a/src/login.tsx\n+++ b/src/login.tsx\n@@ -1 +1 @@\n+x\n"),
            diff("src/empty.ts", ""),
            diff("src/busy.ts", "--- a/src/busy.ts\n+++ b/src/busy.ts\n@@ -1 +1 @@\n+y\n"),
        ];
        let choice = choose_merge_files(&diffs, &["src/busy.ts".to_owned()]);
        assert_eq!(choice.apply.len(), 1);
        assert_eq!(choice.apply[0].file, "src/login.tsx");
        assert_eq!(choice.skipped.len(), 2);
        assert_eq!(choice.skipped[0].0, "src/empty.ts");
        assert_eq!(choice.skipped[1].0, "src/busy.ts");
        let patch = merge_patch(&choice.apply);
        assert!(patch.ends_with('\n'));
        assert!(patch.contains("src/login.tsx"));
        assert_eq!(diff_totals(&choice.apply), (3, 1));
    }

    fn project(id: &str, canonical: &str) -> Project {
        Project { id: id.to_owned(), canonical: canonical.to_owned(), ..Default::default() }
    }

    #[test]
    fn fleet_main_dir_comes_from_the_project_canonical_folder() {
        let projects = vec![
            project("proj_lane", r"C:\work\harbor-lane-1"),
            project("proj_harbor", r"C:\work\harbor"),
            project("proj_empty", "  "),
        ];
        assert_eq!(main_dir_for_project(&projects, "proj_harbor").as_deref(), Some(r"C:\work\harbor"));
        assert_eq!(main_dir_for_project(&projects, "proj_lane").as_deref(), Some(r"C:\work\harbor-lane-1"));
        assert_eq!(main_dir_for_project(&projects, "proj_missing"), None);
        assert_eq!(main_dir_for_project(&projects, "proj_empty"), None);
        assert_eq!(main_dir_for_project(&projects, ""), None);
        assert_eq!(main_dir_for_project(&[], "proj_harbor"), None);
    }

    #[test]
    fn fleet_removal_dirs_never_include_main_or_winner() {
        let dirs = vec![
            r"C:\work\harbor".to_owned(),
            "c:/work/HARBOR-WINNER/".to_owned(),
            r"C:\work\harbor-lane-1".to_owned(),
            "c:/work/harbor-lane-2".to_owned(),
            r"C:\WORK\HARBOR-LANE-1".to_owned(),
            String::new(),
        ];
        let kept = removal_dirs(&dirs, &[r"c:\work\harbor", "C:/work/harbor-winner"]);
        assert_eq!(kept, vec![r"C:\work\harbor-lane-1", "c:/work/harbor-lane-2"]);
        assert!(same_path(r"C:\work\harbor\", "c:/work/HARBOR"));
        assert!(!same_path("", "c:/work/harbor"));
        assert!(!same_path("c:/work/harbor", "c:/work/harbor-lane-1"));
    }

    // Temporary git repositories for the rules that touch a real folder.

    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::atomic::{AtomicU32, Ordering};

    static TEST_COUNTER: AtomicU32 = AtomicU32::new(0);

    struct TempRepo {
        base: PathBuf,
    }

    impl TempRepo {
        fn main_dir(&self) -> PathBuf {
            self.base.join("main")
        }

        fn lane_dir(&self) -> PathBuf {
            self.main_dir().join("lane")
        }
    }

    impl Drop for TempRepo {
        fn drop(&mut self) {
            // The lane worktree lives inside the main folder, so removing
            // the whole base removes both and their git metadata together.
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    fn git_cmd() -> Command {
        let mut command = Command::new("git");
        // CREATE_NO_WINDOW, so no console window flashes on Windows.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        command
    }

    fn git_output(dir: &Path, args: &[&str]) -> String {
        let output = git_cmd()
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap_or_else(|error| panic!("could not run git {args:?}: {error}"));
        assert!(output.status.success(), "git {args:?} failed: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// A main folder with `tracked.txt` and `other.txt` committed, plus a
    /// lane worktree of the same commit beside it.
    fn temp_repo() -> TempRepo {
        let next = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let base = std::env::temp_dir().join(format!("banyan-fleet-race-test-{}-{next}", std::process::id()));
        let repo = TempRepo { base };
        let main = repo.main_dir();
        std::fs::create_dir_all(&main).expect("create the test main folder");
        git_output(&main, &["init", "-b", "main"]);
        git_output(&main, &["config", "core.autocrlf", "false"]);
        git_output(&main, &["config", "user.email", "fleet-tests@example.invalid"]);
        git_output(&main, &["config", "user.name", "Fleet Tests"]);
        std::fs::write(main.join("tracked.txt"), "one\ntwo\nthree\n").expect("write tracked.txt");
        std::fs::write(main.join("other.txt"), "alpha\nbeta\n").expect("write other.txt");
        std::fs::write(main.join("gone.txt"), "bye\n").expect("write gone.txt");
        git_output(&main, &["add", "-A"]);
        git_output(&main, &["commit", "-m", "start"]);
        git_output(&main, &["worktree", "add", "lane"]);
        repo
    }

    fn lane_patch(lane: &Path) -> String {
        git_output(lane, &["add", "-A"]);
        git_output(lane, &["diff", "--cached"])
    }

    #[test]
    fn fleet_clean_merge_applies_in_the_main_folder() {
        let repo = temp_repo();
        let main = repo.main_dir();
        let lane = repo.lane_dir();
        std::fs::write(lane.join("tracked.txt"), "one\nTWO\nthree\n").expect("edit tracked.txt in the lane");
        let patch = lane_patch(&lane);
        apply_patch(&main.display().to_string(), &patch).expect("a clean patch applies");
        assert_eq!(
            std::fs::read_to_string(main.join("tracked.txt")).expect("read merged tracked.txt"),
            "one\nTWO\nthree\n"
        );
    }

    #[test]
    fn fleet_merge_creates_new_files_and_deletes_removed_ones() {
        let repo = temp_repo();
        let main = repo.main_dir();
        let lane = repo.lane_dir();
        std::fs::write(lane.join("new.txt"), "fresh\n").expect("write new.txt in the lane");
        std::fs::remove_file(lane.join("gone.txt")).expect("delete gone.txt in the lane");
        let patch = lane_patch(&lane);
        apply_patch(&main.display().to_string(), &patch).expect("new and deleted files apply");
        assert_eq!(std::fs::read_to_string(main.join("new.txt")).expect("read new.txt"), "fresh\n");
        assert!(!main.join("gone.txt").exists(), "gone.txt must be deleted in the main folder");
    }

    #[test]
    fn fleet_conflicting_merge_leaves_the_main_folder_untouched() {
        let repo = temp_repo();
        let main = repo.main_dir();
        let lane = repo.lane_dir();
        // The lane changes `tracked.txt` and also makes a clean change to
        // `other.txt`. The main folder changed `tracked.txt` too, so the
        // whole patch must be refused and nothing may be half applied.
        std::fs::write(lane.join("tracked.txt"), "one\nlane two\nthree\n").expect("edit tracked.txt in the lane");
        std::fs::write(lane.join("other.txt"), "alpha\nLANE BETA\n").expect("edit other.txt in the lane");
        let patch = lane_patch(&lane);
        std::fs::write(main.join("tracked.txt"), "one\nmain two\nthree\n")
            .expect("edit tracked.txt in the main folder");
        let result = apply_patch(&main.display().to_string(), &patch);
        assert!(result.is_err(), "a conflicting patch must be refused: {result:?}");
        assert_eq!(
            std::fs::read_to_string(main.join("tracked.txt")).expect("read tracked.txt in the main folder"),
            "one\nmain two\nthree\n",
            "the main folder keeps its own edit"
        );
        assert_eq!(
            std::fs::read_to_string(main.join("other.txt")).expect("read other.txt in the main folder"),
            "alpha\nbeta\n",
            "the clean part must not be half applied"
        );
    }
}
