# Prompt tools

A tab beside the stage for writing prompts, and tools that plug into it. Everything is off by default.
Work stopped when the usage limit was hit, about 19:13 UTC on December 28.

- Finished work: branch `claude/native-lab-prompt`, off `5fcc0b8cc5`.
- Half-done work: branch `claude/native-lab-prompt-wip`, which holds every tool, one commit each.

To switch it on: Settings, Behaviour, Prompt desk. Its own switches appear under it. Ctrl+Shift+D opens the desk.
To take one tool, cherry-pick the desk commit first, then that tool's commit. Tools share no files with each other.
Library and Playbook also need `76dee42`.

## What was checked

After the stop, all of the tools were built together and the client and scene tests were run. Six tests fail, in Check (2), Project rules (2), From an error (1) and Layout sketch (1).
Two older failures in the app's own tests (`theme` hex parsing and `map/city`) are there without this work too.
Every tool opened in the demo without a crash, in dark, at 1440x900: [picture](lab/prompt-tools.png). Only Prompt desk and Brief were also looked at in light.
Nothing here was tried against a live server.
Clippy still has ten small warnings and ten files need `cargo fmt` on the half-done branch. Finished commits are clean.

## Finished

### Prompt desk
A draft for every session, kept as a plain file. Put in chat moves it to the chat input, and you press Send there.
Commit `09dd635`. Setting `prompt_desk`.
Missing: at 900x600 the Prompts tab is pushed out of the tab row, so use the shortcut.

### Brief
A form that becomes one clear prompt, reads an existing draft back into the form, and follows up on the checks that are not met. 12 of 12 tests pass.
Commit `747445b`. Tool id `brief`. [Picture](lab/prompt-brief.png).
Missing: file search was not tried against a live server.

## Half done, most promising first

### Answer in points
Lists what the agent's last message proposed, with Yes, No, Change or a comment beside each, and writes one tidy reply.
Commit `813aede` on the wip branch. Tool id `reply`. Tests passing: 16 of 16.
When it stopped: Checking it against pictures.
Left: Look at it in light and at 900x600, try a long message.

### Check
Points out what a prompt leaves open (no file, no way to tell it is done, vague words), with a fix to press. Rules only, no model.
Commit `b61495a` on the wip branch. Tool id `check`. Tests passing: 12 of 14.
When it stopped: Tuning rules against sample prompts. It had not been looked at.
Left: Two failing tests: some prompts that should be told are not, and one contradiction rule is wrong.

### Add context
Picks lines of a file, pieces of a diff or command output, shows the size of each, stops at likely secrets.
Commit `97a12c6` on the wip branch. Tool id `context`. Tests passing: 21 of 21.
When it stopped: Taking its last pictures.
Left: Try against a live server. Only compiled against file search, file reading and the diff call.

### Split
Turns a list into one task per agent, shows each as it would be sent, warns when two name the same file.
Commit `baa46fd` on the wip branch. Tool id `split`. Tests passing: 26 of 26.
When it stopped: Fixing what the pictures showed.
Left: The empty screen's text runs off the side. Starting real agents was never tried.

### Library
Saved prompts with named blanks, per project or shared, also saved as a slash command.
Commit `cc2bde3` on the wip branch. Tool id `library`. Tests passing: 13 of 13.
When it stopped: It had not built yet. Two wrong icon names, fixed since.
Left: Nothing past the first screen has been tried.

### Next prompts
Suggests what to say next from what happened, such as a command that failed or edits with no test run. Rules only.
Commit `51585f0` on the wip branch. Tool id `followups`. Tests passing: 22 of 22.
When it stopped: Checking it against pictures.
Left: Only the waiting screen is in the sheet.

### Hand over
Sums up a long session as a brief for a new one: asked, done, failed, decided, open.
Commit `e2ea879` on the wip branch. Tool id `handoff`. Tests passing: 17 of 17.
When it stopped: First pictures were just starting.
Left: Text from subagents runs past the edge. Not formatted.

