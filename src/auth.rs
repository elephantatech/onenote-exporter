use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

const DEFAULT_CLIENT_ID: &str = "d3590ed6-52b3-4102-aeff-aad2292ab01c";
const AUTHORITY: &str = "https://login.microsoftonline.com/common/oauth2/v2.0";
const SCOPES: &str = "Notes.Read.All offline_access";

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

pub fn clear_cache() {
    let _ = std::fs::remove_file(cache_path());
}

pub async fn get_token(client: &reqwest::Client) -> Result<String> {
    let client_id = std::env::var("ONENOTE_CLIENT_ID")
        .unwrap_or_else(|_| DEFAULT_CLIENT_ID.to_string());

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
        access_token: resp.access_token.ok_or_else(|| anyhow!("No access token in refresh response"))?,
        refresh_token: resp.refresh_token,
        expires_at: now_secs() + resp.expires_in.unwrap_or(3600),
    })
}

async fn device_code_flow(client: &reqwest::Client, client_id: &str) -> Result<String> {
    let dc: DeviceCodeResponse = client
        .post(format!("{}/devicecode", AUTHORITY))
        .form(&[("client_id", client_id), ("scope", SCOPES)])
        .send()
        .await?
        .json()
        .await?;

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

        let cache = TokenCache {
            access_token: resp.access_token.clone().ok_or_else(|| anyhow!("No access token"))?,
            refresh_token: resp.refresh_token,
            expires_at: now_secs() + resp.expires_in.unwrap_or(3600),
        };
        save_cache(&cache)?;
        eprintln!("\x1b[32m✓ Authenticated\x1b[0m\n");
        return Ok(cache.access_token);
    }
}
