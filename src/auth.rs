use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

/// The user's registered Azure app. Override with ONENOTE_CLIENT_ID env var.
pub const DEFAULT_CLIENT_ID: &str = "f3e03a0c-61c7-400f-ae49-3025c07d0cef";

/// Returns the effective client ID: env var → config file → compiled default.
pub fn effective_client_id() -> String {
    if let Ok(id) = std::env::var("ONENOTE_CLIENT_ID") {
        if !id.trim().is_empty() {
            return id;
        }
    }
    // Check persisted config
    if let Some(id) = read_client_id_from_config() {
        return id;
    }
    DEFAULT_CLIENT_ID.to_string()
}

fn read_client_id_from_config() -> Option<String> {
    let path = dirs::home_dir()?.join(".onenote_exporter_config.json");
    let data = std::fs::read_to_string(path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&data).ok()?;
    let id = v.get("client_id")?.as_str()?.trim().to_string();
    if id.is_empty() {
        None
    } else {
        Some(id)
    }
}
// consumers tenant = personal Microsoft accounts only. Use "common" for work/school accounts.
const AUTHORITY: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0";
const SCOPES: &str = "openid profile User.Read Notes.Read offline_access";

#[derive(Serialize, Deserialize)]
struct TokenCache {
    access_token: String,
    refresh_token: Option<String>,
    expires_at: u64,
}

#[derive(Deserialize)]
struct DeviceCodeResponse {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    interval: u64,
}

#[derive(Deserialize, Default)]
struct TokenResponse {
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
    token_type: Option<String>,
    scope: Option<String>,
    #[serde(default)]
    error: String,
    #[serde(default)]
    error_description: String,
}

fn cache_path() -> std::path::PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join(".onenote_exporter_token.json")
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn load_cache() -> Option<TokenCache> {
    let data = std::fs::read_to_string(cache_path()).ok()?;
    serde_json::from_str(&data).ok()
}

fn save_cache(cache: &TokenCache) -> Result<()> {
    let path = cache_path();
    let data = serde_json::to_string_pretty(cache)?;

    #[cfg(unix)]
    {
        use std::fs::OpenOptions;
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .context("Failed to create token cache file")?;
        file.write_all(data.as_bytes())?;
        // Tighten any pre-existing file that may have been created with looser mode
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }

    #[cfg(not(unix))]
    std::fs::write(&path, data)?;

    Ok(())
}

/// Returned by `start_device_flow` — pass `device_code` to `poll_device_flow`.
#[derive(Debug, Clone, Serialize)]
pub struct DeviceCodeInfo {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
}

/// Returns true if a valid (non-expired) token is cached locally.
pub fn is_authenticated() -> bool {
    load_cache().map_or(false, |c| c.expires_at > now_secs() + 60)
}

/// Initiates a new device code flow and returns the info to show the user.
/// Does NOT block — call `poll_device_flow` in a loop to wait for sign-in.
pub async fn start_device_flow(client: &reqwest::Client) -> Result<DeviceCodeInfo> {
    let client_id = effective_client_id();

    let raw: serde_json::Value = client
        .post(format!("{}/devicecode", AUTHORITY))
        .form(&[("client_id", client_id.as_str()), ("scope", SCOPES)])
        .send()
        .await?
        .json()
        .await?;

    if let Some(_err) = raw.get("error") {
        let desc = raw
            .get("error_description")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown error");
        return Err(anyhow!("Microsoft auth error: {}", desc));
    }

    let dc: DeviceCodeResponse = serde_json::from_value(raw)
        .context("Unexpected response from Microsoft device code endpoint")?;

    Ok(DeviceCodeInfo {
        device_code: dc.device_code,
        user_code: dc.user_code,
        verification_uri: dc.verification_uri,
        expires_in: dc.expires_in,
        interval: dc.interval,
    })
}

/// Polls the token endpoint once. Returns `Ok(None)` if still pending,
/// `Ok(Some(token))` when authenticated, or an error if expired/denied.
pub async fn poll_device_flow(
    client: &reqwest::Client,
    device_code: &str,
) -> Result<Option<String>> {
    let client_id = effective_client_id();

    let resp: TokenResponse = client
        .post(format!("{}/token", AUTHORITY))
        .form(&[
            ("client_id", client_id.as_str()),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("device_code", device_code),
        ])
        .send()
        .await?
        .json()
        .await?;

    if resp.error == "authorization_pending" {
        return Ok(None);
    }
    if !resp.error.is_empty() {
        return Err(anyhow!("Auth error: {}", resp.error_description));
    }

    let cache = TokenCache {
        access_token: resp
            .access_token
            .clone()
            .ok_or_else(|| anyhow!("No access token"))?,
        refresh_token: resp.refresh_token,
        expires_at: now_secs() + resp.expires_in.unwrap_or(3600),
    };
    save_cache(&cache)?;
    Ok(Some(cache.access_token))
}

