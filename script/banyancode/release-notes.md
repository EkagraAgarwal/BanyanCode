**`banyan_checkup` fixes for MCP clients.**
- **Real tool names.** Progress digests listed every tool call as `unknown`. They now show the real names, such as `read`, `edit` and `shell`. Edits are counted again under `files`, which also stayed empty because of this.
- **Bounded output.** A checkup without `task_ids` returned every BanyanCode task on the machine, including finished tasks from other sessions. On a busy machine that came to 92 tasks and about 246 KB, more than Claude Code accepts from a tool. It now returns running tasks, plus tasks that finished within the last hour, each once. Pass a handle in `task_ids`, or call `banyan_task_result`, to read any older task.

Restart MCP clients after upgrading so they start the new server.

**Known limits:**
- Model access depends on your provider account and plan.
- Windows release binaries may be unsigned.
- Close BanyanCode before upgrading so an older background service does not keep serving requests.
