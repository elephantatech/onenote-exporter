# Contributing to OneNote Exporter

Thank you for your interest in contributing! This document covers how to build, test, and submit changes.

## Before you start

- Check the [open issues](https://github.com/elephantatech/onenote-exporter/issues) to see what's planned or in progress
- For significant changes, open an issue first to discuss the approach before writing code
- Please follow the [Code of Conduct](CODE_OF_CONDUCT.md)

## Development setup

### Prerequisites

- [Rust](https://rustup.rs) (stable toolchain)
- [Ollama](https://ollama.ai) running locally (for testing AI features)
- A free Azure app registration — see [docs/AZURE_SETUP.md](docs/AZURE_SETUP.md)

### Build

```bash
git clone https://github.com/elephantatech/onenote-exporter
cd onenote-exporter
cargo build
```

For the release binary:
```bash
cargo build --release
```

### Linux only

Install WebKitGTK before building:
```bash
sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev
```

## Running tests

```bash
cargo test --all
```

The test suite covers `src/analyzer.rs` (privacy gate, heuristic scoring, category sanitisation) and `src/reformat.rs` (tech note detection, Logseq property splitting). Tests run offline — no Ollama or Microsoft Graph API calls are made.

## Code conventions

Before submitting a PR, make sure these pass locally:

```bash
# Formatting — must be clean (CI checks this)
cargo fmt --all

# Linting — must have zero warnings (CI runs -D warnings)
cargo clippy --all-targets -- -D warnings

# Tests
cargo test --all
```

Key conventions:
- No `unwrap()` or `expect()` in production code paths — use `?` or handle errors explicitly
- New public functions in `src/analyzer.rs`, `src/reformat.rs`, or `src/logseq.rs` should have a unit test
- Logseq property lines (`key:: value`) must be preserved by any LLM rewrite — use `split_props()` / `rejoin_props()` from `reformat.rs`
- All HTML inserted into `assets/app.html` via JavaScript must go through the `esc()` helper to prevent XSS
- All API routes in `review.rs` are protected by the host guard middleware — no new routes should bypass it

## Project structure

```
src/
  main.rs       CLI parsing and dispatch
  app.rs        Desktop window (wry + tao)
  review.rs     axum HTTP server and all API routes
  export.rs     Microsoft Graph API export
  analyzer.rs   Three-layer privacy gate
  ollama.rs     LLM provider abstraction (Ollama/Anthropic/OpenAI/Custom)
  reformat.rs   Bulk reformat and explain
  auth.rs       Microsoft OAuth2 device code flow
  logseq.rs     Logseq Markdown page rendering
  converter.rs  HTML → Markdown conversion
  onenote.rs    OneNote API types
assets/
  app.html      Single-file SPA (~1600 lines) — all UI panels
docs/           GitHub Pages site (Jekyll)
```

## Submitting a PR

1. Fork the repo and create a branch from `main`
2. Make your changes
3. Run `cargo fmt --all`, `cargo clippy --all-targets -- -D warnings`, and `cargo test --all`
4. Push and open a pull request against `main`
5. CI runs automatically on macOS, Ubuntu, and Windows — all three must pass

PR descriptions should explain **why** the change is needed, not just what it does.

## Reporting bugs

Open an issue with:
- Your OS and version
- Steps to reproduce
- What you expected vs what happened
- Any error output from the terminal

For security issues, please open a GitHub issue marked `[security]` rather than a public discussion.
