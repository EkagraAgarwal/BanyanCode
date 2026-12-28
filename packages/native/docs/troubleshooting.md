# Troubleshooting

Search this page for the words the app shows you. They are the headings below.
"..." stands for a part that is different each time.

- [Starting and connecting](#starting-and-connecting)
- [Something could not be done](#something-could-not-be-done)
- [Sessions and models](#sessions-and-models)
- [Code map](#code-map)
- [Review, commit and push](#review-commit-and-push)
- [No message at all](#no-message-at-all)

`banyancode doctor` checks the install, the service, the models and the project without changing them. It is a good first step for anything not listed here.

## Starting and connecting

These show in the bar under the title. **Try again** in that bar starts over, so you do not have to close the app.

### BanyanCode did not start: BanyanCode is not installed. Run npm install -g banyancode, then try again.

The app did not find `banyancode` on your `PATH`.

1. In a new terminal, run `banyancode --version`.
2. If that fails, run `npm install -g banyancode`.
3. If that works, the app was started with an older `PATH`. Close it and open it again, or start it from that terminal.

### BanyanCode did not start: The BanyanCode service did not start: ...

The reason is the last line that `banyancode service start` printed. Run it in a terminal to see the rest.

### BanyanCode did not start: The BanyanCode service did not start. Run banyancode service start to see why.

It failed without saying anything. Run that command in a terminal.

### BanyanCode did not start: The BanyanCode service did not answer within 30 seconds. Try again in a moment.

The first start on a slow machine can take longer. Press **Try again** once.
If it comes back, run `banyancode service status`:

- It prints `stopped`: run `banyancode service start` and read what it says.
- It prints an address: the service runs, but the app cannot find it. This happens with a development build of BanyanCode, which notes its address in another file than the one this app reads. Install the normal release, or set `BANYANCODE_SERVER_URL` to that address, and `BANYANCODE_SERVER_PASSWORD` if the service has a password. Then start the app again.

### BanyanCode did not start: Could not run ...

Your system refused to run the `banyancode` program at that path. Run it in a terminal to see why.

### BanyanCode did not start: No BanyanCode server answered at ... . Check BANYANCODE_SERVER_URL and the server.

You, or something on your machine, set `BANYANCODE_SERVER_URL`, so the app looks only there.
Start that server, correct the address, or remove the variable. The address must start with `http://`; `https` does not work.
The same message shows when `BANYANCODE_SERVER_PASSWORD` is wrong.

### The connection to BanyanCode dropped. Trying again on its own.

The service stopped or restarted. Wait a few seconds. Agents run in the service, not in this window, so closing or losing the window does not stop them.
If it stays, run `banyancode service status`, then `banyancode service restart`.

## Something could not be done

A message at the top right starts with "Could not" and names the action, then gives the reason.

### Could not ...: the service is not connected.

See [Starting and connecting](#starting-and-connecting). Your text is not sent later, so send it again once the title bar says **Ready**.

### Could not ...: not available in the demo.

The demo has no service behind it. Close it and start the app without `--demo`.

### Could not ...: Could not reach the BanyanCode service.

The service went away just now. Look at the bar under the title.

### Could not ...: The BanyanCode service took too long to answer.

The machine or the service is busy. Try once more, then run `banyancode service restart`. A restart stops running agents.

### Could not ...: The BanyanCode service did not accept the password.

Correct or remove `BANYANCODE_SERVER_PASSWORD` and start the app again. If you never set it, run `banyancode service restart`.

### Could not ...: The BanyanCode service sent a response this app could not read.

The app and the service do not fit together. **Settings**, **About** shows both versions. Update BanyanCode with `banyancode upgrade`, and use the newest build of this app.

### Could not search files: ...

The `@` search failed. Check that the project folder still exists, then look the reason up here.

### That file is not on this computer. Copied its path.

You picked a file in the palette that is not in the project folder. In the demo that is always so.

## Sessions and models

### No sessions yet.

The app is not connected, or this BanyanCode has no sessions. Look at the title bar first.

### The model request failed: ...

The reason comes from the model provider. Often you are not signed in or have reached a limit.
Run `banyancode auth list` to see what is connected and `banyancode auth login` to connect one, or pick another model under the message box.

### The provider failed, trying again (attempt ...)

Wait. BanyanCode tries again by itself. Click the line to read the error.

### Could not summarise the conversation

The session is close to what the model can hold, and shortening it failed. Click the line for the reason. You can go on in a new session.

### Went back. The chat and files are as they were before that message.

You pressed **Go back to here**. Press **Undo** to return, or **Keep** to make it final.

### Answer "..." first

This question needs an answer before you can press **Submit**. **Skip** leaves it.

### Nothing matches (in the model list)

The list holds only models that BanyanCode can use now. Connect a provider with `banyancode auth login`.

## Code map

### No code map yet

Press **Build the map**. From a terminal, `banyancode codegraph build` in the project folder does the same.

### Loading the code map

If it stays, look at the title bar. The map also says this while the app is not connected.

### The code map could not be loaded

The reason is below it. Press **Try again**. If it comes back, run `banyancode codegraph status` in the project folder.

### No agent has touched this file in the open session.

Not an error. The file is as it was before this session.

## Review, commit and push

### Open a session to see what it changed.

This comparison needs an open session. Pick one on the left, or switch to **Not committed**.

### This session has not edited any files yet.

Changes made another way do not count here. Look at **Not committed**.

### Could not load the changes: ...

**Not committed** and **This branch** need a git repository. Check that the project folder is in one.

### Could not undo this piece: it no longer applies to the file. ...

The file changed since the page loaded, or the folder is not in a git repository. Press the arrow button at the top ("Load the changes again"), then retry.

### Mark files as seen, or keep all their pieces, to choose what to commit.

No file is chosen. Tick the files you want in the list.

### Write a commit message first, or press Suggest.

The field at the bottom is empty.

### git was not found. Install it, or add it to the PATH, then try again.

The same can show for gh. Install [git](https://git-scm.com/downloads), or the [GitHub command line tool](https://cli.github.com) for pull requests. Close the app and open it again afterwards.

### Red text above the commit row

These are git's or gh's own words. Common ones:

- It talks about a username, a password or authentication: the app cannot answer such questions. Run `git push` once in a terminal, or `gh auth login`.
- It says that `origin` does not exist: add a remote with `git remote add origin <address>`.
- A commit hook failed: fix what it names, then commit again.

### ... is not one of the changed files.

The failure is in a file this session did not change. Open that file in your editor.

### could not run (next to a check)

Click it for the reason. The service did not find a way to run that check in this project.

## No message at all

### Shortcuts stop working

This can happen after you leave the code map or the review page with a shortcut. Click the message box, then press the shortcut again.

### The Terminal tab is cut off

The window is too narrow for all tabs. Hide the session list with `Ctrl+B` or the chat with `Ctrl+J`.

### Agents, Terminal or the time bar are empty

They are [not ready yet](guide.md#not-ready-yet).

### The code map shows another project

It loads once, when you first open it. Close the app and open it again.

### No notifications come

They come only while another window is in front. Check **Settings**, **Behaviour**, then your system's own notification settings for BanyanCode Native.

### The window is hard to read, or see-through

Open **Settings**, **Window** and set the backdrop to **Off**. Under **Appearance**, press **Reset all** to drop colours you changed, or choose **High contrast**.

### My settings are gone

A settings file that cannot be read counts as empty, so the app always opens. See [where settings are kept](guide.md#where-settings-are-kept).

### Something else

Start the app from a terminal and read what it prints. For more detail, set `RUST_LOG=info` first.
On Windows the app prints nothing to the window it was started from. In a Command Prompt, run `banyancode-desktop 2> log.txt` and open `log.txt`.
