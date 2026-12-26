//! Finds provider binaries the user already has. Nothing is downloaded or modified.

use std::{fs, path::{Path, PathBuf}};

use rovora_contracts::Provider;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Install {
    pub path: PathBuf,
    pub version: String,
    /// Where it was found, shown in settings.
    pub origin: &'static str,
}

fn version(path: &Path) -> Option<String> {
    let output = rovora_process::command(path).arg("--version").output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    // Some tools print "opencode v2.6.2"; the leading v is not part of the number.
    let word = text.split_whitespace().find_map(|w| {
        let w = w.strip_prefix('v').unwrap_or(w);
        w.starts_with(|c: char| c.is_ascii_digit()).then(|| w.to_string())
    })?;
    output.status.success().then_some(word)
}

/// The newest match for a path whose `*` segments may be anything.
fn newest(pattern: &[&str], base: PathBuf) -> Option<PathBuf> {
    let mut paths = vec![base];
    for part in pattern {
        paths = if *part == "*" {
            paths.iter().filter_map(|p| fs::read_dir(p).ok()).flatten().flatten().map(|e| e.path()).collect()
        } else {
            paths.into_iter().map(|p| p.join(part)).collect()
        };
    }
    paths.into_iter().filter(|p| p.is_file()).max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
}

/// Packaged apps cannot be listed from Program Files, but Windows records where they live.
#[cfg(windows)]
fn codex_app() -> Option<PathBuf> {
    let root = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";
    let packages = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).open_subkey(root).ok()?;
    let folders = packages.enum_keys().flatten().filter(|k| k.starts_with("OpenAI.Codex_"));
    let folders = folders.filter_map(|k| packages.open_subkey(k).ok()?.get_value::<String, _>("PackageRootFolder").ok());
    folders.map(|f| PathBuf::from(f).join(r"app\resources\codex.exe")).filter(|p| p.is_file()).max()
}
#[cfg(not(windows))]
fn codex_app() -> Option<PathBuf> {
    Some(PathBuf::from("/Applications/Codex.app/Contents/Resources/codex")).filter(|p| p.is_file())
}

pub fn find(provider: Provider, chosen: Option<&Path>) -> Option<Install> {
    let make = |path: PathBuf, origin| version(&path).map(|version| Install { path, version, origin });
    if let Some(path) = chosen {
        return make(path.to_path_buf(), "Chosen in settings");
    }
    if provider == Provider::Opencode {
        // The sidecar is named opencode-cli, not opencode; it goes first so the plain TUI
        // binary on PATH does not shadow it.
        for name in ["opencode-cli", "opencode-cli.exe", "opencode", "opencode.exe"] {
            if let Some(found) = rovora_process::on_path(name).and_then(|p| make(p, "PATH")) {
                return Some(found);
            }
        }
    } else if let Some(found) = rovora_process::on_path(provider.key()).and_then(|p| make(p, "PATH")) {
        return Some(found);
    }
    let home = std::env::home_dir()?;
    match provider {
        Provider::Opencode => {
            let file = if cfg!(windows) { "opencode-cli.exe" } else { "opencode-cli" };
            let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| home.join(".local").join("share"));
            let rune = local.join("Programs").join("OpenCode Infinite Rune").join(file);
            if rune.is_file() {
                return make(rune, "OpenCode Infinite Rune");
            }
            let staged = PathBuf::from(std::env::var_os("APPDATA").unwrap_or_else(|| home.join(".config").into())).join("rune-opencode").join("cli");
            if let Some(found) = newest(&["*", file], staged) {
                return make(found, "OpenCode Infinite");
            }
            let npm = home.join(".npm-global").join("bin").join(file);
            if npm.is_file() {
                return make(npm, "npm global");
            }
            if cfg!(windows) {
                let installed = local.join("Programs").join("opencode").join(file);
                if installed.is_file() {
                    return make(installed, "OpenCode install");
                }
            }
            None
        }
        Provider::Codex => codex_app().and_then(|p| make(p, "Codex desktop app")),
        Provider::Claude => {
            let file = if cfg!(windows) { "claude.exe" } else { "claude" };
            let native = home.join(".local").join("bin").join(file);
            if native.is_file() {
                return make(native, "Native install");
            }
            let data = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Claude-Data");
            newest(&["*", "claude-code", "*", "*", file], data).and_then(|p| make(p, "Claude desktop app"))
        }
    }
}
