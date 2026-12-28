# Lab notes: reading code and git

Optional tools for judging code that agents wrote. The usage limit stopped this work at about 19:18 UTC on 28 December, so
only the shared base is finished. The 14 tools on it are half done.

- `claude/native-lab-code`: the finished base, commit `c37673de`, on top of `5fcc0b8cc5`.
- `claude/native-lab-code-wip`: the half-done tools. Each is one commit directly on the base, so one can be cherry-picked without
  the others. The branch as a whole does not build, because three of the tools do not.

## Finished

### The Reading tab (`c37673de`)

Holds the tools. They share one repository, one set of changes and one open file. The client crate can now read a local
repository with the person's own git, hold a diff as data, and make a small real repository for `--demo` and the tests.

- Switches: Settings, Reading. The tab stays hidden while every tool is off. On its own this commit has no tools, so the page is empty.
- Hooks: a few lines in `shell.rs`, `state.rs`, `settings.rs` and `views/settings.rs`. `.gitattributes` lets git keep both sides
  when two tools register themselves.
- Tests: client and scene all pass. In the app 43 pass and 2 fail, `theme::tests::hex_round_trips_and_rejects_junk` and
  `map::city::tests::only_sides_that_face_the_camera_are_drawn`. Both are in files this work did not touch.
- Clippy with `-D warnings` already fails on `5fcc0b8cc5` with Rust 1.101 on Linux. This commit adds no findings.
- Looked at on Linux, with a throwaway tool in dark and the settings page in light.

## Half done, most promising first

The tests named are each tool's own, in the client crate, run once after the stop. No tool was linted or tried by hand, and only
History was ever drawn. "Builds" means `cargo check -p banyan-app` passes. What each was doing at the stop is read from its files.

| Tool | Commit | What it is for | State at the stop | Left |
| --- | --- | --- | --- | --- |
| Compare | `e4004c0` | A diff that sets aside moved code and spacing, and says how many lines are left to read | Logic and view written. Builds, tests pass | Pictures, checking by hand, clippy |
| Conflicts | `316d411` | Both sides of a merge conflict, with the commits they came from and a choice per conflict | Logic and view written. Builds, tests pass | Pictures, checking by hand, clippy |
| History | `475994e` | Blame and commits of a file, and which agent wrote lines that are not committed | Logic and view written. Builds, tests pass. Was being checked in pictures | Light and small window, clippy |
| Places | `a325a85` | Worktrees, branches, stashes and commits no branch holds, with careful actions | Logic and view written. Builds, tests pass, its git actions included | Pictures, checking by hand, clippy |
| Spot checks | `e938379` | Skipped tests, swallowed errors, new packages, secrets, leftover debug output | Rules written, 1 test fails (a false alarm for secrets) | That fix, the view |
| Reading order | `2421b5f` | Riskiest and most used files first, with the reason | Logic written, tests pass | The view |
| Said and done | `87f02cd` | What agents said against the diff and their own test runs | Logic written, 2 tests fail | Those fixes, the view |
| Functions | `4f12c04` | Changed signatures and the callers that did not change | Logic written, 1 test fails | That fix, the view |
| Tests | `706e04a` | Which tests name each changed function | Logic and view written. Builds, 1 test fails (Python and Go) | That fix, pictures |
| Read | `2fa730b` | Code viewer with folding, outline and marks for changed lines | Logic and view written. Does not build (1 error), 1 speed test fails | Those fixes, pictures |
| Split | `af78107` | Cuts one change into several commits | Logic and view written. Tests pass, the view does not build (1 error) | That fix, pictures, a careful review because it writes commits |
| Already written | `7d9e129` | New code that repeats code the repository has | Logic and view written. Builds, 1 test fails | That fix, pictures |
| Loose ends | `b28465c` | New code nothing uses, packages nothing imports, stubs | Logic written, 4 tests fail | Those fixes, the view |
| Summary | `6aa9fc3` | Commit and pull request text from the real diff | Logic and view written. The view does not build, 1 test fails | Those fixes, pictures |

Compare, Conflicts, History and Places come first because they build, their tests pass and they already have a view.
Cargo stops at the first failing test file, so where a test fails, later test files did not run.
Compare helps with every review. Spot checks and Reading order are next: both would be useful daily and lack mainly a view.

Nothing was only planned. Every idea that was started has code.
