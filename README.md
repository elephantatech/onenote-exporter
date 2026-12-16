# OneNote → Logseq Exporter

Export all your Microsoft OneNote notebooks to Logseq-compatible Markdown, and automatically identify notes worth sharing as a public knowledge base. Built in Rust with local AI classification via Ollama.

## Features

- **Full export** — all notebooks, sections, and pages via Microsoft Graph API
- **Logseq format** — `title::` / `tags::` properties, block-outline structure, `logseq/config.edn`
- **Local AI classification** — uses your local Ollama models (Gemma, Qwen, DeepSeek, …) to identify public-worthy notes — no data leaves your machine
- **Heuristic fallback** — keyword + structure scoring works without Ollama
- **Organised output** — public notes sorted by category (python, devops, git, linux, ai-ml, …)
- **Device code auth** — no web server needed; login with a browser code

## Quick Start

### 1. Build

```bash
# Requires Rust 1.75+ (https://rustup.rs)
git clone <this-repo>
cd onenote_exporter
cargo build --release
# Binary is at: target/release/onenote-export
```

Or run directly with cargo:

```bash
cargo run --release -- --help
```

### 2. Export everything

```bash
cargo run --release -- export
```

On first run you'll see a login prompt:

```
Microsoft Login Required

  1. Open  https://microsoft.com/devicelogin
  2. Enter ABCD-EFGH
```

After login the export runs and writes:

```
output/
├── logseq/           ← Open this folder in Logseq as a new graph
│   ├── pages/        ← All your notes as .md files
│   └── logseq/
│       └── config.edn
└── public/           ← Notes flagged as public-worthy
    ├── README.md     ← Auto-generated index
    ├── python/
    ├── devops/
    ├── git/
    └── ...
```

### 3. Open in Logseq

1. Open Logseq
2. **Add Graph** → select `output/logseq/`
3. All pages appear immediately with notebook/section hierarchy

### 4. Use the public notes as a GitHub repo

```bash
cp -r output/public ~/projects/my-knowledge-base
cd ~/projects/my-knowledge-base
git init && git add . && git commit -m "Initial knowledge base from OneNote"
gh repo create my-knowledge-base --public --push
```

## Options

```bash
# List your notebooks first
cargo run --release -- notebooks

# Export only one notebook
cargo run --release -- export --notebook "Work Notes"

# Use local Ollama AI for smarter classification (default model: gemma4:latest)
cargo run --release -- export --use-ollama

# Use a different local model
cargo run --release -- export --use-ollama --model qwen3.5:9b
cargo run --release -- export --use-ollama --model deepseek-r1:14b

# Custom Ollama server
cargo run --release -- export --use-ollama --ollama-url http://192.168.1.10:11434

# Preview without writing files
cargo run --release -- export --dry-run

# Only generate public notes (skip Logseq output)
cargo run --release -- export --public-only

# Custom output directories
cargo run --release -- export \
  --logseq-dir ~/Documents/logseq-graph \
  --public-dir ~/projects/knowledge-base

# Log out / clear saved token
cargo run --release -- logout
```

## Local Models (Ollama)

The `--use-ollama` flag classifies each note using your local LLM — no API keys, no data sent to the cloud.

| Model | Speed | Quality |
|-------|-------|---------|
| `gemma4:latest` (default) | ★★★ | ★★★★★ |
| `qwen3.5:9b` | ★★★★★ | ★★★★ |
| `deepseek-r1:14b` | ★★★ | ★★★★★ |

Without `--use-ollama`, a fast keyword + structure heuristic runs instead.

## Privacy Model

Notes are run through three independent gates before being written to `output/public/`:

| Gate | What it checks | When |
|------|---------------|------|
| **1 (keywords)** | Passwords, tokens, API keys, personal terms | Before AI call |
| **Heuristic floor** | Note must score ≥ 0.4 on its own; AI can only say *no*, never promote | Before AI call |
| **AI prompt** | Explicit `PRIVATE: yes\|no` field — fail-closed if missing or yes | AI response |
| **2 (structural PII)** | SSN, email, card numbers, AWS/GitHub/Slack keys, phone numbers | After AI response |

## Azure App Registration (Optional)

The tool uses the Microsoft Office public client by default. If you hit auth issues:

1. Go to [portal.azure.com](https://portal.azure.com) → App registrations → New registration
2. Name: `onenote-exporter`, Accounts: **Personal Microsoft accounts only**
3. Redirect URI: `https://login.microsoftonline.com/common/oauth2/nativeclient`
4. API permissions: `Notes.Read.All` (delegated)
5. Set your Client ID:

```bash
export ONENOTE_CLIENT_ID=your-client-id-here
```

## Project Structure

```
src/
├── main.rs        # CLI (clap) + export orchestration
├── auth.rs        # MSAL device code flow + 0600 token cache
├── onenote.rs     # Graph API client (notebooks/sections/pages + pagination)
├── converter.rs   # HTML → Markdown (html2md + cleanup)
├── logseq.rs      # Logseq page format + file writer
└── analyzer.rs    # Heuristic scoring + Ollama AI analysis
```
