# Skills and icon packs

RoVora keeps imported skills and icon packs in `~/.rovora`. Every project and both agents, Codex and Claude Code, use the same library.

## Adding packs

Open **Skills** and choose **Add files** or **Add folder**, or run:

```powershell
rovora-studio add "C:\path\pack.zip" "C:\path\other.skill"
```

| What the pack holds | What RoVora does |
|---|---|
| One or more `SKILL.md` files | Adds each as a skill. A `SKILL.md` inside another skill stays part of it. |
| Scripts and a `README.md`, no `SKILL.md` | Adds one skill that points the agent to the README. |
| Five or more pictures and nothing else | Adds an icon pack. SVG files are skipped because Roblox needs PNG. |

Importing only copies files and never runs them. Paths that leave the pack are refused. Importing a skill again updates it and keeps the last version in `~/.rovora/replaced`.

Skills already installed for Codex, Claude or a project are listed too and are not copied.

## How a skill is chosen

- Choices are kept in `~/.rovora/choices.json` and apply to every project.
- With each message, RoVora sends the closest matches among the skills that are on. The full list of names goes out once per chat and after a change. The agent picks, reads the skill through the `skills` tool and follows it.
- Type `/` in chat to call a skill. A called skill is sent with the message, so the agent does not have to look for it. This also works for skills that are off.
- A skill whose author asks for it to run only when called is never suggested.

## Icons

`find_icons` searches file names and shows the agent the matches as one picture. `use_icons` copies the chosen ones into the project's asset library and records the pack's license text. Unless you turned on automatic picture uploads, uploading to Roblox still needs your approval.

Skills are instructions written by other people. An agent's commands and file edits still follow the access you chose in chat.
