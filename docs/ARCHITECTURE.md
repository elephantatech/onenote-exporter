---
layout: page
title: Architecture
nav_order: 3
---

# Architecture

## Module map

| Module | File | Purpose |
|--------|------|---------|
| `main` | `src/main.rs` | CLI parsing and dispatch. Plain `fn main()` — wry needs the main thread on macOS |
| `app` | `src/app.rs` | Desktop window: starts tokio in a background `std::thread`, hands main thread to wry/tao |
| `auth` | `src/auth.rs` | Microsoft OAuth2 device code flow; token cache at `~/.onenote_exporter_token.json` (0o600) |
| `onenote` | `src/onenote.rs` | Microsoft Graph API client: notebooks → sections → pages → HTML content |
| `converter` | `src/converter.rs` | HTML → Markdown via `html2md` + post-processing cleanup |
| `logseq` | `src/logseq.rs` | Writes Logseq page format (`title::`, block outline with `- ` prefix, `public-confidence::` property) |
| `analyzer` | `src/analyzer.rs` | Three-layer privacy gate + public-worthiness scoring |
| `ollama` | `src/ollama.rs` | LLM client: Ollama streaming chat, Anthropic, OpenAI, custom endpoints; vision (image alt text) |
| `export` | `src/export.rs` | Full export pipeline: auth → fetch pages → extract images → Markdown → Logseq |
| `reformat` | `src/reformat.rs` | Bulk reformat (structure cleanup) and explain (add command explanations to tech notes) |
| `review` | `src/review.rs` | axum 0.8 server: review UI + all workflow API endpoints |

## Data flow

```
Microsoft Graph API
        │
        ▼ (bearer token from auth.rs)
onenote.rs  → raw HTML per page
        │
        ├── extract_images() → download Graph resource URLs → save to output/logseq/assets/
        │                   └── ollama vision → alt text (optional)
        ▼
converter.rs → Markdown
        │
        └── logseq.rs → output/logseq/pages/{slug}.md
                        (public-confidence:: + public-category:: in Logseq properties)

Review panel (user-driven)
        │
        └── Approve → output/public/{category}/{slug}.md
                      (clean YAML frontmatter, no Logseq block syntax)
```

The analyzer runs during export to score each note, but **never auto-writes to `output/public/`**. Only an explicit Approve action in the Review panel writes there.

## Threading model

macOS `WKWebView` (used by wry) **must** run on the main thread. `#[tokio::main]` also claims the main thread. The two cannot coexist.

**Solution:** `main()` is a plain `fn`. For CLI subcommands, a tokio runtime is created manually with `tokio::runtime::Builder::new_multi_thread()`. For the desktop app (`app::run()`), the axum server starts in a `std::thread` with its own tokio runtime, while the main thread runs the wry event loop.

```
main thread                    background std::thread
──────────────────             ──────────────────────────────
EventLoop::new()               tokio::runtime::Runtime::new()
WindowBuilder::new()   ←────   ready_tx.send((actual_port, token))
WebViewBuilder                 axum::serve(listener, app)
  → loads localhost URL        export / review / auth handlers
event_loop.run()
```

The server binds to **port 0** — the OS assigns an ephemeral port. The actual port and a 256-bit per-launch security token are sent to the main thread over a `std::sync::mpsc::channel` before the window is opened.

## Security model

