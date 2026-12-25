RoVora Studio now runs on Windows 10 as well as Windows 11.

**Install:** download `RoVora-Studio-Setup-0.1.1.exe` and open it. It needs 64-bit Windows 11, or Windows 10 version 2004 or later, and no administrator rights. If you have 0.1.0, run this installer over it. Your chats and settings stay.

**New**

- On Windows 10 the window uses a blur that keeps up with the mouse while you move it. Corners are square there, as in every Windows 10 program.
- When Windows has transparency effects switched off, the window is solid and stays readable.
- 7z, bzip2, xz and zstd attachments no longer depend on the Windows version.
- In a small window, "Export all" no longer covers the details panel in Assets.

The installer is not signed, so Windows SmartScreen may say "Windows protected your PC". Choose **More info**, then **Run anyway**. To check the file first, compare its SHA-256 with the `.sha256` file:

```powershell
Get-FileHash .\RoVora-Studio-Setup-0.1.1.exe
```

**You also need**

- Roblox Studio, with its MCP server turned on in Studio's Assistant settings.
- Claude Code or the Codex app or CLI, signed in with your own account.
- Blender, only for making 3D models.

GitHub Actions built this installer from the tagged source. Not affiliated with Roblox, Anthropic or OpenAI.