### Up next
Lines up prompts for when the agent finishes. Nothing goes without a press.
Commit `e067d51` on the wip branch. Tool id `outbox`. Tests passing: 9 of 9.
When it stopped: Checking it against pictures.
Left: Try the server's own queue against a live server.

### History
Every prompt you sent, how it went, search, use again.
Commit `f34bc10` on the wip branch. Tool id `history`. Tests passing: 10 of 10.
When it stopped: Taking its last pictures.
Left: Load more was not tried live. Only sessions opened since the start are searched.

### Compare
Two prompts with the words that differ, and what each led to: time, cost, tools, files.
Commit `21ad585` on the wip branch. Tool id `compare`. Tests passing: 5 of 5.
When it stopped: Taking its last pictures.
Left: Totals are added up from messages.

### From an error
Turns a pasted stack trace or compiler output into a prompt with the code around your own frames.
Commit `5edb708` on the wip branch. Tool id `trace`. Tests passing: 12 of 13.
When it stopped: Fixing the parser.
Left: One failing test on its own example. The empty screen's text runs off the side.

### Files that fit
Suggests which files the prompt is about, and what could break.
Commit `08e5e55` on the wip branch. Tool id `files`. Tests passing: 13 of 13.
When it stopped: It had built and was not looked at yet.
Left: Try with a real code graph.

### Standing lines
Sentences you often add, as switches, with named sets.
Commit `16e1a97` on the wip branch. Tool id `lines`. Tests passing: 11 of 11.
When it stopped: Splitting its view into two files.
Left: Pictures in light and small, a real project folder.

### Project rules
Shows the AGENTS.md rules sent before the prompt, and where the draft repeats or goes against them.
Commit `e51f320` on the wip branch. Tool id `rules`. Tests passing: 9 of 11.
When it stopped: It had not been looked at.
Left: Two failing tests: the order of the files, and finding lines that go against a rule.

### Word list
The project's own words and what they mean, added when the prompt uses them.
Commit `e05a52b` on the wip branch. Tool id `terms`. Tests passing: 11 of 11.
When it stopped: It had built and was not looked at yet.
Left: Clicking through it.

### Tidy up
Makes pasted logs smaller with nine steps you can switch.
Commit `b7c84f4` on the wip branch. Tool id `tidy`. Tests passing: 25 of 25.
When it stopped: Speeding up one step.
Left: One test takes 14 seconds without optimisation. Go and C++ traces stay whole.

### Playbook
A saved list of prompts that run one after another.
Commit `d3f2f48` on the wip branch. Tool id `playbook`. Tests passing: 9 of 9.
When it stopped: It had not built yet.
Left: Queueing was never tried live. Overlaps with Up next.

### Scratchpad
Notes per project that go into the prompt line by line.
Commit `02dbdc7` on the wip branch. Tool id `scratch`. Tests passing: 14 of 14.
When it stopped: It had just built for the first time.
Left: Clicking through it. Not formatted.

### Versions
Earlier versions of the draft, with what changed.
Commit `efe5ac3` on the wip branch. Tool id `versions`. Tests passing: 7 of 7.
When it stopped: Taking its last pictures.
Left: Keeps versions only once it has been opened.

### Layout sketch
Draw boxes, get a text sketch of a screen layout.
Commit `b03e367` on the wip branch. Tool id `sketch`. Tests passing: 20 of 21.
When it stopped: It had just built for the first time.
Left: One failing test on naming positions. Drawing was never tried.

### Point at a picture
Numbered marks on a screenshot, as text for the prompt.
Commit `c1ac5d9` on the wip branch. Tool id `picture`. Tests passing: 7 of 7.
When it stopped: It had just built for the first time.
Left: Marking was never tried. Not formatted.

Why the first four lead: they save the most rework. Answer in points and Check work on every prompt, Add context gives an agent exact facts, and Split is the way to give several agents work at once.

Only planned: none. Every idea that was planned has code.
