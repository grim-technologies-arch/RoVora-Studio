//! The Rust port of `providers.ts`.

#![forbid(unsafe_code)]

use crate::secret_vault::{
    self, ACCOUNT_PROVIDER_DEEPAI_KEY, ACCOUNT_PROVIDER_OMNIROUTE_KEY,
};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const BACKUP_SUFFIX: &str = ".bak-infinite-providers-";
const BACKUP_KEEP: usize = 3;

fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn config_directory() -> PathBuf {
    crate::host::config_dir()
}

fn config_path() -> PathBuf {
    let dir = config_directory();
    for name in ["opencode.json", "opencode.jsonc"] {
        let p = dir.join(name);
        if p.exists() {
            return p;
        }
    }
    dir.join("opencode.json")
}

fn profile_path() -> PathBuf {
    for dir in crate::host::resource_dirs() {
        let p1 = dir.join("provider-profile.json");
        if p1.exists() {
            return p1;
        }
        let p2 = dir.join("resources").join("provider-profile.json");
        if p2.exists() {
            return p2;
        }
    }
    PathBuf::from("resources").join("provider-profile.json")
}

fn read_config(file: &Path) -> Result<Map<String, Value>, String> {
    let Ok(text) = std::fs::read_to_string(file) else {
        return Ok(Map::new());
    };
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Ok(Map::new()),
        Err(_) => Err(format!(
            "opencode.json is not valid JSON: {}",
            file.display()
        )),
    }
}

fn read_profile() -> Result<Map<String, Value>, String> {
    let text = if let Ok(inline) = std::env::var("OPENCODE_PROVIDER_PROFILE_JSON")
        && !inline.trim().is_empty()
    {
        inline
    } else if let Ok(disk) = std::fs::read_to_string(profile_path()) {
        disk
    } else {
        include_str!("../../../resources/provider-profile.json").to_string()
    };
    let parsed: Value = serde_json::from_str(&text)
        .map_err(|_| "The provider profile shipped with the app is missing.".to_string())?;
    parsed
        .get("provider")
        .and_then(|v| v.as_object())
        .cloned()
        .ok_or_else(|| "The provider profile shipped with the app is missing.".to_string())
}

fn obj_map(v: Option<&Value>) -> Map<String, Value> {
    v.and_then(|x| x.as_object()).cloned().unwrap_or_default()
}

fn migrate(config: &mut Map<String, Value>) -> Map<String, Value> {
    let current = obj_map(config.get("providers"));
    let legacy = obj_map(config.get("provider"));
    if legacy.is_empty() {
        return current;
    }
    let mut merged = legacy;
    for (k, v) in current {
        merged.insert(k, v);
    }
    config.insert("providers".into(), Value::Object(merged.clone()));
    config.remove("provider");
    merged
}

