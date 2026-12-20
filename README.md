# OneNote Exporter

[![CI](https://github.com/elephantatech/onenote-exporter/actions/workflows/ci.yml/badge.svg)](https://github.com/elephantatech/onenote-exporter/actions/workflows/ci.yml)

Export all your Microsoft OneNote notebooks to Logseq-compatible Markdown, review and rewrite notes with a local Ollama LLM (or Anthropic/OpenAI), and curate the best ones into a clean public knowledge base.

**[📖 Documentation site](https://elephantatech.github.io/onenote-exporter/)** · **[📦 Download v0.1.0-alpha](https://github.com/elephantatech/onenote-exporter/releases/tag/v0.1.0-alpha)**

## Screenshots

| Auth | Export |
|------|--------|
| ![Auth panel](docs/screenshots/auth.png) | ![Export panel](docs/screenshots/export.png) |

| Review | Settings (LLM) |
|--------|---------------|
| ![Review panel](docs/screenshots/review.png) | ![Settings panel](docs/screenshots/settings.png) |

![Bulk Reformat panel](docs/screenshots/bulk_reformat.png)

## Quick start

```bash
# Build
cargo build --release

# Open the desktop app (no arguments)
./target/release/onenote-export
```

The app opens a native macOS window. Sign in with your Microsoft account on the **Auth** panel, then export and review your notes — all in one place.

## First-time setup

> **⚠️ Do the Azure setup before building.** You need a free Azure app registration to authenticate with the Microsoft Graph API. See [docs/AZURE_SETUP.md](docs/AZURE_SETUP.md) for the full walkthrough (about 5 minutes).

Set your client ID before first run:

```bash
# macOS / Linux
export ONENOTE_CLIENT_ID=your-azure-app-client-id
./target/release/onenote-export

# Windows (PowerShell)
$env:ONENOTE_CLIENT_ID="your-azure-app-client-id"
.\target\release\onenote-export.exe
```

Or configure it in the app under **Settings → Microsoft**.

### Platform requirements

| Platform | Requirement |
|----------|-------------|
| **macOS 12+** | Nothing extra — works out of the box |
| **Windows 10+** | WebView2 runtime (ships with Edge / Windows 10+) |
| **Linux** | `sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev` |

## Desktop app workflow

1. **Auth panel** — connect your Microsoft account via device code flow
2. **Export panel** — pull all notebooks from OneDrive, convert to Markdown; images are downloaded locally
3. **Review panel** — read each note, rewrite with AI, then Approve or Reject
   - Approved notes are written to `output/public/` for publishing
   - Use **Bulk Rewrite** to run a prompt across many notes at once; rewritten notes get a `✎ bulk changed` status so you can review them before approving
4. **Settings** — configure LLM provider (Ollama, Anthropic, OpenAI, or custom), model, Ollama context window size, and output directories

## CLI reference

| Command | Description |
|---------|-------------|
| `onenote-export` | Open the desktop app (default) |
| `onenote-export export` | Headless export to `output/logseq/` |
| `onenote-export reformat` | Bulk reformat or explain notes with AI |
| `onenote-export notebooks` | List your OneNote notebooks |
| `onenote-export logout` | Clear the saved auth token |

### Export options

```
--logseq-dir <PATH>     Output directory for Logseq graph   [default: output/logseq]
--public-dir <PATH>     Output directory for public notes   [default: output/public]
--use-ollama            Use Ollama to classify notes during export
--notebook <NAME>       Only export this notebook
--dry-run               Analyse without writing files
```

Global options (apply to all CLI commands):

```
--model <MODEL>         Ollama model name  [default: gemma4:latest]
--ollama-url <URL>      Ollama server URL  [default: http://localhost:11434]
```

### Reformat options

```
--mode <MODE>    reformat | explain | both   [default: explain]
--notebook       Filter by notebook name
--dry-run        Show what would change without writing
```

**`explain` mode** adds blockquote explanations below each shell command and CLI flag in tech notes.  
**`reformat` mode** cleans up structure: normalize headers, fix bullets, improve code block language tags.

## Output structure

```
output/
  logseq/
    pages/          Markdown files in Logseq block format
                    (title::, tags::, public-confidence:: properties)
    assets/         Images extracted from OneNote pages
  public/           Manually approved notes only — written when you
                    click Approve in the Review panel
```

## LLM providers

Configure the LLM in **Settings → LLM tab**:

| Provider | Notes |
|----------|-------|
| **Ollama** (default) | Local, free, private. Model list fetched live from your Ollama instance. |
| **Anthropic** | Claude models. Requires an API key. |
| **OpenAI** | GPT models. Requires an API key. |
| **Custom** | Any OpenAI-compatible endpoint (LM Studio, llama.cpp server, etc.). |

## Building a macOS .app bundle

```bash
cargo install cargo-bundle
cargo bundle --release
# → target/release/bundle/osx/OneNote Exporter.app
```

## Architecture

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Azure setup

See [docs/AZURE_SETUP.md](docs/AZURE_SETUP.md).
