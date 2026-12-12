**GPT-6.3 Astra with Sign in with ChatGPT.** `openai/gpt-6.3-astra` is now available when you sign in to OpenAI with ChatGPT. The list of models a ChatGPT plan can use now comes from models.dev, so later OpenAI models appear without a BanyanCode release. Until the first catalog download after you start BanyanCode, a built-in list is used, and it includes GPT-6.3 Astra.

**Clearer ChatGPT sign-in errors.** When OpenAI rejects your saved ChatGPT sign-in, BanyanCode now asks you to connect again instead of failing with `Request failed: 400`. Run `banyancode auth login openai` to reconnect.

**Known limits:**
- Reasoning token counts show as 0 for models used through Sign in with ChatGPT.
- Model access depends on your provider account and plan.
- Windows release binaries may be unsigned.
- Close BanyanCode before upgrading so an older background service does not keep serving requests.