pub fn clear_cache() {
    let _ = std::fs::remove_file(cache_path());
}

pub async fn get_token(client: &reqwest::Client) -> Result<String> {
    let client_id = effective_client_id();

    if let Some(cache) = load_cache() {
        if cache.expires_at > now_secs() + 300 {
            return Ok(cache.access_token);
        }
        if let Some(ref rt) = cache.refresh_token {
            if let Ok(refreshed) = do_refresh(client, &client_id, rt).await {
                save_cache(&refreshed)?;
                return Ok(refreshed.access_token);
            }
        }
    }

    device_code_flow(client, &client_id).await
}

async fn do_refresh(
    client: &reqwest::Client,
    client_id: &str,
    refresh_token: &str,
) -> Result<TokenCache> {
    let resp: TokenResponse = client
        .post(format!("{}/token", AUTHORITY))
        .form(&[
            ("client_id", client_id),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("scope", SCOPES),
        ])
        .send()
        .await?
        .json()
        .await?;

    if !resp.error.is_empty() {
        return Err(anyhow!("Token refresh failed: {}", resp.error_description));
    }

    Ok(TokenCache {
        access_token: resp
            .access_token
            .ok_or_else(|| anyhow!("No access token in refresh response"))?,
        refresh_token: resp.refresh_token,
        expires_at: now_secs() + resp.expires_in.unwrap_or(3600),
    })
}

async fn device_code_flow(client: &reqwest::Client, client_id: &str) -> Result<String> {
    let raw: serde_json::Value = client
        .post(format!("{}/devicecode", AUTHORITY))
        .form(&[("client_id", client_id), ("scope", SCOPES)])
        .send()
        .await?
        .json()
        .await?;

    if let Some(err) = raw.get("error") {
        let desc = raw
            .get("error_description")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown error");
        // Friendly hint for the most common setup mistake
        let hint = if desc.contains("must be marked as 'mobile'") || desc.contains("70002") {
            "\n  → In your Azure app: Authentication → Advanced settings → Allow public client flows = Yes"
        } else {
            ""
        };
        return Err(anyhow!("Microsoft auth error: {}{}", desc, hint));
    }

    let dc: DeviceCodeResponse = serde_json::from_value(raw)
        .context("Unexpected response from Microsoft device code endpoint")?;

    eprintln!("\n\x1b[1;33mMicrosoft Login Required\x1b[0m");
    eprintln!("\n  1. Open  \x1b[4m{}\x1b[0m", dc.verification_uri);
    eprintln!("  2. Enter \x1b[1;36m{}\x1b[0m\n", dc.user_code);

    let deadline = now_secs() + dc.expires_in;

    loop {
        tokio::time::sleep(tokio::time::Duration::from_secs(dc.interval)).await;

        if now_secs() > deadline {
            return Err(anyhow!("Device code expired — run the command again."));
        }

        let resp: TokenResponse = client
            .post(format!("{}/token", AUTHORITY))
            .form(&[
                ("client_id", client_id),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("device_code", &dc.device_code),
            ])
            .send()
            .await?
            .json()
            .await?;

        if resp.error == "authorization_pending" {
            continue;
        }
        if !resp.error.is_empty() {
            return Err(anyhow!("Auth error: {}", resp.error_description));
        }

        let token_type = resp.token_type.clone().unwrap_or_default();
        let granted_scope = resp.scope.clone().unwrap_or_default();
        eprintln!("  token_type: {}", token_type);
        eprintln!("  scope: {}", granted_scope);

        let cache = TokenCache {
            access_token: resp
                .access_token
                .clone()
                .ok_or_else(|| anyhow!("No access token"))?,
            refresh_token: resp.refresh_token,
            expires_at: now_secs() + resp.expires_in.unwrap_or(3600),
        };
        save_cache(&cache)?;
        eprintln!("\x1b[32m✓ Authenticated\x1b[0m\n");
        return Ok(cache.access_token);
    }
}
