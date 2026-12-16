"""Microsoft Graph API authentication using MSAL device code flow."""

import os
import stat
from pathlib import Path

import msal


SCOPES = ["Notes.Read.All", "offline_access"]
TOKEN_CACHE_PATH = Path.home() / ".onenote_exporter_token.json"

# Azure AD app — set via env or use the well-known Microsoft Office client
# Users can override with their own registered app via ONENOTE_CLIENT_ID env var.
# Default: Microsoft Office public client (works for personal & work accounts)
DEFAULT_CLIENT_ID = "d3590ed6-52b3-4102-aeff-aad2292ab01c"
AUTHORITY = "https://login.microsoftonline.com/common"


def _load_cache() -> msal.SerializableTokenCache:
    cache = msal.SerializableTokenCache()
    if TOKEN_CACHE_PATH.exists():
        cache.deserialize(TOKEN_CACHE_PATH.read_text())
    return cache


def _save_cache(cache: msal.SerializableTokenCache) -> None:
    if not cache.has_state_changed:
        return
    # Write with owner-only permissions (0600) so the token isn't
    # world-readable. Use low-level open to set mode atomically on create.
    fd = os.open(TOKEN_CACHE_PATH, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    try:
        os.write(fd, cache.serialize().encode())
    finally:
        os.close(fd)
    # Tighten permissions on any pre-existing file that had looser mode
    TOKEN_CACHE_PATH.chmod(0o600)


def get_token(console=None) -> str:
    """Return a valid access token, triggering device-code login if needed."""
    from rich.console import Console
    con = console or Console()

    client_id = os.environ.get("ONENOTE_CLIENT_ID", DEFAULT_CLIENT_ID)
    cache = _load_cache()

    app = msal.PublicClientApplication(
        client_id,
        authority=AUTHORITY,
        token_cache=cache,
    )

    accounts = app.get_accounts()
    if accounts:
        result = app.acquire_token_silent(SCOPES, account=accounts[0])
        if result and "access_token" in result:
            _save_cache(cache)
            return result["access_token"]

    # Initiate device code flow
    flow = app.initiate_device_flow(scopes=SCOPES)
    if "user_code" not in flow:
        raise RuntimeError(f"Failed to create device flow: {flow.get('error_description')}")

    con.print("\n[bold yellow]Microsoft Login Required[/bold yellow]")
    con.print(f"\n1. Open [link]{flow['verification_uri']}[/link]")
    con.print(f"2. Enter code: [bold cyan]{flow['user_code']}[/bold cyan]\n")

    result = app.acquire_token_by_device_flow(flow)

    if "access_token" not in result:
        raise RuntimeError(f"Auth failed: {result.get('error_description', result)}")

    _save_cache(cache)
    con.print("[green]✓ Authenticated successfully[/green]")
    return result["access_token"]


def clear_token_cache() -> None:
    if TOKEN_CACHE_PATH.exists():
        TOKEN_CACHE_PATH.unlink()