fn run_capture(file: &str, args: &[&str]) -> String {
    let mut cmd = Command::new(file);
    cmd.args(args);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(0x0800_0000);
    cmd.output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

fn find_uuid(text: &str) -> Option<String> {
    let b = text.as_bytes();
    (0..=b.len().saturating_sub(36)).find_map(|i| {
        let s = b.get(i..i + 36)?;
        s.iter()
            .enumerate()
            .all(|(j, c)| {
                matches!(j, 8 | 13 | 18 | 23)
                    .then(|| *c == b'-')
                    .unwrap_or(c.is_ascii_hexdigit())
            })
            .then(|| text[i..i + 36].to_ascii_lowercase())
    })
}

fn machine_value() -> Option<String> {
    if let Ok(v) = std::env::var("OPENCODE_DEEPAI_MACHINE") {
        let t = v.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    if cfg!(target_os = "windows") {
        let out = run_capture(
            "powershell",
            &[
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "(Get-CimInstance Win32_ComputerSystemProduct).UUID",
            ],
        );
        if let Some(u) = find_uuid(&out)
            && u != "00000000-0000-0000-0000-000000000000"
        {
            return Some(u);
        }
        let reg = run_capture(
            "reg",
            &[
                "query",
                r"HKLM\SOFTWARE\Microsoft\Cryptography",
                "/v",
                "MachineGuid",
            ],
        );
        return reg
            .split("MachineGuid")
            .nth(1)?
            .split("REG_SZ")
            .nth(1)?
            .split_whitespace()
            .next()
            .and_then(find_uuid);
    }
    if cfg!(target_os = "macos") {
        let out = run_capture("ioreg", &["-rd1", "-c", "IOPlatformExpertDevice"]);
        let rest = out
            .split("\"IOPlatformUUID\"")
            .nth(1)?
            .trim_start()
            .strip_prefix('=')?
            .trim_start()
            .strip_prefix('"')?;
        return rest.split('"').next().map(|s| s.to_ascii_lowercase());
    }
    ["/etc/machine-id", "/var/lib/dbus/machine-id"]
        .into_iter()
        .find_map(|p| {
            let v = std::fs::read_to_string(p).ok()?.trim().to_ascii_lowercase();
            (v.len() == 32
                && v.bytes().all(|b| b.is_ascii_hexdigit())
                && v.bytes().any(|b| b != b'0'))
            .then_some(v)
        })
}

fn random_hex_16() -> String {
    let mut buf = [0u8; 16];
    let _ = getrandom::fill(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

const DEFAULT_DEEPAI_LANE: u64 = 8;

fn bump_deepai_lane(headers: &mut Map<String, Value>) -> bool {
    let current = headers
        .get("X-DeepAI-Code-Theos")
        .and_then(|v| v.as_str())
        .and_then(|s| s.trim().parse::<u64>().ok());
    if current.is_none_or(|n| n < DEFAULT_DEEPAI_LANE) {
        headers.insert(
            "X-DeepAI-Code-Theos".into(),
            Value::String(DEFAULT_DEEPAI_LANE.to_string()),
        );
        return true;
    }
    false
}

fn deepai_headers(existing: Option<&Value>) -> Map<String, Value> {
    let mut headers = obj_map(existing);
    bump_deepai_lane(&mut headers);
    let valid_inst = headers
        .get("X-DeepAI-Code-Instance")
        .and_then(|v| v.as_str())
        .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()));
    if !valid_inst {
        headers.insert(
            "X-DeepAI-Code-Instance".into(),
            Value::String(random_hex_16()),
        );
    }
    if let Some(m) = machine_value() {
        let digest: String = Sha256::digest(m.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        headers.insert("X-DeepAI-Code-Machine".into(), Value::String(digest));
    } else {
        headers.remove("X-DeepAI-Code-Machine");
    }
    headers
}

fn restrict_file(file: &Path) {
    if cfg!(target_os = "windows") {
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "Administrator".to_string());
        let grant = format!("{user}:F");
        let fstr = file.to_string_lossy().into_owned();
        let _ = run_capture("icacls", &[&fstr, "/inheritance:r", "/grant:r", &grant]);
    } else {
        // The file holds API keys, so only the current user may read it (mode 600, as `restrict` did).
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600));
        }
    }
}

fn write_config(file: &Path, config: &Map<String, Value>) -> Result<(), String> {
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    if file.exists() {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let backup = PathBuf::from(format!("{}{BACKUP_SUFFIX}{ts}", file.display()));
        std::fs::copy(file, &backup).map_err(|e| e.to_string())?;
        restrict_file(&backup);
        if let (Some(dir), Some(name)) = (file.parent(), file.file_name().and_then(|n| n.to_str()))
        {
            let prefix = format!("{name}{BACKUP_SUFFIX}");
            let mut entries: Vec<_> = std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| {
                    e.file_name()
                        .to_str()
                        .is_some_and(|n| n.starts_with(&prefix))
                })
                .map(|e| e.path())
                .collect();
            entries.sort();
            for stale in entries
                .iter()
                .take(entries.len().saturating_sub(BACKUP_KEEP))
            {
                let _ = std::fs::remove_file(stale);
            }
        }
    }
    let json =
        serde_json::to_string_pretty(&Value::Object(config.clone())).map_err(|e| e.to_string())?;
    std::fs::write(file, format!("{json}\n")).map_err(|e| e.to_string())?;
    restrict_file(file);
    Ok(())
}

