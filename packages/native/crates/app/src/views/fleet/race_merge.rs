//! Merging the winning lane into the main folder, and removing the other
//! lanes. Shared by the race board in `race_board`.

use banyan_client::Id;
use gpui_kit::component::WindowExt;
use gpui_kit::{App, Context, Window};

use super::Fleet;
use super::race;
use super::race_view::MergePreview;

impl Fleet {
    pub(super) fn prepare_merge(&mut self, race_id: String, cx: &mut Context<Self>) {
        let Some(winner) = self.winners.get(&race_id).cloned() else { return };
        if let Some(demo) = &self.demo_race {
            if let Some(winner_ix) = demo.winner {
                let diffs = demo.lanes.get(winner_ix).map_or_else(Vec::new, |lane| lane.diffs.clone());
                let project = self.active_project(cx);
                let main_dir = self.main_dir_for(&project, cx).unwrap_or_default();
                self.merge_preview = Some(MergePreview {
                    race_id: race_id.clone(),
                    winner: Id::from("demo-winner"),
                    main_dir,
                    choice: race::choose_merge_files(&diffs, &[]),
                });
                cx.notify();
            }
            return;
        }
        let Some(local) = self.races.iter().find(|race| race.id == race_id) else { return };
        // Resolve the main folder again from the project list, and never
        // merge into a lane's own folder.
        let main_dir = self.main_dir_for(&local.project, cx).unwrap_or_else(|| local.main_dir.clone());
        if main_dir.trim().is_empty() {
            self.notice("Main folder not found for this project, so the merge cannot start.", cx);
            return;
        }
        if local.lanes.iter().any(|lane| race::same_path(&main_dir, &lane.dir)) {
            self.notice("Main folder is also a folder of this run, so the merge was stopped.", cx);
            return;
        }
        let main_for_test = main_dir.clone();
        let fleet = cx.weak_entity();
        let race_for = race_id.clone();
        self.state.update(cx, |state, cx| {
            let winner2 = winner.clone();
            let main2 = main_for_test.clone();
            state.call_then(
                "check your folder",
                cx,
                move |api| api.vcs_status(&main2),
                move |state, files, cx| {
                    let changed: Vec<String> = files.iter().map(|file| file.file.clone()).collect();
                    let fleet2 = fleet.clone();
                    let race2 = race_for.clone();
                    let winner_req = winner2.clone();
                    state.call_then(
                        "load the winner changes",
                        cx,
                        move |api| api.session_diff(&winner_req, None, None, None),
                        move |_, diffs, cx| {
                            let stored = diffs.clone();
                            let choice = race::choose_merge_files(&diffs, &changed);
                            let main_dir = main_for_test.clone();
                            fleet2
                                .update(cx, |fleet, cx| {
                                    fleet.merge_preview = Some(MergePreview {
                                        race_id: race2.clone(),
                                        winner: winner2.clone(),
                                        main_dir,
                                        choice,
                                    });
                                    fleet.diffs.insert(winner2.clone(), stored);
                                    cx.notify();
                                })
                                .ok();
                        },
                    );
                },
            );
        });
    }

