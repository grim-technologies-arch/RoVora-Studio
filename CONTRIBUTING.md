# Contributing

```powershell
cargo test --workspace
```

Keep these rules:

- Studio writes go through the review sheet. Do not add a tool that lets an agent write directly.
- Do not read or store provider credentials.
- A result must say how it was obtained.
- Add a unit test for any change to the compiler, undo or a provider adapter.

## Drive the window

Development builds can be controlled from standard input. This is how the interface is checked.

```powershell
cargo build --features driver
$env:GPUI_KIT_DRIVER = 'stdin'
"wait 5000`nclick label:Design`nscreenshot design.png`nquit" | target\debug\rovora-studio.exe --project C:\path\to\project
```

Set `ROVORA_DATA` to a temporary folder so tests do not touch your own chats. For Studio checks, use a disposable place with `rovora-studio verify`.

`tests\window.ps1` does this for every page with a small project, and fails if a step does not work. GitHub Actions runs it on the newest Windows Server and on Server 2022, which stands in for Windows 10.