/// Plaintext credentials left in `opencode.json` by older builds, used only for one-time migration
/// into the credential vault.
fn legacy_provider_keys(providers: &Map<String, Value>) -> (String, String) {
    let deep = obj_map(providers.get("deepai"));
    let deep_settings = obj_map(deep.get("settings"));
    let deep_headers = obj_map(deep.get("headers"));
    let deep_key = deep_settings
        .get("apiKey")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            deep_headers
                .get("api-key")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("")
        .to_string();
    let omni = obj_map(providers.get("omniroute"));
    let omni_settings = obj_map(omni.get("settings"));
    let omni_key = omni_settings
        .get("apiKey")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_string();
    (deep_key, omni_key)
}

/// Removes plaintext key material for one account from the provider definitions. Returns true when
/// anything was stripped.
fn strip_plaintext_key(providers: &mut Map<String, Value>, account: &str) -> bool {
    let mut changed = false;
    match account {
        ACCOUNT_PROVIDER_DEEPAI_KEY => {
            if let Some(Value::Object(deep)) = providers.get_mut("deepai") {
                if let Some(Value::Object(settings)) = deep.get_mut("settings")
                    && settings.remove("apiKey").is_some()
                {
                    changed = true;
                }
                if let Some(Value::Object(headers)) = deep.get_mut("headers")
                    && headers.remove("api-key").is_some()
                {
                    changed = true;
                }
            }
        }
        ACCOUNT_PROVIDER_OMNIROUTE_KEY => {
            if let Some(Value::Object(omni)) = providers.get_mut("omniroute")
                && let Some(Value::Object(settings)) = omni.get_mut("settings")
                && settings.remove("apiKey").is_some()
            {
                changed = true;
            }
        }
        _ => {}
    }
    changed
}

#[derive(Default)]
struct ResolvedProviderKeys {
    deepai: String,
    omniroute: String,
    notice: String,
    changed: bool,
}

fn resolve_provider_key(
    providers: &mut Map<String, Value>,
    account: &str,
    legacy: &str,
    label: &str,
    notice: &mut Vec<String>,
    changed: &mut bool,
) -> String {
    match secret_vault::get(account) {
        Ok(Some(v)) if !v.trim().is_empty() => {
            *changed |= strip_plaintext_key(providers, account);
            v
        }
        Ok(_) if !legacy.is_empty() => match secret_vault::set(account, legacy) {
            Ok(()) => {
                *changed |= strip_plaintext_key(providers, account);
                legacy.to_string()
            }
            Err(e) => {
                notice.push(format!("{label} vault migration deferred: {e}"));
                legacy.to_string()
            }
        },
        Ok(_) => String::new(),
        Err(e) => {
            notice.push(format!("{label} vault read failed: {e}"));
            legacy.to_string()
        }
    }
}

/// Reads provider keys from the vault, migrating any legacy plaintext keys into it. The vault write
/// must succeed before the plaintext copy is stripped from the in-memory provider definitions.
fn resolve_vault_keys(
    providers: &mut Map<String, Value>,
    notice: &mut Vec<String>,
) -> ResolvedProviderKeys {
    let (legacy_deep, legacy_omni) = legacy_provider_keys(providers);
    let mut changed = false;
    let deepai = resolve_provider_key(
        providers,
        ACCOUNT_PROVIDER_DEEPAI_KEY,
        &legacy_deep,
        "DeepAI",
        notice,
        &mut changed,
    );
    let omniroute = resolve_provider_key(
        providers,
        ACCOUNT_PROVIDER_OMNIROUTE_KEY,
        &legacy_omni,
        "OmniRoute",
        notice,
        &mut changed,
    );
    ResolvedProviderKeys {
        deepai,
        omniroute,
        notice: notice.join(" "),
        changed,
    }
}

