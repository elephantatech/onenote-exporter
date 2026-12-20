---
layout: page
title: Azure Setup Guide
nav_order: 2
---

# Azure App Registration Setup

> **Do this before building or running the app.** The app cannot connect to your OneNote notebooks without a Client ID from this setup.

You need a free Microsoft Entra (Azure AD) app registration to use the Microsoft Graph OneNote API. This takes about 5 minutes and costs nothing on the free Entra ID tier.

## Who needs this

Everyone. Even personal Microsoft accounts (Outlook.com / Hotmail / Live / Xbox) require an app registration. Microsoft's own first-party app IDs are blocked for delegated use and do not work reliably for personal accounts.

## Step-by-step

### 1. Create the app

Go to **https://aka.ms/AppRegistrations** (signs you in with your personal Microsoft account automatically — no Azure subscription needed).

Click **+ New registration**.

- **Name:** `OneNote Exporter` (or anything you like)
- **Supported account types:** Select **Personal Microsoft accounts only**
- **Redirect URI:** leave blank
- Click **Register**

### 2. Copy your Client ID

On the Overview page, copy the **Application (client) ID** — a UUID like `f3e03a0c-61c7-400f-ae49-3025c07d0cef`. You will need this in Step 5.

### 3. Enable device code flow

Click **Authentication** in the left menu.

Scroll to **Advanced settings** at the bottom of the page.

Set **Allow public client flows** → toggle to **Yes**.

Click **Save**.

> This is required. Without it you get: `AADSTS70002: The client must be a public client (Allow public client flows = Yes)`.

### 4. Add OneNote permissions

Click **API permissions** → **+ Add a permission** → **Microsoft Graph** → **Delegated permissions**.

Search for `Notes.Read` and tick it.

Click **Add permissions**.

Your permissions list should show:
- `User.Read` (added by default)
- `Notes.Read` (just added)

> **Important:** Use `Notes.Read`, **not** `Notes.Read.All`. The `All` variant is not supported on personal Microsoft accounts and returns `401 Unauthorized`.

### 5. Configure the exporter

**Option A — Environment variable (recommended for CLI use):**

```bash
export ONENOTE_CLIENT_ID=your-client-id-here
```

Add this to `~/.zshrc` or `~/.bash_profile` to make it permanent.

**Option B — Settings panel (desktop app):**

Open the app → **Settings** → **Microsoft** tab → paste your Client ID → Save.

### 6. Verify

```bash
./target/release/onenote-export notebooks
```

You should see a device code prompt:

```
Microsoft Login Required

  1. Open  https://www.microsoft.com/link
  2. Enter XXXXXXXX
```

Enter the code at that URL, sign in with your Microsoft account, and accept the permissions. The command will then list your notebooks.

Alternatively, use the **Auth** panel in the desktop app — it shows the code with Copy and Open buttons.

---

## Troubleshooting

| Error | Cause | Fix |
|-------|-------|-----|
| `users cannot consent to first-party apps` | Using a Microsoft-owned client ID | Create your own app registration (this guide) |
| `AADSTS70002: must be marked as mobile/native` | "Allow public client flows" is off | Authentication → Advanced settings → Allow public client flows = Yes |
| `account does not exist in tenant 'Microsoft Services'` | App registered for org accounts only | Re-register with **Personal Microsoft accounts only** |
| `Notes.Read.All` scope returns `401` | Not supported on personal accounts | Use `Notes.Read` instead (see Step 4 above) |
| `AADSTS90094: Need admin approval` | Work/school account with admin-consent policy | Contact your IT admin, or use a personal account |
| Code expired before sign-in | Device codes expire in 15 minutes | Re-run the export or click Connect again in the Auth panel |
| Token cache error | Permissions issue on the cache file | `rm ~/.onenote_exporter_token.json` and retry |
| `No notes found` after export | Notes are in local `.one` files, not synced to OneDrive | Open the OneNote desktop app → File → Sync |
| Password-protected section returns empty | The API cannot read locked sections | Temporarily unlock the section in the OneNote app |
| Settings saved but client ID ignored | Env var `ONENOTE_CLIENT_ID` takes precedence over settings file | Unset the env var or update it to match |

## Notes on API limits

Microsoft Graph OneNote enforces per-app-per-user rate limits:

- **120 requests per minute** (burst ceiling)
- **400 requests per hour** (sustained ceiling — roughly one request every 9 seconds)

The exporter sleeps 500 ms between pages during export, which stays well under the sustained limit for typical notebook sizes. Very large notebooks (500+ pages with many embedded images) will take 30+ minutes. The desktop Export panel shows a live progress log so you can see it working.

Images are downloaded separately from page HTML. Each image counts as one request against the same quota.
