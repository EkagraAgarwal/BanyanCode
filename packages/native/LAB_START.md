# Getting started and demos: lab notes

Work stopped on 28 December when the usage limit ran out, at about 19:12 UTC.
Everything here is optional and off by default. Nothing was merged.

- `claude/native-lab-start`: the finished commits, on top of `native-desktop` 5fcc0b8cc5.
- `claude/native-lab-start-wip`: the same plus the half-done work, one `wip` commit per area.

## State of the -wip branch

The client crate compiles. Its tests were run once on the merged branch on Linux: 139 pass, 1 fails.
The failure is `practice::tests::a_cancelled_message_is_never_read`: stopping an agent moves the lesson to the next goal.

The app crate does not compile yet. Two errors were seen, and more may follow once they are fixed:

- `app/src/start/doctor.rs:115`: `use<>` on a function with an `impl Into` argument. Take a `SharedString` instead.
- `app/src/start/practice.rs:148`: `default_global` stays borrowed while `state.read(cx)` runs. Copy what is needed first.

So none of the half-done screens has been compiled together, tested as a whole or checked in pictures.
Clippy was not run on the merged branch.
A made-up GitLab key was taken out of the redaction test, because GitHub refused the push over it.

## Finished

| Piece | Commit | How to use it |
| --- | --- | --- |
| Base: switches in Settings, Behaviour, a start menu on F1, `--demo=<name>` | 8525fe4 | The other pieces need it. Alone it only shows an empty start menu. |
| Picture script and 24 pictures of the app, dark and light | 37dab90 | `bun script/pictures.ts`, pictures in `docs/pictures` |

The base was built and seen in the window, dark only. Its two unit tests were not run.
The pictures were looked at. The script was not run again on Windows or macOS.

## Half done, most promising first

| Idea | What was there when it stopped | What is left |
| --- | --- | --- |
| Four more demos: bug hunt, race, recovery, migration, and a fifth, steer | All written. The 7 scenario tests pass | Watch each one in the window. Take pictures |
| Practice with scripted agents | A small local server, the lesson and the bar are written. The 3 end-to-end tests pass, 1 unit test fails | Fix that test and the compile error. Walk through it in the window |
| Setup check, first-run guide, sample project | Data and all three screens are written | Fix the compile error. Try it with and without a service. Read the change to `discovery.rs` |
| Demo picker, playback bar, session recorder | Clock, file format, redaction and screens are written | Compile. Check that pausing draws no frames. Read the redaction code before anyone shares a file |
| Help panel, hints, first things to try, legend | All four screens are written | Compile. Check that they don't cover each other |
| User guide, shortcuts, troubleshooting, what's new | Three pages, `NEWS.md` and its screen are written | Check the pages against the app. Compile the screen |
| Presenter mode, guided tour, session as a web page | All three are written | Compile. Check that presenter mode puts settings back. Open a saved page in a browser |

## Only planned

- Landing page draft: no file was saved.