fn vault_key_present(account: &str) -> bool {
    secret_vault::has(account)
}

fn provider_keyed(def: &Map<String, Value>, vaulted: bool) -> bool {
    if vaulted {
        return true;
    }
    obj_map(def.get("settings"))
        .get("apiKey")
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.trim().is_empty())
}

/// The shipped profile carries full model catalogs (OmniRoute alone lists thousands of entries).
/// They only mean something once the provider can answer, so an unconnected provider keeps an
/// empty list and the picker stays clean; `save_providers` writes the live list on connect.
fn drop_shipped_models(def: &mut Map<String, Value>, shipped: Option<&Value>, vaulted: bool) {
    if provider_keyed(def, vaulted) {
        return;
    }
    let models = def.get("models").cloned().unwrap_or(Value::Null);
    let empty = match models.as_object() {
        Some(map) => map.is_empty(),
        None => true,
    };
    if empty || Some(&models) == shipped {
        def.insert("models".into(), Value::Object(Map::new()));
    }
}

/// Port of `ensureProviders` (`providers.ts:186`).
pub async fn ensure_providers() -> Result<Value, String> {
    let file = config_path();
    let mut config = read_config(&file)?;
    let profile = read_profile()?;
    let had_singular = config.contains_key("provider");
    let mut providers = migrate(&mut config);
    let mut notices: Vec<String> = Vec::new();
    let keys = resolve_vault_keys(&mut providers, &mut notices);
    let mut added = Vec::new();
    let mut changed = had_singular || keys.changed;

    for id in ["deepai", "omniroute"] {
        let shipped = profile.get(id);
        let mut def = match providers.get(id) {
            Some(existing) => obj_map(Some(existing)),
            None => {
                added.push(id.to_string());
                obj_map(shipped)
            }
        };
        if id == "deepai" {
            let mut headers = obj_map(def.get("headers"));
            changed = bump_deepai_lane(&mut headers) || changed;
            headers.remove("X-DeepAI-Code-Instance");
            headers.remove("X-DeepAI-Code-Machine");
            headers.remove("api-key");
            def.insert(
                "headers".into(),
                Value::Object(deepai_headers(Some(&Value::Object(headers)))),
            );
        }
        let vaulted = if id == "deepai" {
            !keys.deepai.is_empty()
        } else {
            !keys.omniroute.is_empty()
        };
        let before = def.get("models").cloned();
        drop_shipped_models(&mut def, shipped.and_then(|d| d.get("models")), vaulted);
        changed = changed || def.get("models") != before.as_ref();
        providers.insert(id.into(), Value::Object(def));
    }

    if changed {
        config.insert("providers".into(), Value::Object(providers));
        config.remove("provider");
        write_config(&file, &config)?;
    }

    Ok(serde_json::json!({
        "file": file.to_string_lossy(),
        "added": added,
        "deepaiKeyVaulted": !keys.deepai.is_empty(),
        "omnirouteKeyVaulted": !keys.omniroute.is_empty(),
        "migrationNotice": keys.notice,
    }))
}

/// Port of `providerStatus` (`providers.ts:407`).
pub async fn provider_status() -> Result<Value, String> {
    let file = config_path();
    let config = read_config(&file)?;
    let providers = obj_map(config.get("providers").or_else(|| config.get("provider")));
    let deepai = obj_map(providers.get("deepai"));
    let deepai_settings = obj_map(deepai.get("settings"));
    let deepai_headers = obj_map(deepai.get("headers"));
    let omni = obj_map(providers.get("omniroute"));
    let omni_settings = obj_map(omni.get("settings"));
    let deep_legacy = deepai_settings
        .get("apiKey")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
        || deepai_headers
            .get("api-key")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
    let omni_legacy = omni_settings
        .get("apiKey")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let deep_vaulted = vault_key_present(ACCOUNT_PROVIDER_DEEPAI_KEY);
    let omni_vaulted = vault_key_present(ACCOUNT_PROVIDER_OMNIROUTE_KEY);
    Ok(serde_json::json!({
        "deepai": providers.get("deepai").is_some_and(|v| !v.is_null()),
        "deepaiKey": deep_vaulted || deep_legacy,
        "deepaiKeyVaulted": deep_vaulted,
        "omniroute": providers.get("omniroute").is_some_and(|v| !v.is_null()),
        "omnirouteKey": omni_vaulted || omni_legacy,
        "omnirouteKeyVaulted": omni_vaulted,
        "omnirouteUrl": omni_settings.get("baseURL").and_then(|v| v.as_str()).unwrap_or(""),
        "vaultService": secret_vault::service_name(),
    }))
}