| Threat | Defence |
|--------|---------|
| DNS rebinding (reading note content via rebound hostname) | `host_guard` middleware checks `Host` header on **all** HTTP methods; allows only `127.0.0.1:{actual_port}` |
| Cross-site request forgery | `host_guard` additionally checks `Origin` header on non-safe (mutating) methods |
| Token theft via browser tabs | Per-launch 256-bit CSPRNG token (`getrandom`), injected into the initial URL as `?t=` and required as `X-App-Token` on every subsequent API request |
| Path traversal via LLM category output | `sanitise_dirname()` allowlist: `[a-z0-9-]{1,32}` only; `canonical_base.join()` + `starts_with` assertion |
| YAML frontmatter injection | `yaml_quote()` escapes `\`, `"`, `\n`, `\r` before writing to YAML frontmatter |
| Token/config file readable by other users | Cache and config files created with `0o600` permissions; pre-existing files re-tightened |
| XSS in the review UI | All server-sourced values inserted into innerHTML go through `esc()` (HTML entity encoding) |
| Prompt injection via note content | System prompt instructs the LLM to treat content inside `--- NOTE START ---` delimiters as data, not instructions |
| API key exposure | API keys stored only in `~/.onenote_exporter_config.json` (0o600); never logged or included in SSE streams |

## Privacy model (three layers)

The privacy gate in `analyzer.rs` decides whether a note is public-worthy. All three layers must pass:

1. **Keyword gate** (`PRIVATE_RE`): regex over title + body. Any match → blocked immediately. Never reaches Ollama. Cheapest check; runs first.

2. **Heuristic floor** (`heuristic_score`): keyword count, code blocks, headers, word count. Score below `PUBLIC_THRESHOLD` (0.4) → blocked. Ollama is not called for borderline-private notes.

3. **LLM gate** (`analyze_with_ollama`): Ollama classifies the note. `PRIVATE: yes` → blocked regardless of `PUBLIC:` field. Parsing failure → `PRIVATE: yes` (fail-closed). A second independent PII regex (`PII_RE`) runs after the LLM to catch structural patterns the LLM might miss (SSN, email, credit card, AWS keys, Slack tokens).

## Note statuses

Notes in the Review panel have one of four statuses:

| Status | Meaning |
|--------|---------|
| `Pending` | Not yet reviewed |
| `BulkChanged` | Rewritten by Bulk Rewrite; awaiting human review |
| `Approved` | Written to `output/public/` by the user |
| `Rejected` | Marked as not suitable for publishing |

`BulkChanged` notes require a second explicit Approve before they reach `output/public/`. This is the human-in-the-loop gate for AI bulk rewrites.

## API routes

All routes require the `X-App-Token` header (or `?t=` query param for SSE).

| Route | Description |
|-------|-------------|
| `GET /` | Serves `assets/app.html` |
| `GET /api/status` | Auth state, note count, running flags |
| `POST /api/auth/start` | Start device code flow |
| `GET /api/auth/poll` | SSE: poll for auth completion |
| `POST /api/export/start` | SSE: run export with live progress |
| `GET /api/notes` | List all notes with status and metadata |
| `GET /api/notes/{id}` | Get a single note's content |
| `POST /api/notes/{id}/rewrite` | Stream a rewrite via SSE |
| `POST /api/notes/{id}/approve` | Write to `output/public/`, set Approved |
| `POST /api/notes/{id}/reject` | Set Rejected |
| `POST /api/notes/{id}/reset` | Restore original content, set Pending |
| `POST /api/notes/reset-all` | Reset all notes to Pending |
| `POST /api/notes/bulk-rewrite` | SSE: bulk rewrite with pause/resume/cancel |
| `POST /api/notes/bulk-rewrite/pause` | Pause the running bulk rewrite |
| `POST /api/notes/bulk-rewrite/resume` | Resume a paused bulk rewrite |
| `POST /api/notes/bulk-rewrite/cancel` | Cancel the running bulk rewrite |
| `POST /api/reformat/start` | SSE: bulk reformat/explain notes |
| `GET /api/settings` | Read LLM + path config |
| `POST /api/settings` | Save config to `~/.onenote_exporter_config.json` (0o600) |
| `GET /api/ollama-models` | Fetch available models from Ollama `/api/tags` |
| `GET /api/llm-test` | Test the configured LLM connection |
| `GET /api/open-folder` | Open a known output folder in Finder |
| `GET /api/open-url` | Open a Microsoft device-login URL in the system browser |