    pub(super) fn confirm_merge(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(preview) = &self.merge_preview else { return };
        if preview.main_dir.trim().is_empty() && self.demo_race.is_none() {
            self.notice("Main folder not found for this project, so the merge cannot start.", cx);
            return;
        }
        let mut text = format!("Into {}:\nThese files will change:\n", preview.main_dir);
        for file in &preview.choice.apply {
            text.push_str(&format!("+{} -{} {}\n", file.additions, file.deletions, file.file));
        }
        for (file, reason) in &preview.choice.skipped {
            text.push_str(&format!("Skipped {file}: {reason}\n"));
        }
        let fleet = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let fleet = fleet.clone();
            alert
                .title("Merge into the main folder?")
                .description(text.clone())
                .cancel_text("Cancel")
                .show_cancel(true)
                .ok_text("Apply merge")
                // `update`, not `update_in`: during dialog dispatch the app
                // has no current window for this entity, so update_in fails.
                .on_ok(move |_, _, app| {
                    fleet.clone().update(app, |fleet, cx| fleet.do_merge(cx)).ok();
                    true
                })
        });
    }

    pub(super) fn do_merge(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.merge_preview.take() else { return };
        if self.demo_race.is_some() {
            self.notice("Demo mode: nothing was merged into the main folder.", cx);
            cx.notify();
            return;
        }
        if preview.main_dir.trim().is_empty() {
            self.notice("Main folder not found for this project, so the merge was stopped.", cx);
            cx.notify();
            return;
        }
        let in_lane = self
            .races
            .iter()
            .find(|race| race.id == preview.race_id)
            .is_some_and(|race| race.lanes.iter().any(|lane| race::same_path(&preview.main_dir, &lane.dir)));
        if in_lane {
            self.notice("Main folder is also a folder of this run, so the merge was stopped.", cx);
            cx.notify();
            return;
        }
        let patch = race::merge_patch(&preview.choice.apply);
        if patch.trim().is_empty() {
            self.notice("There is nothing to merge.", cx);
            cx.notify();
            return;
        }
        let main_dir = preview.main_dir.clone();
        cx.notify();
        let job = cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { race::apply_patch(&main_dir, &patch) }).await;
            this.update(cx, |fleet, cx| match result {
                Ok(()) => fleet.notice("Merge applied in the main folder.", cx),
                Err(error) => fleet.notice(format!("Merge did not apply: {error}"), cx),
            })
            .ok();
        });
        job.detach();
    }

    pub(super) fn removal_dirs_for(&self, race_id: &str, cx: &App) -> Vec<String> {
        let Some(winner) = self.winners.get(race_id).cloned() else { return Vec::new() };
        let Some(local) = self.races.iter().find(|race| race.id == race_id) else { return Vec::new() };
        // Without the winner's folder nothing would protect it, so nothing may be removed.
        let Some(winner_dir) = local
            .lanes
            .iter()
            .find(|lane| lane.session.as_ref() == Some(&winner))
            .map(|lane| lane.dir.clone())
            .filter(|dir| !dir.trim().is_empty())
        else {
            return Vec::new();
        };
        let fresh_main = self.main_dir_for(&local.project, cx).unwrap_or_default();
        let dirs: Vec<String> = local.lanes.iter().map(|lane| lane.dir.clone()).collect();
        let protected: Vec<&str> = vec![local.main_dir.as_str(), fresh_main.as_str(), winner_dir.as_str()];
        race::removal_dirs(&dirs, &protected)
    }

    pub(super) fn confirm_remove_worktrees(&self, race_id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.demo_race.is_some() {
            let fleet = cx.weak_entity();
            window.open_alert_dialog(cx, move |alert, _, _| {
                let fleet = fleet.clone();
                let race_id = race_id.clone();
                alert
                    .title("Remove the other folders of this run?")
                    .description("Demo mode: no folders will be removed.")
                    .cancel_text("Cancel")
                    .show_cancel(true)
                    .ok_text("Remove folders")
                    .on_ok(move |_, _, app| {
                        fleet.clone().update(app, |fleet, cx| fleet.remove_other_worktrees(&race_id, cx)).ok();
                        true
                    })
            });
            return;
        }
        let dirs = self.removal_dirs_for(&race_id, cx);
        if dirs.is_empty() {
            self.notice("No other folders to remove.", cx);
            return;
        }
        let mut text = String::from("These folders will be removed and any changes in them will be lost:\n");
        for dir in &dirs {
            text.push_str(&format!("\n{dir}"));
        }
        text.push_str("\n\nThe winner folder and your main folder will stay.");
        let fleet = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let fleet = fleet.clone();
            let race_id = race_id.clone();
            alert
                .title("Remove the other folders of this run?")
                .description(text.clone())
                .cancel_text("Cancel")
                .show_cancel(true)
                .ok_text("Remove folders")
                .on_ok(move |_, _, app| {
                    fleet.clone().update(app, |fleet, cx| fleet.remove_other_worktrees(&race_id, cx)).ok();
                    true
                })
        });
    }

    pub(super) fn remove_other_worktrees(&self, race_id: &str, cx: &mut Context<Self>) {
        if self.demo_race.is_some() {
            self.notice("Demo mode: no folders were removed.", cx);
            return;
        }
        // Filter again here, right before removing, so the main folder and
        // the winner folder are never removed even if lanes changed while
        // the confirmation dialog was open.
        let dirs = self.removal_dirs_for(race_id, cx);
        if dirs.is_empty() {
            self.notice("No other folders to remove.", cx);
            return;
        }
        let Some(local) = self.races.iter().find(|race| race.id == race_id) else { return };
        let project = local.project.clone();
        let Some(api) = self.state.read(cx).api.clone() else {
            self.notice("The service is not connected, so no folders were removed.", cx);
            return;
        };
        let count = dirs.len();
        let job = cx.spawn(async move |this, cx| {
            let mut failed: Vec<String> = Vec::new();
            for dir in &dirs {
                if let Err(error) = api.remove_worktree(&project, dir, true).await {
                    failed.push(format!("{dir}: {error}"));
                }
            }
            this.update(cx, |fleet, cx| {
                if failed.is_empty() {
                    fleet.notice(format!("Removed {count} folders."), cx);
                } else {
                    fleet.notice(format!("Some folders were not removed: {}", failed.join("; ")), cx);
                }
                cx.notify();
            })
            .ok();
        });
        job.detach();
    }
}
