# Architecture

## Module map

| Module | File | Purpose |
|--------|------|---------|
| `main` | `src/main.rs` | CLI parsing, dispatch. No `#[tokio::main]` — wry needs the main thread on macOS |
| `app` | `src/app.rs` | Desktop window: starts tokio in a background std::thread, hands main thread to wry/tao |
| `auth` | `src/auth.rs` | Microsoft OAuth2 device code flow; token cache at `~/.onenote_exporter_token.json` (0o600) |
| `onenote` | `src/onenote.rs` | Microsoft Graph API client: notebooks → sections → pages → HTML content |
| `converter` | `src/converter.rs` | HTML → Markdown via `html2md` + post-processing |
| `logseq` | `src/logseq.rs` | Writes Logseq page format (`title::`, block outline with `- ` prefix) |
| `analyzer` | `src/analyzer.rs` | Three-layer privacy gate + public-worthiness scoring |
| `ollama` | `src/ollama.rs` | Ollama API types: completions, streaming chat, vision (image description) |
| `export` | `src/export.rs` | Full export pipeline: auth → fetch pages → extract images → Markdown → Logseq + public |
| `reformat` | `src/reformat.rs` | Bulk reformat (structure cleanup) and explain (add command explanations) |
| `review` | `src/review.rs` | axum 0.8 server: review UI + workflow API endpoints |

## Data flow

```
Microsoft Graph API
        │
        ▼ (bearer token from auth.rs)
onenote.rs  → raw HTML per page
        │
        ├── extract_images() → download Graph resource URLs → save to assets/
        │                   └── ollama vision → alt text
        ▼
converter.rs → Markdown
        │
        ├── logseq.rs → output/logseq/pages/{slug}.md
        │
        └── analyzer.rs ──────────────────────────────────┐
              │                                            │
              ├── Gate 1: keyword regex (private/PII)      │
              ├── Gate 2: heuristic score                  │
              └── Gate 3: Ollama LLM (fail-closed)         │
                                                           ▼
                                                 output/public/{category}/{slug}.md
```

## Threading model

macOS `WKWebView` (used by wry) **must** run on the main thread. `#[tokio::main]` also claims the main thread. The two cannot coexist.

**Solution:** `main()` is a plain `fn`. For CLI subcommands, a tokio runtime is created manually with `tokio::runtime::Builder::new_multi_thread().build()`. For the desktop app (`app::run()`), the axum server starts in a `std::thread` with its own tokio runtime, while the main thread runs the wry event loop.

```
main thread                 background std::thread
──────────────────          ──────────────────────────────
EventLoop::new()            tokio::runtime::Runtime::new()
WindowBuilder::new()   ←──  ready_tx.send(port)
WebViewBuilder → axum        axum::serve(listener, app)
event_loop.run()            export / review / auth handlers
```

## Privacy model (three layers)

The privacy gate in `analyzer.rs` runs in order. All three must pass for a note to be marked public:

1. **Keyword gate** (`PRIVATE_RE`): regex over title + body. Any match → blocked immediately. Never reaches Ollama. This is the cheapest and fastest check.

2. **Heuristic floor** (`heuristic_score`): keyword count, code blocks, headers, word count. Score below `PUBLIC_THRESHOLD` (0.4) → blocked. Ollama is not called for borderline-private notes.

3. **LLM gate** (`analyze_with_ollama`): Ollama classifies the note. `PRIVATE: yes` → blocked regardless of `PUBLIC:` field. Parsing failure → `PRIVATE: yes` (fail-closed). A second independent PII regex (`PII_RE`) runs after the LLM to catch structural patterns (SSN, email, credit card numbers, AWS keys, Slack tokens) the LLM might have missed.

## Security model

| Threat | Defence |
|--------|---------|
| Path traversal via LLM category output | `sanitise_dirname()` allowlist: `[a-z0-9-]{1,32}` only. `canonical_base.join()` + `starts_with` assertion. |
| DNS rebinding (reading note content via rebound hostname) | `host_guard` middleware checks `Host` header on **all** HTTP methods |
| CSRF (cross-origin POST) | `host_guard` additionally checks `Origin` header on non-safe methods when present |
| YAML frontmatter injection | `yaml_quote()` escapes `\`, `"`, `\n`, `\r` before writing to frontmatter |
| Token file readable by other users | `save_cache()` creates the file with `0o600` permissions; re-tightens pre-existing files |
| Prompt injection via note content | System prompt instructs Ollama to ignore content inside `--- NOTE START ---` delimiters |
