# RoVora Studio

A desktop workspace for building Roblox games with coding agents. Describe a screen, get an editable design, review every change, apply it to Roblox Studio, playtest it, and undo it without losing your own edits. Written entirely in Rust.

![The chat page over a coloured desktop](docs/images/chat.jpg)

RoVora Studio is a development tool for places you are authorised to edit. It talks to Roblox Studio only through Roblox's own Studio MCP server and never touches the game client.

## What works

| Area | State |
| --- | --- |
| Codex chat, model list, reasoning slider, approvals, usage | Checked with real turns |
| Claude Code | Checked with real Sonnet 5.6 turns in the app |
| 3D models made in your own Blender from a prompt, with a live preview that plays animations, uploaded with bones and Roblox animations | Checked with real turns in the app |
| Design canvas showing eight devices at once, eight component kits, looping motion, static checks | Checked |
| Previews drawn with Studio's fonts, outlines, tiled textures and Roblox pictures | Compared with Studio captures |
| Review, apply, read back and scoped undo in Studio | Checked in a disposable place |
| Playtest of every bound control | Checked in a disposable place |
| Image generation through ChatGPT/Codex, shown in the chat and saved to the asset library | Checked with real turns in the app |
| Upload to Roblox with your own Open Cloud API key, after you approve each request or turn on automatic uploads | Unit tested, and run in the app against a local stand-in server. Models, animations, a sound, a picture and a `.rbxmx` file uploaded to Roblox for real. Roblox takes videos only from accounts with a verified ID |
| Insert uploaded models, animations, sounds, pictures (as decals) and videos into the open place | Checked in Studio; animations checked in play mode |
| Asset import, trim, sheet split, 9-slice, export, 3D viewer (GLB, glTF, OBJ), sounds, videos and Roblox files | Unit tested; preview checked in the app |
| Luau files, Live Studio explorer, change history | Checked |
| Skills and icon packs: import, `/` calls, best match per task, with Codex and Claude ([details](docs/skills.md)) | Checked |
| `/compact` and auto-compact for long chats, at a size you choose ([details](docs/providers.md#long-chats)) | Checked with real turns; auto-compact in the app with Claude only |
| macOS | Never built or run |

Not built yet: ZIP export, a terminal panel, resizable panels, several agents at once, store-art workflows, and detection of Studio's Script Sync.

## Install

**[Download the installer for Windows 10 and 11](https://github.com/grim-technologies-arch/RoVora-Studio/releases/latest)**. It installs for your user only and needs no administrator. It is not signed, so SmartScreen may warn: choose More info, then Run anyway.

You also need Roblox Studio with its MCP server turned on, and Claude Code or Codex signed in with your own account. Blender is needed only for 3D models. See [Install](docs/install.md).

## Build it

You need Rust 1.100 or later with the MSVC tools.

```powershell
cargo run --release
```

## Documents

- [Install](docs/install.md)
- [Architecture and decisions](docs/architecture.md)
- [Providers](docs/providers.md)
- [Privacy and permissions](docs/privacy.md)
- [Verification record](docs/verification.md)
- [Contributing](CONTRIBUTING.md)

Apache-2.0. See [LICENSE](LICENSE) and [third-party notices](THIRD_PARTY_NOTICES.md).
