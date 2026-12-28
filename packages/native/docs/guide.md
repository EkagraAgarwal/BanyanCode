# Using BanyanCode Native

BanyanCode Native is a desktop window for BanyanCode, a coding agent that works in your project folder.
You write what you want, agents read and change your files, and you review the result before you commit it.

This guide starts at nothing and ends with a pull request.
It describes version 0.1.0, a preview. What is missing is in [one list](#not-ready-yet).

- [Look around first](#look-around-first)
- [What you need](#what-you-need)
- [Open a project](#open-a-project)
- [Start a session](#start-a-session)
- [The chat](#the-chat)
- [Permissions and questions](#permissions-and-questions)
- [The grove](#the-grove)
- [The code map](#the-code-map)
- [Review the changes](#review-the-changes)
- [Commit, push, pull request](#commit-push-pull-request)
- [The session list](#the-session-list)
- [The command palette](#the-command-palette)
- [Settings](#settings)
- [Notifications](#notifications)
- [Not ready yet](#not-ready-yet)

Also: [all shortcuts](shortcuts.md) and [troubleshooting](troubleshooting.md).
On a Mac, press Cmd where this guide says Ctrl.

## Look around first

You can try the app without BanyanCode, a model or a project.

```sh
banyancode-desktop --demo
```

The demo plays a session that was written in advance. A lead agent and its helpers add passkey sign-in to a made-up project called harbor.
After about 16 seconds one of them asks for permission. The script answers for you, so just watch.

You can click everything, but some things do nothing in the demo:

- Permission and question buttons say "not available in the demo".
- A message gets a scripted reply that says so. After **New session** there is no reply at all.
- Undo in the review page only marks the change. Checks, commit, push and pull requests do not run.

The project's files do not exist on your disk.

## What you need

- **BanyanCode itself.** The app is only the window. The work is done by a background service that comes with the command line tool:

  ```sh
  npm install -g banyancode
  ```

- **A model.** The app has no sign-in page for model providers. Connect one from a terminal:

  ```sh
  banyancode auth login
  ```

- **git**, to undo single changes, commit and push. **gh**, the GitHub command line tool, only to open pull requests.

Windows is the system the app is tested on. Linux and macOS get a compile check only, so expect rough edges there.

To get the app, use a packaged archive if you were given one, or build it. With [Rust](https://rustup.rs) installed, run this in `packages/native`:

```sh
cargo run -p banyan-app -- --demo
```

The first build takes a while. Leave out `-- --demo` to open the real thing.
This guide calls the program by its name, `banyancode-desktop`. After a build it is in `target/debug`.

### How the app finds the service

You do not have to start anything. When the app opens, it does this:

1. It reads `banyancode/service.json` in your state folder. That is `~/.local/state` on every system, Windows too, unless `XDG_STATE_HOME` says otherwise. The running service writes this file.
2. If nothing answers, it looks for `banyancode` on your `PATH`, runs `banyancode service start`, and waits up to 30 seconds.
3. The bar under the title says what it is doing. When the bar is gone and the title bar says **Ready**, you are connected.

If it says **Not connected**, the bar tells you why. Look that sentence up in [troubleshooting](troubleshooting.md).

Two variables point the app at a server you chose, and then it does not start one:
`BANYANCODE_SERVER_URL` (must start with `http://`) and `BANYANCODE_SERVER_PASSWORD`.

These commands help when you want to look for yourself:

| Command | What it does |
| --- | --- |
| `banyancode service status` | Prints the address, or `stopped`. |
| `banyancode service start` | Starts it. |
| `banyancode service restart` | Restarts it. |
| `banyancode service stop` | Stops it. |
| `banyancode doctor` | Checks the install, the service, the models and the project. Changes nothing. |

## Open a project

Give the folder when you start the app:

```sh
banyancode-desktop path/to/project
```

Without a folder, it uses the one you started it from. If you opened the app with a double-click, that is probably not your project, so choose it in the window.

To choose or change it in the window, click the folder name at the top left. Pick a project from the list, or **Open folder...**.
Opening a session from another project also switches to that project's folder.

## Start a session

A session is one conversation with an agent, about one task.

1. Press **New session**, or `Ctrl+N`. The chat asks "What should we work on?" and shows the folder it will work in. Check that it is the right one.
2. Under the message box, pick a model and an agent, or leave both on default. An agent here is a way of working that BanyanCode knows, such as one that plans first.
3. Write the task and press `Enter`.

The session now shows in the list on the left. A first task that shows most of the app:

> Read this project and tell me what it does. Then fix one small thing you find, and run the tests.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="pictures/sessions-dark.png">
  <img src="pictures/sessions-light.png" alt="The session list on the left, with sessions grouped by day and one marked Needs you">
</picture>

## The chat

The panel on the right is the conversation.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="pictures/chat-dark.png">
  <img src="pictures/chat-light.png" alt="The chat panel, with an answer, a folded thought, single steps and a card for a helper agent">
</picture>

What you see in it:

- **Your messages** on the right side, answers on the left.
- **Steps**, one line each, such as "Edited session.ts" with the lines added and removed. Click a line to see the command and its output, or the exact change. Reads and searches in a row fold into one line, "Read 6 files, searched 2 times".
- **Thought for 4s** is the model's reasoning. Click to unfold it.
- **Cards** are helper agents, called subagents. A card shows the task and the last step. Click it to read that agent's own chat. **Lead**, at the top, brings you back.
- **A line at the end of each turn**, such as "Done · 3m 5s · $0.26 · 4 files changed". Click it for the file names.

The title bar adds up the open session: how many agents work, what it cost, and how much of the model's context is used.

### Writing a message

- `Enter` sends, `Shift+Enter` starts a new line.
- `@` finds a file and attaches it. Type part of the name, then `Enter`.
- `/` as the first character lists the commands. Which ones you get depends on your BanyanCode setup.
- Drop files on the box, or paste an image, to attach them.

### While the agent works

- **Steer.** Send a message as usual. The agent reads it before its next step.
- **Queue.** Turn on **Queue for after** first. The message then waits until the agent is done.
- Until the agent takes a message, it shows above the box as "Steering" or "Queued", with **Cancel**.
- **Stop.** Press **Stop**, or `Esc` with an empty box. Files that were already changed stay changed.

All of this goes to the agent whose chat is showing. Check the header if you opened a helper.

### Going back

Move the mouse over one of your own messages:

- **Copy** copies the text.
- **Fork from here** starts a second session from that point. The first one stays as it is.
- **Go back to here** hides that message and everything after it, and puts the files back as they were. A bar then offers **Keep**, to make it final, and **Undo**, to return.

## Permissions and questions

An agent asks before it does something your BanyanCode settings do not allow by themselves. The request shows above the message box, and the session is marked "Needs you".

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="pictures/permission-dark.png">
  <img src="pictures/permission-light.png" alt="A permission request in the chat with the exact command and the buttons Allow once, Always allow, Deny with a reason and Deny">
</picture>

Read the command in the box, then choose:

- **Allow once** covers this request only.
- **Always allow** also covers later requests of the same kind.
- **Deny** refuses. The agent goes on without it.
- **Deny with a reason** opens a field first. Write why, then press **Deny**. The agent reads your reason.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="pictures/question-dark.png">
  <img src="pictures/question-light.png" alt="A question from an agent with answers to pick and the buttons Submit and Skip">
</picture>

A question works the same way. Pick an answer, or write your own where there is a field, then press **Submit**. **Skip** sends no answer.

Requests show one at a time. "1 more waiting" under it means there is another behind it. Helper agents ask here too, so you do not have to open their chat.

## The grove

**Grove** (`Ctrl+1`) draws the open session as a tree.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="pictures/grove-dark.png">
  <img src="pictures/grove-light.png" alt="The open session as a tree of cubes, with a label on every helper agent and smaller trees around it">
</picture>

- **The trunk** is the lead agent, the one you talk to. **Each limb** is a helper agent, with a label.
- **The label** says what the agent does now, "Needs your answer", "Done" with the number of steps, or "Failed".
- **The coloured cubes** are steps. Move the mouse over one to read it, such as "Edited session.ts".
- **An amber limb** waits for you.
- **A root hanging from a limb** means that agent has finished.
- **The small trees** are your other sessions, up to six. Click one to open it.

A small task may need no helpers. Then the tree has no labels, only a trunk and its cubes.

Click a limb or its label to show that agent's chat. Click it again to go back to the lead.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="pictures/agent-dark.png">
  <img src="pictures/agent-light.png" alt="One helper agent picked in the tree, with its own chat on the right">
</picture>

Drag to turn the tree, scroll to zoom, double-click to fit it again. The two buttons at the bottom right switch turning on and off, and fit the tree.

## The code map

**Code map** (`Ctrl+2`) shows every file of the project as a block.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="pictures/map-dark.png">
  <img src="pictures/map-light.png" alt="Every file as a block on the plate of its folder, with two agents floating over the files they work on">
</picture>

- **A plate** is a folder. **A block** is a file. The more files use it, the taller it is.
- **Lines** join files that use each other.
- **A block that lights up** was just read or changed by an agent. The working agents float over the file they touched last.
- **A green roof** marks a file that this session changed.

The first time, a project may say "No code map yet". Press **Build the map**. This can take a while in a large project.

Click a block to see how many files use it, and which. **Ask about this file** puts the file in the message box. **Open in editor** opens it with the program your system uses for that kind of file.

Press `/` to find a file by name. Select one file and `Shift` and click another to see how they are connected.

### What can break

Press **What can break** before you accept a change. It marks the files that changed, then everything that depends on them: directly (1 step), through one other file (2 steps), or through two (3 steps). The numbers are at the bottom left.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="pictures/map-impact-dark.png">
  <img src="pictures/map-impact-light.png" alt="The code map with changed files marked and arcs to every file that depends on them">
</picture>

A high number does not mean something is broken. It tells you where to look and what to test.

## Review the changes

**Review** (`Ctrl+4`) shows what changed on disk. Agents edit your real files as they work, so nothing here waits to be applied. You decide what stays.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="pictures/review-dark.png">
  <img src="pictures/review-light.png" alt="The review page with the changed files on the left, the changes on the right, and the commit row below">
</picture>

Choose at the top what to compare:

- **This session:** what this session changed.
- **Not committed:** everything in the folder since the last commit, yours too.
- **This branch:** everything on this branch compared with the default branch.

Each file is cut into changes. Every change has three buttons:

- **Keep** marks it as reviewed. It changes nothing on disk.
- **Undo** takes that change out of the file on disk. The folder must be a git repository. **Put back** returns it.
- **Ask for a change** opens a field for a comment. Comments collect at the bottom until you press **Send to agent**.

Tick a file in the list when you have seen it. If the file changes afterwards, the tick goes away.
These marks last until you close the app.

It goes quickly with the keyboard: `J` and `K` move between changes, `Y` keeps, `U` undoes, `C` comments, `V` ticks the file.

**Type check**, **Tests** and **Lint** run your project's own checks through the service. The result shows next to the button. Click a failure to jump to its line, if it is in a changed file.

## Commit, push, pull request

The row at the bottom of the review page uses your own git, with your name and your sign-in.

It commits to the branch you are on, and the app cannot make a new one yet. For a pull request, make one in a terminal first:

```sh
git switch -c my-change
```

1. **Choose the files.** A file is chosen when you ticked it, or kept every change left in it. The button then says how many, such as **Commit 3 files**.
2. **Write a message.** **Suggest** makes one from the file names. It does not use a model, so read it.
3. **Commit.** A window lists the files and the message, and waits for a yes. It commits those files whole, as they are on disk, and leaves everything else alone.
4. **Push** runs `git push -u origin HEAD`, after a yes.
5. **Open pull request** runs `gh pr create --fill --web`, after a yes. Your browser opens with the form filled in. Nothing exists until you submit it there.

What git or gh answered shows above the row.

Commit is off while you look at **This branch**, because those changes are committed already.

## The session list

- Search by title or folder at the top.
- The small button next to the project name switches between groups by day and by project.
- The dot in front shows the state. A dot at the end means the agent finished and you have not looked yet.
- Right-click a session, or use its **...** button, to rename, fork, copy the ID, archive or delete it.

Deleting removes the session and its messages for good. It asks first. Your files stay as they are.
There is no list of archived sessions in the app yet.

## The command palette

Press `Ctrl+K` and type a few letters. They do not have to be next to each other: "csvexp" finds "Add CSV export".

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="pictures/palette-dark.png">
  <img src="pictures/palette-light.png" alt="The command palette with a search field and a list of actions with their shortcuts">
</picture>

It finds actions, sessions, projects, files, models, agents and colour schemes. What you used last comes first.

- Choosing a **file** shows it in your file manager. It does not open it.
- Choosing a **model** or **agent** changes the open session.
- Move over the **colour schemes** with the arrow keys to try them. `Esc` puts yours back.

## Settings

Press `Ctrl+,`, or the wheel at the top right. Changes apply at once and are saved by themselves.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="pictures/settings-dark.png">
  <img src="pictures/settings-light.png" alt="The settings window with the light and dark modes and the colour schemes">
</picture>

- **Appearance:** light, dark or like your system, and seven colour schemes. **Edit colours** changes single colours on top of a scheme. **Save** keeps the result under a name. **Export** copies it as text to share, **Import** reads one from the clipboard.
- **Window:** lets the desktop show through. Mica needs Windows 11.
- **Text and shape:** fonts, text sizes, round corners, row height.
- **Tree and motion:** turn **Motion** off and nothing moves by itself. Until you choose, it follows your system.
- **Behaviour:** notifications, open reasoning, and which panels show.
- **Shortcuts:** the list of keys.
- **About:** the versions of the app and the service, and the settings file.

### Where settings are kept

One file, `native-desktop.json`:

| System | Folder |
| --- | --- |
| Windows | `%APPDATA%\banyancode` |
| macOS | `~/Library/Application Support/banyancode` |
| Linux | `~/.config/banyancode` |

Set `BANYANCODE_DESKTOP_SETTINGS` to a file path to use another file. To start over, close the app and delete the file.
Sessions and models are not in there. They belong to the service.

### A small window

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="pictures/small-window-dark.png">
  <img src="pictures/small-window-light.png" alt="The app in a small window">
</picture>

The window goes down to 760 by 520 pixels. To make room, hide the session list with `Ctrl+B`, the chat with `Ctrl+J` and the strip at the bottom with `Ctrl+Shift+T`.

## Notifications

When another window is in front, your system tells you that:

- a session is **Done** or **Stopped with an error**,
- an agent **Needs your permission** or **Has a question for you**.

Click the notification to open that session. Helper agents stay quiet when they finish, but not when they ask.
Turn it off under **Settings**, **Behaviour**.

## Not ready yet

These are in the window at this version, but they are empty:

- **Agents** (`Ctrl+3`) shows only its name. Use the labels in the grove or the cards in the chat to follow helper agents.
- **Terminal** (`Ctrl+5`) shows only its name. Use your own terminal.
- **The time bar** under the main area shows only its name. Hide it with `Ctrl+Shift+T` to get the space back.

Known gaps in what does work:

- **The code map loads once.** After you switch to another project, or change many files, close the app and open it again to see the new map.
- **Shortcuts can stop** after you leave the code map or the review page with a shortcut. [Click the message box](troubleshooting.md#shortcuts-stop-working) to get them back.
