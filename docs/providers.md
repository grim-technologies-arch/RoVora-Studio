# Providers

| | Codex | Claude Code |
| --- | --- | --- |
| Interface | `codex app-server`, JSON-RPC | `claude` stream JSON |
| Tested version | 0.180.0-alpha.5.1 | 2.1.355 |
| Sign-in | Uses the sign-in Codex already has | Claude Code's own sign-in, started from Settings; or an API key or cloud provider in the environment |
| Subscription | ChatGPT plan, shown as the billing line | Your own Claude plan, shown as the billing line |
| Models and reasoning levels | Read from the provider | Read from the provider |
| Resume | Yes | Yes |

RoVora Studio never reads, copies or stores a provider's credentials. It starts the provider's own unmodified program.

## Claude sign-in

The Claude desktop app and Claude Code keep separate sign-ins. **Sign in** in Settings runs `claude auth login` in its own window, and the browser page it opens belongs to Anthropic. RoVora only asks Claude Code whether someone is signed in.

If you distribute RoVora Studio, read Anthropic's [conditions for products that run Claude Code](https://code.claude.com/docs/en/legal-and-compliance). They include agreeing to the Commercial Terms, leaving the program unmodified and not blocking any sign-in method.

## Tool isolation

Your own Codex configuration may contain tool servers that can edit Studio or control the desktop. An agent using one of those would skip RoVora's review. For its own sessions, RoVora switches off your other MCP servers, plugins and Codex apps. It does this with per-session settings and does not edit `config.toml`. If Codex cannot report its configuration, the session does not open. Claude Code is started with `--strict-mcp-config` for the same reason.

## Changing provider

Changing provider or model keeps the same chat. The next message carries a short summary that RoVora writes from the transcript, without asking a model. A line above the message box says so before you send, and the exact text can be opened in the chat afterwards. A small chat (up to 40,000 tokens) keeps its full history when only the model changes. For a larger one, **Send everything** does the same at full cost.

## Long chats

- `/compact` replaces the conversation the model reads with a summary. The chat on screen keeps every message.
- With Claude you can add what to keep, such as `/compact keep the shop prices`. Codex has no such option, and the chat says so when you try.
- **Auto-compact** does the same by itself before the context is full. It is on by default. Choose the size in Settings, including a custom one, or type `/autocompact auto`, `/autocompact off` or `/autocompact 250k`. The smallest size is 100k tokens.
- Codex cannot be stopped from compacting when its window is full. Turning auto-compact off only affects Claude; for Codex it removes the size you chose.
- Click the line in the chat to read Claude's summary. Codex does not share its summary or its size.

RoVora uses each provider's own compacting: `/compact` in Claude Code and `thread/compact/start` in Codex. Both count against your plan like a normal message.

## Image generation

Codex signed in with ChatGPT makes pictures with its own image tool, so no extra key is needed. It counts against that plan. Claude Code has no image tool, so Claude agents use pictures already in the project.
