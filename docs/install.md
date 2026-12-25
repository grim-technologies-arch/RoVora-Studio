# Install

1. Download `RoVora-Studio-Setup-<version>.exe` from [Releases](https://github.com/grim-technologies-arch/RoVora-Studio/releases/latest) and open it. You need 64-bit Windows 11, or Windows 10 version 2004 or later. It installs for your user only and does not ask for an administrator.
2. The installer is not signed, so Windows SmartScreen may warn. Choose More info, then Run anyway. The `.sha256` file next to it lets you check the download with `Get-FileHash`.
3. Install Roblox Studio and turn on its MCP server in Studio's Assistant settings.
4. Install at least one agent: the Codex app or CLI, signed in; or the Claude desktop app or Claude Code, then choose Sign in under Settings.
5. Install Blender if you want 3D models.

To update, run a newer installer. Your chats and settings stay.

## Build from source

Install Rust 1.100 or later with the `x86_64-pc-windows-msvc` toolchain and the Visual Studio C++ build tools.

```powershell
cargo build --release
```

The program is `target\release\rovora-studio.exe`. To make the installer, also install Node and Inno Setup 6, then run:

```powershell
installer\build.ps1
```

`installer\check.ps1` installs that file to a temporary folder, runs it and removes it again. Pushing a tag such as `v0.1.0` makes GitHub Actions test, build and publish a release.

## Check what it finds

```powershell
& "$env:LOCALAPPDATA\Programs\RoVora Studio\rovora-studio.exe" doctor
```

If a provider is not found, set its program path in Settings.

## Data

Chats, saved revisions and undo records are in `%LOCALAPPDATA%\RoVora Studio`. Set `ROVORA_DATA` to use another folder. Each project keeps its style, drafts and asset library in `.rovora` inside the project folder. Removing RoVora Studio in Windows Settings deletes the program and keeps those folders. Delete them yourself if you no longer want them.

## Connect Roblox for uploads

RoVora asks for this the first time you approve an upload. You can also add, check, change or remove the key in Settings, under Roblox uploads.

1. Open [API keys in Creator Hub](https://create.roblox.com/dashboard/credentials?activeTab=ApiKeysTab) and choose Create API Key.
2. Under Access Permissions, add Assets with Read and Write.
3. Save the key, copy it and paste it into RoVora.

To upload to a group, enter its group ID in Settings. The key needs access to that group.

Roblox expires keys that are not used for 60 days. Removing a key from RoVora does not delete it in Creator Hub.