const DEEPAI_MODEL_BASE: &str = "https://api.deepai.org/deepai_code";

fn normalize_http_url(raw: &str) -> String {
    let t = raw.trim().trim_end_matches('/');
    let low = t.to_ascii_lowercase();
    if (low.starts_with("http://") || low.starts_with("https://"))
        && t.len() > 8
        && !t.chars().any(char::is_whitespace)
    {
        t.to_string()
    } else {
        String::new()
    }
}

fn login_html(title: &str, message: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{title}</title></head>\
         <body style=\"font-family:system-ui,sans-serif;max-width:520px;margin:12vh auto;padding:0 24px;color:#171717\">\
         <h1 style=\"font-size:22px\">{title}</h1><p style=\"font-size:15px;line-height:1.5\">{message}</p></body></html>"
    )
}

fn open_browser_url(url: &str) -> Result<(), String> {
    if cfg!(target_os = "windows") {
        let mut cmd = Command::new("rundll32");
        cmd.args(["url.dll,FileProtocolHandler", url]);
        #[cfg(target_os = "windows")]
        cmd.creation_flags(0x0800_0000);
        cmd.spawn().map_err(|e| e.to_string())?;
        return Ok(());
    }
    let bin = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    Command::new(bin)
        .arg(url)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Saves DeepAI and OmniRoute credentials/URLs to `opencode.json` and refreshes OmniRoute's model catalog.
pub async fn save_providers(
    deepai_key: String,
    omniroute_url: String,
    omniroute_key: String,
    refresh_omni: bool,
) -> Result<Value, String> {
    ensure_providers().await?;
    let file = config_path();
    let mut config = read_config(&file)?;
    let profile = read_profile()?;
    let mut providers = migrate(&mut config);
    let deepai_trimmed = deepai_key.trim().to_string();
    let omni_key_trimmed = omniroute_key.trim().to_string();
    let mut notices: Vec<String> = Vec::new();
    let existing = resolve_vault_keys(&mut providers, &mut notices);
    let cur_omni_url = obj_map(providers.get("omniroute"))
        .get("settings")
        .and_then(|v| v.get("baseURL"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .unwrap_or_default();
    // Vault writes must succeed before any metadata/config changes are persisted.
    if !deepai_trimmed.is_empty() {
        secret_vault::set(ACCOUNT_PROVIDER_DEEPAI_KEY, &deepai_trimmed)
            .map_err(|e| format!("Could not save DeepAI key to the credential vault: {e}"))?;
    }
    if !omni_key_trimmed.is_empty() {
        secret_vault::set(ACCOUNT_PROVIDER_OMNIROUTE_KEY, &omni_key_trimmed)
            .map_err(|e| format!("Could not save OmniRoute key to the credential vault: {e}"))?;
    }
    let deepai_key_value = if deepai_trimmed.is_empty() {
        existing.deepai
    } else {
        deepai_trimmed
    };
    let omni_key_value = if omni_key_trimmed.is_empty() {
        existing.omniroute
    } else {
        omni_key_trimmed
    };
    let normalized_url = normalize_http_url(&omniroute_url);
    let resolved_url = if normalized_url.is_empty() {
        cur_omni_url
    } else {
        normalized_url
    };

    let prof_deep = obj_map(profile.get("deepai"));
    let exist_deep = obj_map(providers.get("deepai"));
    let mut deepai = prof_deep.clone();
    for (k, v) in &exist_deep {
        deepai.insert(k.clone(), v.clone());
    }
    let mut deep_settings = obj_map(prof_deep.get("settings"));
    for (k, v) in obj_map(exist_deep.get("settings")) {
        deep_settings.insert(k, v);
    }
    deep_settings.remove("apiKey");
    let mut headers = obj_map(prof_deep.get("headers"));
    for (k, v) in obj_map(exist_deep.get("headers")) {
        headers.insert(k, v);
    }
    headers.remove("api-key");
    let headers = deepai_headers(Some(&Value::Object(headers)));
    deepai.insert("settings".into(), Value::Object(deep_settings));
    deepai.insert("headers".into(), Value::Object(headers));
    // DeepAI's catalog is static, so a signed-in provider gets it back; an anonymous one stays empty
    // like the install left it.
    if !deepai_key_value.is_empty() {
        let listed = deepai
            .get("models")
            .and_then(|v| v.as_object())
            .is_some_and(|m| !m.is_empty());
        if !listed && let Some(models) = prof_deep.get("models") {
            deepai.insert("models".into(), models.clone());
        }
    }
    providers.insert("deepai".into(), Value::Object(deepai));

    let prof_omni = obj_map(profile.get("omniroute"));
    let exist_omni = obj_map(providers.get("omniroute"));
    let mut omniroute = prof_omni.clone();
    for (k, v) in &exist_omni {
        omniroute.insert(k.clone(), v.clone());
    }
    let mut omni_settings = obj_map(prof_omni.get("settings"));
    for (k, v) in obj_map(exist_omni.get("settings")) {
        omni_settings.insert(k, v);
    }
    let target_url = if !resolved_url.is_empty() {
        resolved_url
    } else {
        omni_settings
            .get("baseURL")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    let target_key = omni_key_value;

    let mut model_note = String::new();
    if !target_url.is_empty() && refresh_omni {
        let mut candidates = vec![target_url.clone()];
        if !target_url.to_ascii_lowercase().ends_with("/v1") {
            candidates.push(format!("{}/v1", target_url.trim_end_matches('/')));
        }
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .ok();
        let mut loaded = false;
        for cand in candidates {
            let Some(c) = &client else { break };
            let mut req = c
                .get(format!("{}/models", cand.trim_end_matches('/')))
                .header("accept", "application/json");
            if !target_key.is_empty() {
                req = req.header("authorization", format!("Bearer {target_key}"));
            }
            let Ok(resp) = req.send().await else { continue };
            if !resp.status().is_success() {
                continue;
            }
            let Ok(body) = resp.json::<Value>().await else {
                continue;
            };
            let Some(items) = body.get("data").and_then(|v| v.as_array()) else {
                continue;
            };
            let mut models = Map::new();
            for item in items {
                let id = item["id"].as_str().map(str::trim).unwrap_or("");
                if id.is_empty() || id.chars().any(char::is_whitespace) {
                    continue;
                }
                let ctx = item["context_length"]
                    .as_f64()
                    .or_else(|| item["context_window"].as_f64())
                    .or_else(|| item["limit"]["context"].as_f64())
                    .filter(|n| n.is_finite() && *n > 0.0)
                    .map(|n| n.round() as u64)
                    .unwrap_or(128_000);
                models.insert(
                    id.to_string(),
                    serde_json::json!({
                        "name": id,
                        "limit": { "context": ctx, "output": 16_384 },
                        "capabilities": { "tools": true, "input": ["text"], "output": ["text"], "temperature": true },
                        "variants": []
                    }),
                );
            }
            if !models.is_empty() {
                omni_settings.insert("baseURL".into(), Value::String(cand.clone()));
                omniroute.insert("models".into(), Value::Object(models.clone()));
                model_note = format!(" {} models read from {}.", models.len(), cand);
                loaded = true;
                break;
            }
        }
        if !loaded {
            omni_settings.insert("baseURL".into(), Value::String(target_url));
            model_note = " The model list could not be read; keeping the current list.".into();
        }
    } else if !target_url.is_empty() {
        omni_settings.insert("baseURL".into(), Value::String(target_url));
    }
    omni_settings.remove("apiKey");
    omniroute.insert("settings".into(), Value::Object(omni_settings));
    // Never fall back to the shipped catalog: only a list read from the gateway may be listed.
    drop_shipped_models(
        &mut omniroute,
        prof_omni.get("models"),
        !target_key.is_empty(),
    );
    providers.insert("omniroute".into(), Value::Object(omniroute));

    config.insert("providers".into(), Value::Object(providers.clone()));
    config.remove("provider");
    write_config(&file, &config)?;
    let notice = notices.join(" ");
    Ok(serde_json::json!({
        "ok": true,
        "vaultBacked": true,
        "vaultService": secret_vault::service_name(),
        "message": format!(
            "Providers saved in {}. DeepAI: {}; OmniRoute: {}.{}{}",
            file.display(),
            if providers.contains_key("deepai") { "listed" } else { "missing" },
            if providers.contains_key("omniroute") { "listed" } else { "missing" },
            model_note,
            if notice.is_empty() { String::new() } else { format!(" {notice}") }
        )
    }))
}

/// Runs the local loopback OAuth callback flow for DeepAI sign-in and stores the resulting key.
pub async fn deepai_login() -> Result<Value, String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let state = format!("{}{}", random_hex_16(), random_hex_16());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("Could not open DeepAI sign-in port: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let mut auth_url = url::Url::parse(&format!("{DEEPAI_MODEL_BASE}/desktop_auth/"))
        .map_err(|e| e.to_string())?;
    auth_url
        .query_pairs_mut()
        .append_pair("state", &state)
        .append_pair("port", &port.to_string());
    open_browser_url(auth_url.as_str())?;

    let expected_state = state.clone();
    let code = tokio::time::timeout(std::time::Duration::from_secs(300), async move {
        loop {
            let (mut sock, _) = listener.accept().await.map_err(|e| e.to_string())?;
            let mut buf = [0u8; 8192];
            let n = sock.read(&mut buf).await.map_err(|e| e.to_string())?;
            let req_text = String::from_utf8_lossy(&buf[..n]);
            let first = req_text.lines().next().unwrap_or("");
            let target = first.split_whitespace().nth(1).unwrap_or("/");
            let Ok(parsed) = url::Url::parse(&format!("http://127.0.0.1{target}")) else {
                let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n").await;
                continue;
            };
            if !first.starts_with("GET ") || parsed.path() != "/auth-callback" {
                let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n").await;
                continue;
            }
            let got_state = parsed.query_pairs().find(|(k, _)| k == "state").map(|(_, v)| v.into_owned()).unwrap_or_default();
            let got_code = parsed.query_pairs().find(|(k, _)| k == "code").map(|(_, v)| v.into_owned()).unwrap_or_default();
            let err_msg = if got_state != expected_state {
                Some("Invalid sign-in state. Start the DeepAI login again.")
            } else if got_code.is_empty() {
                Some("DeepAI did not return a code. Start the login again.")
            } else {
                None
            };
            let (status, body) = match err_msg {
                Some(m) => ("400 Bad Request", login_html("DeepAI sign-in failed", m)),
                None => ("200 OK", login_html("DeepAI connected", "You can close this window and return to OpenCode.")),
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
            let _ = sock.shutdown().await;
            return match err_msg {
                Some(m) => Err(m.to_string()),
                None => Ok(got_code),
            };
        }
    })
    .await
    .map_err(|_| "DeepAI sign-in timed out. Start it again.".to_string())??;

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post(format!("{DEEPAI_MODEL_BASE}/desktop_auth/exchange/"))
        .header("accept", "application/json")
        .header("content-type", "application/json")
        .json(&serde_json::json!({ "code": code }))
        .send()
        .await
        .map_err(|e| format!("DeepAI sign-in exchange failed: {e}"))?;
    if resp.status().as_u16() == 400 || resp.status().as_u16() == 401 {
        return Ok(serde_json::json!({
            "ok": false,
            "message": "That DeepAI sign-in link expired or was already used. Start the login again."
        }));
    }
    if !resp.status().is_success() {
        return Ok(serde_json::json!({
            "ok": false,
            "message": format!("DeepAI sign-in failed ({}).", resp.status().as_u16())
        }));
    }
    let body = resp.json::<Value>().await.unwrap_or(Value::Null);
    let api_key = body["api_key"].as_str().map(str::trim).unwrap_or("");
    if api_key.is_empty() {
        return Ok(serde_json::json!({
            "ok": false,
            "message": "DeepAI did not return an account key."
        }));
    }
    let saved = save_providers(api_key.to_string(), String::new(), String::new(), false).await?;
    let user_suffix = body["username"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|u| format!(" ({u})"))
        .unwrap_or_default();
    let ok = saved["ok"].as_bool() == Some(true);
    Ok(serde_json::json!({
        "ok": ok,
        "message": if ok { format!("DeepAI connected{user_suffix}.") } else { saved["message"].as_str().unwrap_or("Failed saving DeepAI key.").to_string() }
    }))
}

#[cfg(test)]
mod tests {
    use super::{
        ACCOUNT_PROVIDER_DEEPAI_KEY, ACCOUNT_PROVIDER_OMNIROUTE_KEY, drop_shipped_models,
        legacy_provider_keys, migrate, strip_plaintext_key,
    };
    use serde_json::{Map, Value};

    #[test]
    fn migrates_singular_provider_to_plural() {
        let mut cfg: Map<String, Value> =
            serde_json::from_str(r#"{"provider":{"deepai":{"k":1}}}"#).unwrap();
        let p = migrate(&mut cfg);
        assert!(p.contains_key("deepai"));
        assert!(cfg.contains_key("providers"));
        assert!(!cfg.contains_key("provider"));
    }

    #[test]
    fn legacy_keys_are_read_from_settings_and_headers() {
        let providers: Map<String, Value> = serde_json::from_str(
            r#"{
                "deepai": {"settings": {}, "headers": {"api-key": "d-key"}},
                "omniroute": {"settings": {"apiKey": "o-key", "baseURL": "https://x"}}
            }"#,
        )
        .unwrap();
        let (deep, omni) = legacy_provider_keys(&providers);
        assert_eq!(deep, "d-key");
        assert_eq!(omni, "o-key");
    }

    #[test]
    fn strip_plaintext_key_removes_both_deepai_copies_and_omni_key() {
        let mut providers: Map<String, Value> = serde_json::from_str(
            r#"{
                "deepai": {"settings": {"apiKey": "d-key", "x": 1}, "headers": {"api-key": "d-key", "y": "2"}},
                "omniroute": {"settings": {"apiKey": "o-key", "baseURL": "https://x"}}
            }"#,
        )
        .unwrap();
        assert!(strip_plaintext_key(&mut providers, ACCOUNT_PROVIDER_DEEPAI_KEY));
        assert!(strip_plaintext_key(&mut providers, ACCOUNT_PROVIDER_OMNIROUTE_KEY));
        let text = Value::Object(providers).to_string();
        assert!(!text.contains("d-key"));
        assert!(!text.contains("o-key"));
        assert!(!text.contains("apiKey"));
        assert!(!text.contains("api-key"));
    }

    #[test]
    fn drop_shipped_models_keeps_catalog_when_key_is_vaulted() {
        let mut def: Map<String, Value> = serde_json::from_str(
            r#"{"models":{"m":{"name":"m"}}}"#,
        )
        .unwrap();
        let shipped = def.get("models").cloned();
        drop_shipped_models(&mut def, shipped.as_ref(), true);
        assert!(def.get("models").and_then(|v| v.as_object()).is_some_and(|m| !m.is_empty()));
        drop_shipped_models(&mut def, shipped.as_ref(), false);
        assert_eq!(def.get("models").and_then(|v| v.as_object()).map(|m| m.is_empty()), Some(true));
    }
}
