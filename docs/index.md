---
layout: home
title: OneNote Exporter
---

# OneNote Exporter

Export all your Microsoft OneNote notebooks to Logseq-compatible Markdown using a local Ollama AI — with a native macOS desktop app built in Rust.

[![CI](https://github.com/elephantatech/onenote-exporter/actions/workflows/ci.yml/badge.svg)](https://github.com/elephantatech/onenote-exporter/actions/workflows/ci.yml)

**[⭐ Star on GitHub](https://github.com/elephantatech/onenote-exporter)** · **[📦 Download v0.1.0-alpha](https://github.com/elephantatech/onenote-exporter/releases/tag/v0.1.0-alpha)** · **[🐛 Report an Issue](https://github.com/elephantatech/onenote-exporter/issues)**

---

## Screenshots

<div style="display:grid;grid-template-columns:1fr 1fr;gap:16px;margin:24px 0">
  <div>
    <strong>Export Panel</strong><br>
    <img src="screenshots/export.png" alt="Export Panel" style="width:100%;border-radius:8px;border:1px solid #ddd">
  </div>
  <div>
    <strong>Review &amp; Rewrite</strong><br>
    <img src="screenshots/review.png" alt="Review Panel" style="width:100%;border-radius:8px;border:1px solid #ddd">
  </div>
  <div>
    <strong>Settings (LLM Providers)</strong><br>
    <img src="screenshots/settings.png" alt="Settings Panel" style="width:100%;border-radius:8px;border:1px solid #ddd">
  </div>
  <div>
    <strong>Bulk Reformat</strong><br>
    <img src="screenshots/bulk_reformat.png" alt="Bulk Reformat" style="width:100%;border-radius:8px;border:1px solid #ddd">
  </div>
</div>

---

## Features

- **Export** — connects to Microsoft Graph API, pulls every notebook → section → page, converts HTML to Markdown, downloads embedded images locally
- **AI Review** — local Ollama LLM rewrites and improves each note; supports Anthropic, OpenAI, and any OpenAI-compatible endpoint
- **Human-in-the-loop** — nothing is published automatically; you Approve each note individually
- **Bulk Rewrite** — run a custom prompt across many notes at once with run / pause / resume / cancel controls
- **Reformat & Explain** — cleans up Markdown structure and adds explanations under shell commands in tech notes
- **Privacy gate** — three-layer filter (keyword → heuristic → LLM) keeps private notes from being flagged as public
- **Native macOS app** — ~5MB binary, no Electron, built with wry + tao
- **CLI mode** — `export`, `reformat`, `notebooks`, `logout` subcommands

---

## Quick Start

> **⚠️ Do the Azure setup first.**
> Before building or running the app, you need a free Microsoft Azure app registration to access the OneNote API. It takes about 5 minutes and costs nothing.
> **[→ Azure Setup Guide](AZURE_SETUP)** — do this before anything else.

### Requirements

| Platform | Requirement |
|----------|-------------|
| **macOS 12+** | Nothing extra |
| **Windows 10+** | WebView2 (ships with Edge / Windows 10+) |
| **Linux** | `sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev` |

- [Rust](https://rustup.rs) to build from source
- [Ollama](https://ollama.ai) running locally (or an Anthropic/OpenAI API key)
- A free Azure app registration — **[set this up first](AZURE_SETUP)**

### Step 1 — Azure setup (5 minutes, one time only)

Go to **[Azure Setup Guide](AZURE_SETUP)** and follow the steps to register a free app. You'll get a **Client ID** (a GUID) that you'll need in Step 3.

### Step 2 — Build

```bash
git clone https://github.com/elephantatech/onenote-exporter
cd onenote-exporter
cargo build --release
```

### Step 3 — Run

```bash
export ONENOTE_CLIENT_ID=your-azure-client-id-from-step-1
./target/release/onenote-export
```

The app opens a native macOS window. Sign in with your Microsoft account via the **Auth** panel, then export and review your notes.

> **Tip:** You can also set your Client ID in the app under **Settings → Microsoft** instead of using the environment variable.

---

## How It Works

1. **Auth** — device code flow OAuth2 with your personal Microsoft account (no password stored)
2. **Export** — Microsoft Graph API fetches all notebooks; images are downloaded locally
3. **Review** — browse exported notes, rewrite with AI, approve what you want to keep
4. **Approve** — approved notes written to `output/public/` — nothing published automatically

---

## Documentation

- [Azure Setup Guide](AZURE_SETUP) — register a free app in 5 minutes
- [Architecture](ARCHITECTURE) — how the app works under the hood

---

## License

[MIT License](https://github.com/elephantatech/onenote-exporter/blob/main/LICENSE) · © 2026 elephantatech
