**Fewer steps on medium-sized files.** When an agent opens a code file of 400 to 800 lines, it now gets the whole file. It used to get an outline first, which took 48% more steps in our tests with no gain in accuracy. Longer files still open as an outline. Change the limit with `banyancode_read_outline_lines`.

**Better plain-language code search.** Searches such as "where are sessions resumed after a restart" now also match whole words in names, paths and code. In 194 test searches the right file was in the top five 45% of the time, up from 35%. This runs on your machine and needs no model.

**Optional: predicted parts of large files.** A decision model can pick the parts of a file over 800 lines that the agent most likely needs and add them to the outline. In our tests agents used about half the new input tokens of reading the whole file, with the same accuracy and no clear change in time. It is off by default. To turn it on, add this to `banyancode.json`:

```json
{ "banyancode_smart_search": { "enabled": true, "embedding_model": false, "read_sections": true } }
```

This also lets the decision model rank plain-language searches. For large files it is sent the task, the agent's last message and the file's symbol names, but not the source.

**Optional: smart search.** `/smart-search` picks a decision model and an embedding model to rank code searches. It ranked files better in our search test but made no measurable difference to agents, so it is off by default. The embedding model is sent the source of indexed functions, classes and types.

**MCP:**
- `banyan_code_find` accepts `intent=search` for plain-language searches.
- Task receipts set `reported_failures` when the worker's own report says checks still fail.

**Known limits:**
- The tests used one repository and two models, DeepSeek V4.1 Flash and Muse Ember 1.1, so results elsewhere may differ.
- The first plain-language search in a large project uses the old name search while the word index is built.
- Model access depends on your provider account and plan.
- Windows release binaries may be unsigned.
- Close BanyanCode before upgrading so an older background service does not keep serving requests.
