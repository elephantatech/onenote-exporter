# OneNote → Logseq Exporter

Export all your Microsoft OneNote notebooks to Logseq-compatible Markdown, and automatically identify notes worth sharing as a public knowledge base.

## Features

- **Full export** — all notebooks, sections, and pages via Microsoft Graph API
- **Logseq format** — proper `title::`, `tags::`, block-outline structure, and `logseq/config.edn`
- **Public detection** — heuristic scoring (or Claude AI) flags notes worth sharing publicly
- **Organized output** — public notes sorted by category (python, devops, git, linux, ai-ml, …)
- **Device code auth** — no web server needed; login with a browser code

## Quick Start

### 1. Install

```bash
# Requires Python 3.13+ and uv
git clone <this-repo>
cd onenote_exporter
uv sync
uv pip install -e .
```

### 2. Export everything

```bash
uv run onenote-export export
```

On first run you'll see a login prompt:

```
Microsoft Login Required

1. Open https://microsoft.com/devicelogin
2. Enter code: ABCD-EFGH
```

After login, the export runs and writes:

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
uv run onenote-export notebooks

# Export only one notebook
uv run onenote-export export --notebook "Work Notes"

# Use Claude AI for smarter public detection (needs ANTHROPIC_API_KEY)
export ANTHROPIC_API_KEY=sk-ant-...
uv run onenote-export export --use-claude-ai

# Preview what would be exported (no files written)
uv run onenote-export export --dry-run

# Only generate the public notes (skip Logseq output)
uv run onenote-export export --public-only

# Custom output directories
uv run onenote-export export \
  --logseq-dir ~/Documents/logseq-graph \
  --public-dir ~/projects/knowledge-base

# Log out / clear token
uv run onenote-export logout
```

## How Public Detection Works

Each note is scored on:

| Signal | Weight |
|--------|--------|
| Public-worthy keywords (how-to, guide, tip, snippet, …) | +0.4 |
| Contains code blocks | +0.25 |
| Has section headers (structured) | +0.15 |
| Substantial word count (200+) | +0.15 |

Notes scoring ≥ 0.4 are written to `output/public/`. Notes containing passwords, API keys, personal info, or other private signals are excluded automatically.

With `--use-claude-ai`, Claude Haiku analyzes each note for semantic public value at low cost (~$0.001/note).

## Azure App Registration (Optional)

The tool uses the Microsoft Office public client by default, which works for most personal Microsoft accounts. If you hit auth issues or want your own app:

1. Go to [portal.azure.com](https://portal.azure.com) → App registrations → New registration
2. Name: `onenote-exporter`, Account type: **Personal Microsoft accounts only**
3. Redirect URI: `https://login.microsoftonline.com/common/oauth2/nativeclient`
4. API permissions: `Notes.Read.All` (delegated)
5. Set your Client ID:

```bash
export ONENOTE_CLIENT_ID=your-client-id-here
```

## Project Structure

```
src/onenote_exporter/
├── auth.py        # MSAL device code flow
├── onenote.py     # Graph API client (notebooks/sections/pages)
├── converter.py   # HTML → Markdown (html2text)
├── logseq.py      # Logseq page format + file writer
├── analyzer.py    # Public-worthiness scoring
└── cli.py         # Click CLI
```
