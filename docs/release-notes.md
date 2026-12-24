First public version of RoVora Studio, a desktop workspace for building Roblox games with Claude or ChatGPT.

**Install:** download `RoVora-Studio-Setup-0.1.0.exe` and open it. It needs Windows 11 (64-bit) and no administrator rights.

The installer is not signed, so Windows SmartScreen may say "Windows protected your PC". Choose **More info**, then **Run anyway**. To check the file first, compare its SHA-256 with the `.sha256` file:

```powershell
Get-FileHash .\RoVora-Studio-Setup-0.1.0.exe
```

**You also need**

- Roblox Studio, with its MCP server turned on in Studio's Assistant settings.
- Claude Code or the Codex app or CLI, signed in with your own account.
- Blender, only for making 3D models.

GitHub Actions built this installer from the tagged source. Not affiliated with Roblox, Anthropic or OpenAI.
