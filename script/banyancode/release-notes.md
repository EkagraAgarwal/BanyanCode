**Installing on Windows with npm.** `npm i -g banyancode` works on Windows again. The `banyancode`, `banyancode.cmd` and `banyancode.ps1` commands failed with "The term '/bin/sh.exe' is not recognized". The installed command is now a small Node launcher. It runs the platform binary whether or not install scripts ran, on Windows, Linux and macOS.
- If you installed 26.12.1 or a 26.12.2 dev build with npm on Windows, reinstall with `npm i -g banyancode`. You can also repair the commands in place with `npm rebuild -g banyancode`.
- A Bun install on a machine without Node needs `bun add -g --trust banyancode`, or the curl installer.

**More MCP tasks at once.** `banyancode_mcp_server.max_concurrent_tasks` takes any number, or `"unlimited"`. It was capped at 32. The default is still 4. `BANYANCODE_MCP_MAX_TASKS` and `banyancode mcp serve --max-tasks` take the same values.

**Installer scripts.**
- `install.ps1` no longer asks for a `windows-x64-baseline` archive, which is not published. On CPUs without AVX2 it installs the regular x64 build and warns.
- The `install` script works from Git Bash on Windows and accepts Windows ARM64.
- A failed download now stops with an error instead of passing an error page to `tar`.
- Running `install` again on the same version reports that it is already installed instead of reinstalling.

**Agent harness.**
- Subagents get a return budget, and `explore` and `scout` get only the read-only tools.
- A subagent keeps the same tool list on every step, so its prompt cache stays valid.
- Old tool results are cleared before compaction. Lean workers keep theirs by default.
- Post-edit LSP diagnostics wait for a bounded time, so a slow language server cannot stall an edit.
- Guard protects test files by default and refuses an edit when it cannot decide.
- OpenAI models get `apply_patch` and guidance to keep working until the task is done.
- Every BanyanCode tool description follows one contract: what it does, when to use it, and what it returns.

**Known limits:**
- Model access depends on your provider account and plan.
- Windows release binaries may be unsigned.
- Close BanyanCode before upgrading so an older background service does not keep serving requests.
