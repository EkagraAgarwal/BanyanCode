**Important fix: your teammates' commits are safe again.** Since 26.12.7, BanyanCode fetches the git remote in the background to show teammates' branches. That fetch also moved your `origin/*` branches, so `git push --force-with-lease` could overwrite commits you had not seen. The fetch now writes to its own private refs (`refs/banyancode/`) and leaves `origin/*` alone. If you use `--force-with-lease` in a shared repository, update.

**A more accurate team view.** `banyancode team` and the edit warnings leave out branches where every commit is yours (by git email) and branches already merged, squash merges included. Deleted branches disappear.

**`--max-cost` covers background subagents.** They could keep spending after `banyancode run` had stopped at its cap. Now they are stopped with it. If a run ends below its cap while background subagents still work, they are stopped too, with a message, because nothing would enforce the cap on them any more.

**New commands.**
- `banyancode doctor` checks the install, background service, config, models and current project without changing anything. It also names `OPENCODE_*` variables that have no effect and the `BANYANCODE_*` name to use.
- `/context` shows what fills the model's context window, with the largest tool results, and suggests `/compact` when it is getting full.

**Python projects.** The code graph now follows Python imports between files, so impact, callers and covering tests work across modules.

**Clearer limits and errors.**
- A rate-limited or out-of-quota model is named, with how long to wait and which model to switch to.
- `banyancode run` prints its header once per step, not again on every retry.
- The password hint names the variable BanyanCode reads.

**TUI.**
- Dialogs and the command palette use more of a short terminal.
- The sidebar overlay no longer draws over the footer.
- Wide terminals no longer show a "MaxListenersExceeded" warning over the screen.

**Known limits:**
- Teammate branches: only pushed commits are seen, and single-branch clones see none. A squash-merged branch can stay listed for up to 3 days if the main branch later changed the same lines. People who share one git email do not see each other's branches; the view says how many it left out. Board notes and file claims stay on one machine.
- The background fetch uses your normal git credentials, so a hardware key may ask for a touch. Turn the team view off with `"banyancode_team": false`.
- `--max-cost` can overshoot by a step, because a step's cost is known only when it ends.
- Whether the covering-tests line and the default error check after edits make real models do better is not measured.
- Model access depends on your provider account and plan.
- Windows release binaries may be unsigned.
- Close BanyanCode before upgrading so an older background service does not keep serving requests.
