# OneNote Exporter

Export all your Microsoft OneNote notebooks to Logseq-compatible Markdown, review and rewrite notes with a local Ollama LLM, and publish the best ones to a public knowledge base.

## Quick start

```bash
# Build
cargo build --release

# Open the desktop app (no arguments)
./target/release/onenote-export
```

The app opens a native window. Sign in with your Microsoft account on the **Auth** panel, then export and review your notes — all in one place.

## CLI reference

| Command | Description |
|---------|-------------|
| `onenote-export` | Open the desktop app (default) |
| `onenote-export export` | Headless export to `output/logseq/` |
| `onenote-export review` | Browser-based review UI on port 8080 |
| `onenote-export reformat --mode explain` | Add explanations to tech notes |
| `onenote-export notebooks` | List your OneNote notebooks |
| `onenote-export logout` | Clear the saved auth token |

### Export options

```
--logseq-dir <PATH>     Output directory for Logseq graph  [default: output/logseq]
--public-dir <PATH>     Output directory for public notes  [default: output/public]
--use-ollama            Use local Ollama for note classification
--model <MODEL>         Ollama model                        [default: gemma4:latest]
--ollama-url <URL>      Ollama server URL                  [default: http://localhost:11434]
--notebook <NAME>       Only export this notebook
--dry-run               Analyse without writing files
```

### Reformat options

```
--mode <MODE>    reformat | explain | both   [default: explain]
--notebook       Filter by notebook name
--dry-run        Print diff without writing
```

## First-time setup

You need a free Azure app registration for the Microsoft Graph API. See [docs/AZURE_SETUP.md](docs/AZURE_SETUP.md) for the full walkthrough.

Set your client ID before first run:

```bash
export ONENOTE_CLIENT_ID=your-azure-app-client-id
./target/release/onenote-export
```

Or add it to your shell profile permanently.

## Output structure

```
output/
  logseq/
    pages/          Markdown files in Logseq block format
    assets/         Images extracted from OneNote pages
    logseq.edn      Logseq graph config
  public/
    README.md       Auto-generated index
    database/       Notes by category
    python/
    ...
```

## Building a macOS .app bundle

```bash
cargo install cargo-bundle
cargo bundle --release
# → target/release/bundle/osx/OneNote Exporter.app
```

## Architecture

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).
