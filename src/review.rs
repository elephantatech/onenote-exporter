use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use axum::extract::{Path, State};
use axum::http::Request;
use axum::http::StatusCode;
use axum::middleware::{self as axum_mw, Next};
use axum::response::sse::{Event, Sse};
use axum::response::{Html, IntoResponse};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::StreamExt as FuturesStreamExt;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use tokio_stream::wrappers::ReceiverStream;
use tokio_stream::StreamExt as TokioStreamExt;

use crate::logseq;
use crate::ollama::{self, ChatRequest, ChatStreamChunk, LlmConfig, OllamaMsg};
use crate::{auth, export, reformat};

static HTML: &str = include_str!("../assets/app.html");

// ── Data model ───────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub enum NoteStatus {
    Pending,
    Approved,
    Rejected,
    BulkChanged,
}

#[derive(Debug, Clone, Serialize)]
pub struct NoteEntry {
    pub id: usize,
    pub filename: String,
    pub title: String,
    pub notebook: String,
    pub section: String,
    pub category: String,
    pub confidence: f32,
    pub model: String,
    pub original_md: String,
    pub current_md: String,
    pub status: NoteStatus,
}

#[derive(Debug)]
struct ReviewState {
    notes: Vec<NoteEntry>,
    public_dir: PathBuf,
    logseq_dir: PathBuf,
    llm: LlmConfig,
    export_running: bool,
    reformat_running: bool,
    bulk_rewrite_running: bool,
    bulk_rewrite_paused: bool,
    bulk_rewrite_cancel: bool,
    auth_device_code: Option<String>,
    auth_poll_interval: u64,
    auth_expires_at: u64,
    /// Per-launch secret; checked on every request in desktop mode.
    #[allow(dead_code)]
    app_token: Option<String>,
}

type SharedState = Arc<Mutex<ReviewState>>;

// ── Entry point ───────────────────────────────────────────────────────────────

/// Shared server logic used by both the desktop app and other callers.
/// When `ready_tx` is `Some`, `(actual_port, launch_token)` is sent once the
/// server is ready. The caller must use that token as `X-App-Token` on every
/// request (via the `?t=` query param on first load in desktop mode).
pub async fn run_server(
    logseq_dir: PathBuf,
    public_dir: PathBuf,
    llm: LlmConfig,
    port: u16,
    ready_tx: Option<std::sync::mpsc::Sender<(u16, String)>>,
) -> Result<()> {
    // Load persisted settings and merge with provided defaults
    let llm = load_llm_config(llm);

    let notes = load_notes(&logseq_dir, &public_dir, &llm.model)?;
    let total = notes.len();
    let pending = notes
        .iter()
        .filter(|n| n.status == NoteStatus::Pending)
        .count();

    if ready_tx.is_none() {
        // CLI mode — print info to terminal
        println!("\x1b[1mOneNote Review UI\x1b[0m");
        println!("  {} notes loaded ({} pending review)", total, pending);
        println!(
            "  Model: {} ({})",
            llm.model,
            format!("{:?}", llm.provider).to_lowercase()
        );
    }

    // Generate a 256-bit per-launch token from the OS CSPRNG for desktop mode.
    let app_token: Option<String> = if ready_tx.is_some() {
        let mut buf = [0u8; 32];
        getrandom::getrandom(&mut buf).expect("OS RNG unavailable");
        Some(buf.iter().map(|b| format!("{:02x}", b)).collect())
    } else {
        None
    };
    // Clones for the middleware closure and the ready signal (the original goes into ReviewState).
    let token_for_guard = app_token.clone();
    let token_for_ready = app_token.clone();

    let state = Arc::new(Mutex::new(ReviewState {
        notes,
        public_dir: public_dir.clone(),
        logseq_dir: logseq_dir.clone(),
        llm,
        export_running: false,
        reformat_running: false,
        bulk_rewrite_running: false,
        bulk_rewrite_paused: false,
        bulk_rewrite_cancel: false,
        auth_device_code: None,
        auth_poll_interval: 5,
        auth_expires_at: 0,
        app_token: app_token.clone(),
    }));

    let app = Router::new()
        .route("/", get(serve_ui))
        // Static note routes BEFORE {id} wildcard so axum prefers them
        .route("/api/notes/reset-all", post(reset_all_notes))
        .route("/api/notes/bulk-rewrite", post(bulk_rewrite_start))
        .route("/api/notes/bulk-rewrite/pause", post(bulk_rewrite_pause))
        .route("/api/notes/bulk-rewrite/resume", post(bulk_rewrite_resume))
        .route("/api/notes/bulk-rewrite/cancel", post(bulk_rewrite_cancel))
        // Parameterised note routes
        .route("/api/notes", get(list_notes))
        .route("/api/notes/{id}", get(get_note))
        .route("/api/notes/{id}/rewrite", post(rewrite_note))
        .route("/api/notes/{id}/approve", post(approve_note))
        .route("/api/notes/{id}/reject", post(reject_note))
        .route("/api/notes/{id}/reset", post(reset_note))
        // Workflow routes
        .route("/api/status", get(get_status))
        .route("/api/auth/start", post(auth_start))
        .route("/api/auth/poll", get(auth_poll))
        .route("/api/export/start", post(export_start))
        .route("/api/reformat/start", post(reformat_start))
        .route("/api/settings", get(get_settings).post(save_settings))
        .route("/api/open-folder", get(open_folder))
        .route("/api/open-url", get(open_url))
        .route("/api/llm-test", get(llm_test))
        .route("/api/ollama-models", get(ollama_models))
        .with_state(state);

    // Bind first so we know the actual port before building the host-guard middleware.
    let addr = format!("127.0.0.1:{}", port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    let actual_port = listener.local_addr()?.port();

    let app = app.layer(axum_mw::from_fn(move |req, next| {
        host_guard(req, next, actual_port, token_for_guard.clone())
    }));

    if let Some(tx) = ready_tx {
        let _ = tx.send((actual_port, token_for_ready.unwrap_or_default()));
    } else {
        let url = format!("http://127.0.0.1:{}", actual_port);
        println!("\n  \x1b[32m→\x1b[0m Review UI: \x1b[1m{}\x1b[0m", url);
        println!("  Press Ctrl-C to stop.\n");
        let _ = open::that(&url);
    }

    axum::serve(listener, app).await?;
    Ok(())
}

// ── Helpers ───────────────────────────────────────────────────────────────────

/// Allowlist for directory names derived from untrusted sources.
/// Only lowercase alphanumeric + hyphen, max 32 chars.
fn sanitise_dirname(raw: &str) -> Option<String> {
    let c = raw.trim().to_lowercase();
    if c.is_empty() || c.len() > 32 {
        return None;
    }
    if c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-') {
        Some(c)
    } else {
        None
    }
}

/// YAML double-quoted scalar: escapes backslash, double-quote, and control chars.
fn yaml_quote(s: &str) -> String {
    let escaped = s
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r");
    format!("\"{}\"", escaped)
}

// ── Note loading ──────────────────────────────────────────────────────────────

fn load_notes(
    logseq_dir: &std::path::Path,
    public_dir: &std::path::Path,
    model: &str,
) -> Result<Vec<NoteEntry>> {
    let pages_dir = logseq_dir.join("pages");
    if !pages_dir.exists() {
        return Ok(Vec::new());
    }

    let mut notes = Vec::new();
    let mut id = 0usize;

    let mut entries: Vec<_> = std::fs::read_dir(&pages_dir)?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "md"))
        .collect();
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let path = entry.path();
        let filename = path.file_name().unwrap().to_string_lossy().to_string();
        let content = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(_) => continue,
        };

        let (props, md_body) = split_logseq_props(&content);
        let title = props
            .get("title")
            .cloned()
            .unwrap_or_else(|| stem(&filename));
        let notebook = props.get("onenote-notebook").cloned().unwrap_or_default();
        let section = props.get("onenote-section").cloned().unwrap_or_default();
        let category = props
            .get("onenote-category")
            .and_then(|v| sanitise_dirname(v))
            .unwrap_or_else(|| "general".to_string());
        let confidence: f32 = props
            .get("public-confidence")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.0);

        // Check whether this note was already approved to public dir
        let status = if public_note_exists(public_dir, &category, &title) {
            NoteStatus::Approved
        } else {
            NoteStatus::Pending
        };

        notes.push(NoteEntry {
            id,
            filename,
            title,
            notebook,
            section,
            category,
            confidence,
            model: model.to_string(),
            original_md: md_body.clone(),
            current_md: md_body,
            status,
        });
        id += 1;
    }

    Ok(notes)
}

fn split_logseq_props(content: &str) -> (std::collections::HashMap<String, String>, String) {
    let mut props = std::collections::HashMap::new();
    let mut body_lines = Vec::new();
    let mut in_props = true;

    for line in content.lines() {
        if in_props {
            if let Some((k, v)) = line.split_once(":: ") {
                props.insert(
                    k.trim_start_matches("- ").to_lowercase().trim().to_string(),
                    v.trim().to_string(),
                );
                continue;
            }
            in_props = false;
        }
        body_lines.push(line);
    }

    // Strip Logseq `- ` block prefix from body lines
    let body = body_lines
        .iter()
        .map(|l| l.trim_start_matches("- ").trim_start_matches("  "))
        .collect::<Vec<_>>()
        .join("\n");

    (props, body)
}

fn public_note_exists(public_dir: &std::path::Path, category: &str, title: &str) -> bool {
    let slug = logseq::slugify(title);
    public_dir
        .join(category)
        .join(format!("{}.md", slug))
        .exists()
}

fn stem(filename: &str) -> String {
    filename.trim_end_matches(".md").to_string()
}

// ── Security middleware ───────────────────────────────────────────────────────

/// Guard all requests against DNS rebinding and cross-site requests.
///
/// DNS rebinding: apply Host allowlist to every method (including GET/HEAD) so
/// an attacker cannot use a rebound hostname to read note contents.
///
/// CSRF: for state-changing methods, also check the `Origin` header when
/// present so browsers cannot silently fire cross-origin POSTs.
async fn host_guard(
    req: Request<axum::body::Body>,
    next: Next,
    port: u16,
    app_token: Option<String>,
) -> impl IntoResponse {
    let allowed_hosts = [format!("localhost:{}", port), format!("127.0.0.1:{}", port)];
    let allowed_origins = [
        format!("http://localhost:{}", port),
        format!("http://127.0.0.1:{}", port),
    ];

    let host = req
        .headers()
        .get("host")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");

    // All methods — Host check defends against DNS rebinding on read endpoints.
    if !allowed_hosts.iter().any(|a| host == a.as_str()) {
        return (
            StatusCode::FORBIDDEN,
            "requests must originate from localhost",
        )
            .into_response();
    }

    // Non-safe methods — additionally check Origin when present (CSRF defence).
    if !req.method().is_safe() {
        if let Some(origin) = req.headers().get("origin").and_then(|h| h.to_str().ok()) {
            if !allowed_origins.iter().any(|a| origin == a.as_str()) {
                return (
                    StatusCode::FORBIDDEN,
                    "cross-origin requests are not allowed",
                )
                    .into_response();
            }
        }
        // Origin absent → non-browser or same-origin form; Host check above suffices.
    }

    // Desktop mode: every request must carry the per-launch token so a rogue
    // local process that guesses the ephemeral port cannot call the API.
    // Headers are preferred; SSE streams fall back to the `?t=` query param.
    if let Some(expected) = &app_token {
        let header_val = req
            .headers()
            .get("x-app-token")
            .and_then(|h| h.to_str().ok())
            .unwrap_or("");
        let query_val = req.uri().query().and_then(|q| {
            q.split('&').find_map(|pair| {
                let (k, v) = pair.split_once('=')?;
                if k == "t" {
                    Some(v.to_string())
                } else {
                    None
                }
            })
        });
        let provided = if !header_val.is_empty() {
            header_val.to_string()
        } else {
            query_val.unwrap_or_default()
        };
        // XOR-fold comparison; length is checked separately first (token length is
        // public — 64 hex chars — so the short-circuit leaks no secret).
        if provided.len() != expected.len()
            || provided
                .bytes()
                .zip(expected.bytes())
                .fold(0u8, |acc, (a, b)| acc | (a ^ b))
                != 0
        {
            return (StatusCode::FORBIDDEN, "missing or invalid app token").into_response();
        }
    }

    next.run(req).await.into_response()
}

// ── Handlers ──────────────────────────────────────────────────────────────────

async fn serve_ui() -> Html<&'static str> {
    Html(HTML)
}

#[derive(Serialize)]
struct NoteListItem {
    id: usize,
    title: String,
    notebook: String,
    section: String,
    category: String,
    confidence: f32,
    status: NoteStatus,
    model: String,
}

async fn list_notes(State(state): State<SharedState>) -> impl IntoResponse {
    let lock = state.lock().await;
    let items: Vec<NoteListItem> = lock
        .notes
        .iter()
        .map(|n| NoteListItem {
            id: n.id,
            title: n.title.clone(),
            notebook: n.notebook.clone(),
            section: n.section.clone(),
            category: n.category.clone(),
            confidence: n.confidence,
            status: n.status.clone(),
            model: n.model.clone(),
        })
        .collect();
    Json(items)
}

async fn get_note(State(state): State<SharedState>, Path(id): Path<usize>) -> impl IntoResponse {
    let lock = state.lock().await;
    match lock.notes.iter().find(|n| n.id == id) {
        Some(n) => (StatusCode::OK, Json(serde_json::to_value(n).unwrap())).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"error": "not found"})),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct RewriteRequest {
    prompt: String,
    model: Option<String>,
}

async fn rewrite_note(
    State(state): State<SharedState>,
    Path(id): Path<usize>,
    Json(body): Json<RewriteRequest>,
) -> impl IntoResponse {
    let (original_md, current_md, title, llm) = {
        let lock = state.lock().await;
        match lock.notes.iter().find(|n| n.id == id) {
            Some(n) => (
                n.original_md.clone(),
                n.current_md.clone(),
                n.title.clone(),
                lock.llm.clone(),
            ),
            None => {
                return Err((
                    StatusCode::NOT_FOUND,
                    Json(serde_json::json!({"error": "note not found"})),
                ));
            }
        }
    };

    let model = body.model.unwrap_or_else(|| llm.model.clone());
    let prompt = body.prompt;

    // Build user message: include original version when it differs from current
    let user_content = if original_md != current_md {
        format!(
            "Title: {}\n\nOriginal version:\n{}\n\n---\nCurrent version:\n{}\n\n---\nInstruction: {}",
            title, original_md, current_md, prompt
        )
    } else {
        format!(
            "Title: {}\n\n{}\n\n---\nInstruction: {}",
            title, current_md, prompt
        )
    };

    let (tx, rx) = tokio::sync::mpsc::channel::<String>(64);
    let stream = ReceiverStream::new(rx);
    let sse_stream = TokioStreamExt::map(stream, |data| {
        Ok::<Event, std::convert::Infallible>(Event::default().data(data))
    });

    let state_clone = Arc::clone(&state);

    tokio::spawn(async move {
        let http = reqwest::Client::new();
        let req = ChatRequest {
            model: model.clone(),
            stream: true,
            num_ctx: llm.num_ctx,
            messages: vec![
                OllamaMsg {
                    role: "system".to_string(),
                    content: "You are a technical writer improving a knowledge-base article. \
                              Output ONLY the improved Markdown content — no preamble, no commentary, \
                              no code fences around the whole output. Preserve the article structure.".to_string(),
                },
                OllamaMsg {
                    role: "user".to_string(),
                    content: user_content,
                },
            ],
        };

        let mut request_builder = http
            .post(llm.chat_url())
            .json(&req)
            .timeout(std::time::Duration::from_secs(300));
        if let Some(key) = &llm.api_key {
            request_builder = request_builder.header("Authorization", format!("Bearer {}", key));
        }
        let resp = match request_builder.send().await {
            Ok(r) => r,
            Err(e) => {
                let _ = tx
                    .send(serde_json::json!({"error": e.to_string()}).to_string())
                    .await;
                return;
            }
        };

        let mut accumulated = String::new();
        let mut bytes_stream = resp.bytes_stream();
        let mut line_buf = String::new();

        while let Some(chunk) = FuturesStreamExt::next(&mut bytes_stream).await {
            let chunk = match chunk {
                Ok(c) => c,
                Err(e) => {
                    let _ = tx
                        .send(serde_json::json!({"error": e.to_string()}).to_string())
                        .await;
                    return;
                }
            };

            line_buf.push_str(&String::from_utf8_lossy(&chunk));

            while let Some(pos) = line_buf.find('\n') {
                let line = line_buf[..pos].trim().to_string();
                line_buf = line_buf[pos + 1..].to_string();

                if line.is_empty() {
                    continue;
                }

                match serde_json::from_str::<ChatStreamChunk>(&line) {
                    Ok(chunk_data) => {
                        if let Some(msg) = &chunk_data.message {
                            if let Some(token) = &msg.content {
                                if !token.is_empty() {
                                    accumulated.push_str(token);
                                    let payload = serde_json::json!({"token": token}).to_string();
                                    if tx.send(payload).await.is_err() {
                                        return;
                                    }
                                }
                            }
                        }
                        if chunk_data.done {
                            // Persist updated content
                            {
                                let mut lock = state_clone.lock().await;
                                if let Some(note) = lock.notes.iter_mut().find(|n| n.id == id) {
                                    note.current_md = accumulated.clone();
                                }
                            }
                            let _ = tx.send(serde_json::json!({"done": true}).to_string()).await;
                            return;
                        }
                    }
                    Err(_) => {
                        // Non-JSON line (can happen with keep-alive), skip
                    }
                }
            }
        }

        // Stream ended without explicit done
        if !accumulated.is_empty() {
            let mut lock = state_clone.lock().await;
            if let Some(note) = lock.notes.iter_mut().find(|n| n.id == id) {
                note.current_md = accumulated;
            }
        }
        let _ = tx.send(serde_json::json!({"done": true}).to_string()).await;
    });

    Ok(Sse::new(sse_stream).keep_alive(
        axum::response::sse::KeepAlive::new().interval(std::time::Duration::from_secs(15)),
    ))
}

// ── Bulk Rewrite ──────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct BulkRewriteRequest {
    note_ids: Vec<usize>,
    prompt: String,
    model: Option<String>,
    #[serde(default = "default_true")]
    skip_approved: bool,
    #[serde(default = "default_true")]
    skip_rejected: bool,
    #[serde(default = "default_true")]
    skip_bulk_changed: bool,
}

fn default_true() -> bool {
    true
}

async fn bulk_rewrite_start(
    State(state): State<SharedState>,
    Json(body): Json<BulkRewriteRequest>,
) -> impl IntoResponse {
    {
        let mut lock = state.lock().await;
        if lock.bulk_rewrite_running {
            return Err((
                StatusCode::CONFLICT,
                Json(serde_json::json!({"error": "bulk rewrite already running"})),
            ));
        }
        // Set the flag inside the same critical section to close the TOCTOU window.
        lock.bulk_rewrite_running = true;
        lock.bulk_rewrite_paused = false;
        lock.bulk_rewrite_cancel = false;
    }

    let (tx, rx) = tokio::sync::mpsc::channel::<String>(256);
    let stream = ReceiverStream::new(rx);
    let sse_stream = TokioStreamExt::map(stream, |d| {
        Ok::<Event, std::convert::Infallible>(Event::default().data(d))
    });

    let state_clone = Arc::clone(&state);
    let prompt = body.prompt;
    let requested_ids = body.note_ids;
    let model_override = body.model;
    let skip_approved = body.skip_approved;
    let skip_rejected = body.skip_rejected;
    let skip_bulk_changed = body.skip_bulk_changed;

    tokio::spawn(async move {
        // Collect the notes to process
        let (note_ids, llm, model) = {
            let lock = state_clone.lock().await;
            let mut ids: Vec<usize> = if requested_ids.is_empty() {
                lock.notes.iter().map(|n| n.id).collect()
            } else {
                requested_ids.clone()
            };
            // Apply skip filters
            ids.retain(|id| {
                if let Some(n) = lock.notes.iter().find(|n| n.id == *id) {
                    if skip_approved && n.status == NoteStatus::Approved {
                        return false;
                    }
                    if skip_rejected && n.status == NoteStatus::Rejected {
                        return false;
                    }
                    if skip_bulk_changed && n.status == NoteStatus::BulkChanged {
                        return false;
                    }
                }
                true
            });
            let m = body_model_or_default(&lock.llm, &model_override);
            (ids, lock.llm.clone(), m)
        };

        let total = note_ids.len();
        let _ = tx
            .send(serde_json::json!({"type":"start","total":total}).to_string())
            .await;

        let http = reqwest::Client::new();
        let mut completed: usize = 0;
        let mut was_paused = false;

        for (index, note_id) in note_ids.iter().enumerate() {
            // Cancel check
            if state_clone.lock().await.bulk_rewrite_cancel {
                let _ = tx
                    .send(
                        serde_json::json!({"type":"cancelled","completed":completed,"total":total})
                            .to_string(),
                    )
                    .await;
                break;
            }

            // Pause loop
            loop {
                let paused = state_clone.lock().await.bulk_rewrite_paused;
                if !paused {
                    break;
                }
                if !was_paused {
                    let _ = tx.send(serde_json::json!({"type":"paused","completed":completed,"total":total}).to_string()).await;
                    was_paused = true;
                }
                tokio::time::sleep(tokio::time::Duration::from_millis(200)).await;
            }
            if was_paused {
                let _ = tx
                    .send(serde_json::json!({"type":"resumed"}).to_string())
                    .await;
                was_paused = false;
            }

            // Get note data
            let (original_md, current_md, title) = {
                let lock = state_clone.lock().await;
                match lock.notes.iter().find(|n| n.id == *note_id) {
                    Some(n) => (n.original_md.clone(), n.current_md.clone(), n.title.clone()),
                    None => continue,
                }
            };

            let _ = tx
                .send(
                    serde_json::json!({
                        "type": "start_note", "id": note_id, "title": title,
                        "index": index + 1, "total": total
                    })
                    .to_string(),
                )
                .await;

            // Build prompt content
            let user_content = if original_md != current_md {
                format!(
                    "Title: {}\n\nOriginal version:\n{}\n\n---\nCurrent version:\n{}\n\n---\nInstruction: {}",
                    title, original_md, current_md, prompt
                )
            } else {
                format!(
                    "Title: {}\n\n{}\n\n---\nInstruction: {}",
                    title, current_md, prompt
                )
            };

            let req = ChatRequest {
                model: model.clone(),
                stream: true,
                num_ctx: llm.num_ctx,
                messages: vec![
                    OllamaMsg {
                        role: "system".to_string(),
                        content: "You are a technical writer improving a knowledge-base article. \
                                  Output ONLY the improved Markdown content — no preamble, no commentary, \
                                  no code fences around the whole output. Preserve the article structure.".to_string(),
                    },
                    OllamaMsg {
                        role: "user".to_string(),
                        content: user_content,
                    },
                ],
            };

            let mut request_builder = http
                .post(llm.chat_url())
                .json(&req)
                .timeout(std::time::Duration::from_secs(300));
            if let Some(key) = &llm.api_key {
                request_builder =
                    request_builder.header("Authorization", format!("Bearer {}", key));
            }

            let resp = match request_builder.send().await {
                Ok(r) => r,
                Err(e) => {
                    let _ = tx.send(serde_json::json!({"type":"error","message":e.to_string(),"note_title":title}).to_string()).await;
                    continue;
                }
            };

            let mut accumulated = String::new();
            let mut bytes_stream = resp.bytes_stream();
            let mut line_buf = String::new();

            'stream: while let Some(chunk) = FuturesStreamExt::next(&mut bytes_stream).await {
                let chunk = match chunk {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = tx.send(serde_json::json!({"type":"error","message":e.to_string(),"note_title":title}).to_string()).await;
                        break 'stream;
                    }
                };
                line_buf.push_str(&String::from_utf8_lossy(&chunk));
                while let Some(pos) = line_buf.find('\n') {
                    let line = line_buf[..pos].trim().to_string();
                    line_buf = line_buf[pos + 1..].to_string();
                    if line.is_empty() {
                        continue;
                    }
                    if let Ok(chunk_data) = serde_json::from_str::<ChatStreamChunk>(&line) {
                        if let Some(msg) = &chunk_data.message {
                            if let Some(token) = &msg.content {
                                if !token.is_empty() {
                                    accumulated.push_str(token);
                                    let _ = tx.send(serde_json::json!({"type":"token","id":note_id,"token":token}).to_string()).await;
                                }
                            }
                        }
                        if chunk_data.done {
                            break 'stream;
                        }
                    }
                }
            }

            let trimmed = accumulated.trim();
            if trimmed.is_empty() {
                let _ = tx
                    .send(
                        serde_json::json!({
                            "type": "skip_note", "id": note_id, "reason": "empty response"
                        })
                        .to_string(),
                    )
                    .await;
            } else if trimmed.eq_ignore_ascii_case("skip") {
                // LLM signalled this note should be skipped
                let _ = tx
                    .send(
                        serde_json::json!({
                            "type": "skip_note", "id": note_id, "reason": "skipped by LLM"
                        })
                        .to_string(),
                    )
                    .await;
            } else {
                {
                    let mut lock = state_clone.lock().await;
                    if let Some(note) = lock.notes.iter_mut().find(|n| n.id == *note_id) {
                        note.current_md = trimmed.to_string();
                        note.status = NoteStatus::BulkChanged;
                    }
                }
                completed += 1;
                let _ = tx
                    .send(
                        serde_json::json!({
                            "type": "done_note", "id": note_id, "title": title,
                            "index": index + 1, "total": total
                        })
                        .to_string(),
                    )
                    .await;
            }
        }

        {
            let mut lock = state_clone.lock().await;
            lock.bulk_rewrite_running = false;
        }
        let _ = tx
            .send(
                serde_json::json!({"type":"done","completed":completed,"total":total}).to_string(),
            )
            .await;
    });

    Ok(Sse::new(sse_stream).keep_alive(
        axum::response::sse::KeepAlive::new().interval(std::time::Duration::from_secs(15)),
    ))
}

fn body_model_or_default(llm: &LlmConfig, model_override: &Option<String>) -> String {
    model_override.clone().unwrap_or_else(|| llm.model.clone())
}

async fn bulk_rewrite_pause(State(state): State<SharedState>) -> impl IntoResponse {
    state.lock().await.bulk_rewrite_paused = true;
    Json(serde_json::json!({"ok": true}))
}

async fn bulk_rewrite_resume(State(state): State<SharedState>) -> impl IntoResponse {
    state.lock().await.bulk_rewrite_paused = false;
    Json(serde_json::json!({"ok": true}))
}

async fn bulk_rewrite_cancel(State(state): State<SharedState>) -> impl IntoResponse {
    state.lock().await.bulk_rewrite_cancel = true;
    Json(serde_json::json!({"ok": true}))
}

async fn approve_note(
    State(state): State<SharedState>,
    Path(id): Path<usize>,
) -> impl IntoResponse {
    // Extract everything needed for I/O while holding the lock, then release.
    let (current_md, title, category, confidence, notebook, section, public_dir) = {
        let lock = state.lock().await;
        match lock.notes.iter().find(|n| n.id == id) {
            Some(n) => (
                n.current_md.clone(),
                n.title.clone(),
                n.category.clone(),
                n.confidence,
                n.notebook.clone(),
                n.section.clone(),
                lock.public_dir.clone(),
            ),
            None => {
                return (
                    StatusCode::NOT_FOUND,
                    Json(serde_json::json!({"error": "not found"})),
                )
                    .into_response()
            }
        }
    }; // lock dropped here — filesystem I/O runs outside the lock

    // Security: validate category through allowlist BEFORE any filesystem call.
    let safe_category = match sanitise_dirname(&category) {
        Some(c) => c,
        None => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({"error": "invalid category"})),
            )
                .into_response()
        }
    };

    // Canonicalize the base dir first, then build the target path, then create.
    let canonical_base = match public_dir.canonicalize() {
        Ok(p) => p,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({"error": e.to_string()})),
            )
                .into_response()
        }
    };
    let cat_dir = canonical_base.join(&safe_category);

    // Assert containment before creating anything.
    if !cat_dir.starts_with(&canonical_base) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "invalid category path"})),
        )
            .into_response();
    }

    if let Err(e) = std::fs::create_dir_all(&cat_dir) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e.to_string()})),
        )
            .into_response();
    }

    let slug = logseq::slugify(&title);
    let created = {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let days = secs / 86400;
        let (y, m, d) = epoch_days_to_ymd(days);
        format!("{:04}-{:02}-{:02}", y, m, d)
    };

    // YAML frontmatter: all scalar values properly quoted/escaped.
    let frontmatter = format!(
        "---\ntitle: {}\ncategory: {}\nsource: onenote\nnotebook: {}\nsection: {}\ncreated: {}\npublic_confidence: {:.2}\n---\n\n",
        yaml_quote(&title),
        yaml_quote(&safe_category),
        yaml_quote(&notebook),
        yaml_quote(&section),
        created,
        confidence,
    );

    let filepath = cat_dir.join(format!("{}.md", slug));
    if let Err(e) = std::fs::write(&filepath, format!("{}{}", frontmatter, current_md)) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e.to_string()})),
        )
            .into_response();
    }

    // Re-acquire lock only to update in-memory status.
    {
        let mut lock = state.lock().await;
        if let Some(note) = lock.notes.iter_mut().find(|n| n.id == id) {
            note.status = NoteStatus::Approved;
        }
    }

    (
        StatusCode::OK,
        Json(serde_json::json!({"ok": true, "path": filepath.to_string_lossy()})),
    )
        .into_response()
}

async fn reject_note(State(state): State<SharedState>, Path(id): Path<usize>) -> impl IntoResponse {
    let mut lock = state.lock().await;
    match lock.notes.iter_mut().find(|n| n.id == id) {
        Some(n) => {
            n.status = NoteStatus::Rejected;
            (StatusCode::OK, Json(serde_json::json!({"ok": true}))).into_response()
        }
        None => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"error": "not found"})),
        )
            .into_response(),
    }
}

async fn reset_note(State(state): State<SharedState>, Path(id): Path<usize>) -> impl IntoResponse {
    let mut lock = state.lock().await;
    match lock.notes.iter_mut().find(|n| n.id == id) {
        Some(n) => {
            n.current_md = n.original_md.clone();
            n.status = NoteStatus::Pending;
            (StatusCode::OK, Json(serde_json::json!({"ok": true}))).into_response()
        }
        None => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"error": "not found"})),
        )
            .into_response(),
    }
}

async fn reset_all_notes(State(state): State<SharedState>) -> impl IntoResponse {
    let mut lock = state.lock().await;
    for note in lock.notes.iter_mut() {
        note.current_md = note.original_md.clone();
        note.status = NoteStatus::Pending;
    }
    let count = lock.notes.len();
    (
        StatusCode::OK,
        Json(serde_json::json!({"ok": true, "reset": count})),
    )
        .into_response()
}

// ── Workflow handlers ─────────────────────────────────────────────────────────

#[derive(Serialize)]
struct StatusResponse {
    authenticated: bool,
    has_notes: bool,
    note_count: usize,
    pending_count: usize,
    export_running: bool,
    reformat_running: bool,
    model: String,
    ollama_url: String,
}

async fn get_status(State(state): State<SharedState>) -> impl IntoResponse {
    let lock = state.lock().await;
    let pending = lock
        .notes
        .iter()
        .filter(|n| n.status == NoteStatus::Pending)
        .count();
    Json(StatusResponse {
        authenticated: auth::is_authenticated(),
        has_notes: !lock.notes.is_empty(),
        note_count: lock.notes.len(),
        pending_count: pending,
        export_running: lock.export_running,
        reformat_running: lock.reformat_running,
        model: lock.llm.model.clone(),
        ollama_url: lock.llm.base_url.clone(),
    })
}

#[derive(Serialize)]
#[allow(dead_code)]
struct AuthStartResponse {
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    interval: u64,
}

async fn auth_start(State(state): State<SharedState>) -> impl IntoResponse {
    let http = reqwest::Client::new();
    match auth::start_device_flow(&http).await {
        Ok(info) => {
            let now_secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let mut lock = state.lock().await;
            lock.auth_device_code = Some(info.device_code.clone());
            lock.auth_poll_interval = info.interval;
            lock.auth_expires_at = now_secs + info.expires_in;
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "user_code": info.user_code,
                    "verification_uri": info.verification_uri,
                    "expires_in": info.expires_in,
                    "interval": info.interval,
                })),
            )
                .into_response()
        }
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({"error": e.to_string()})),
        )
            .into_response(),
    }
}

async fn auth_poll(State(state): State<SharedState>) -> impl IntoResponse {
    let (device_code, interval) = {
        let lock = state.lock().await;
        match &lock.auth_device_code {
            Some(dc) => (dc.clone(), lock.auth_poll_interval),
            None => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({"error": "no active device flow"})),
                ))
            }
        }
    };

    let (tx, rx) = tokio::sync::mpsc::channel::<String>(8);
    let stream = ReceiverStream::new(rx);
    let sse_stream = TokioStreamExt::map(stream, |d| {
        Ok::<Event, std::convert::Infallible>(Event::default().data(d))
    });

    let state_clone = Arc::clone(&state);
    tokio::spawn(async move {
        let http = reqwest::Client::new();
        loop {
            tokio::time::sleep(tokio::time::Duration::from_secs(interval)).await;
            match auth::poll_device_flow(&http, &device_code).await {
                Ok(Some(_)) => {
                    let mut lock = state_clone.lock().await;
                    lock.auth_device_code = None;
                    let _ = tx
                        .send(serde_json::json!({"status": "authenticated"}).to_string())
                        .await;
                    break;
                }
                Ok(None) => {
                    let _ = tx
                        .send(serde_json::json!({"status": "pending"}).to_string())
                        .await;
                }
                Err(e) => {
                    let _ = tx
                        .send(
                            serde_json::json!({"status": "error", "message": e.to_string()})
                                .to_string(),
                        )
                        .await;
                    break;
                }
            }
        }
    });

    Ok(Sse::new(sse_stream).keep_alive(
        axum::response::sse::KeepAlive::new().interval(std::time::Duration::from_secs(15)),
    ))
}

async fn export_start(State(state): State<SharedState>) -> impl IntoResponse {
    {
        let lock = state.lock().await;
        if lock.export_running {
            return Err((
                StatusCode::CONFLICT,
                Json(serde_json::json!({"error": "export already running"})),
            ));
        }
        if !auth::is_authenticated() {
            return Err((
                StatusCode::UNAUTHORIZED,
                Json(serde_json::json!({"error": "not authenticated"})),
            ));
        }
    }

    let (tx, rx) = tokio::sync::mpsc::channel::<String>(64);
    let stream = ReceiverStream::new(rx);
    let sse_stream = TokioStreamExt::map(stream, |d| {
        Ok::<Event, std::convert::Infallible>(Event::default().data(d))
    });

    let state_clone = Arc::clone(&state);
    tokio::spawn(async move {
        {
            let mut lock = state_clone.lock().await;
            lock.export_running = true;
        }

        let (logseq_dir, public_dir, llm_snap) = {
            let lock = state_clone.lock().await;
            (
                lock.logseq_dir.clone(),
                lock.public_dir.clone(),
                lock.llm.clone(),
            )
        };

        let cfg = export::ExportConfig {
            logseq_dir: logseq_dir.clone(),
            public_dir: public_dir.clone(),
            use_ollama: true,
            model: llm_snap.model.clone(),
            ollama_url: llm_snap.base_url.clone(),
            notebook_filter: None,
            dry_run: false,
            public_only: false,
        };

        let (progress_tx, mut progress_rx) = tokio::sync::mpsc::channel::<export::ExportEvent>(64);
        let tx2 = tx.clone();
        tokio::spawn(async move {
            while let Some(evt) = progress_rx.recv().await {
                let payload = match evt {
                    export::ExportEvent::Progress {
                        notebook,
                        section,
                        title,
                        count,
                    } => {
                        serde_json::json!({"type":"progress","notebook":notebook,"section":section,"title":title,"count":count})
                    }
                    export::ExportEvent::Done {
                        total,
                        public_count,
                    } => {
                        serde_json::json!({"type":"done","total":total,"public_count":public_count})
                    }
                    export::ExportEvent::Error(msg) => {
                        serde_json::json!({"type":"error","message":msg})
                    }
                };
                if tx2.send(payload.to_string()).await.is_err() {
                    break;
                }
            }
        });

        let http = reqwest::Client::new();
        if let Err(e) = export::run(http, cfg, Some(progress_tx)).await {
            let _ = tx
                .send(serde_json::json!({"type":"error","message":e.to_string()}).to_string())
                .await;
        }

        // Reload notes after export
        let new_notes = load_notes(&logseq_dir, &public_dir, &llm_snap.model).unwrap_or_default();

        let mut lock = state_clone.lock().await;
        lock.notes = new_notes;
        lock.export_running = false;
    });

    Ok(Sse::new(sse_stream).keep_alive(
        axum::response::sse::KeepAlive::new().interval(std::time::Duration::from_secs(15)),
    ))
}

async fn reformat_start(
    State(state): State<SharedState>,
    body: Option<axum::Json<serde_json::Value>>,
) -> impl IntoResponse {
    {
        let lock = state.lock().await;
        if lock.reformat_running {
            return Err((
                StatusCode::CONFLICT,
                Json(serde_json::json!({"error": "reformat already running"})),
            ));
        }
    }

    // Parse mode and dry_run from optional JSON body.
    let body = body.map(|b| b.0).unwrap_or_default();
    let mode_str = body.get("mode").and_then(|v| v.as_str()).unwrap_or("both");
    let dry_run = body
        .get("dry_run")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let mode = match mode_str {
        "reformat" => reformat::ReformatMode::Reformat,
        "explain" => reformat::ReformatMode::Explain,
        _ => reformat::ReformatMode::Both,
    };

    let (tx, rx) = tokio::sync::mpsc::channel::<String>(64);
    let stream = ReceiverStream::new(rx);
    let sse_stream = TokioStreamExt::map(stream, |d| {
        Ok::<Event, std::convert::Infallible>(Event::default().data(d))
    });

    let state_clone = Arc::clone(&state);
    tokio::spawn(async move {
        {
            let mut lock = state_clone.lock().await;
            lock.reformat_running = true;
        }

        let (logseq_dir, llm_snap) = {
            let lock = state_clone.lock().await;
            (lock.logseq_dir.clone(), lock.llm.clone())
        };

        let cfg = reformat::ReformatConfig {
            logseq_dir,
            mode,
            model: llm_snap.model.clone(),
            ollama_url: llm_snap.base_url.clone(),
            dry_run,
            notebook_filter: None,
        };

        let (progress_tx, mut progress_rx) =
            tokio::sync::mpsc::channel::<reformat::ReformatEvent>(64);
        let tx2 = tx.clone();
        tokio::spawn(async move {
            while let Some(evt) = progress_rx.recv().await {
                let payload = match evt {
                    reformat::ReformatEvent::Progress { file, count, total } => {
                        serde_json::json!({"type":"progress","file":file,"count":count,"total":total})
                    }
                    reformat::ReformatEvent::Done { processed } => {
                        serde_json::json!({"type":"done","processed":processed})
                    }
                    reformat::ReformatEvent::Error(msg) => {
                        serde_json::json!({"type":"error","message":msg})
                    }
                };
                if tx2.send(payload.to_string()).await.is_err() {
                    break;
                }
            }
        });

        if let Err(e) = reformat::run(cfg, Some(progress_tx)).await {
            let _ = tx
                .send(serde_json::json!({"type":"error","message":e.to_string()}).to_string())
                .await;
        }

        // Reload notes from disk so the Review UI reflects reformatted content.
        let mut lock = state_clone.lock().await;
        lock.reformat_running = false;
        if let Ok(refreshed) = load_notes(
            &lock.logseq_dir.clone(),
            &lock.public_dir.clone(),
            &lock.llm.model.clone(),
        ) {
            lock.notes = refreshed;
        }
    });

    Ok(Sse::new(sse_stream).keep_alive(
        axum::response::sse::KeepAlive::new().interval(std::time::Duration::from_secs(15)),
    ))
}

fn config_path() -> std::path::PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join(".onenote_exporter_config.json")
}

/// Merge persisted config (if any) over the defaults provided by the caller.
fn load_llm_config(defaults: LlmConfig) -> LlmConfig {
    let path = config_path();
    let Ok(data) = std::fs::read_to_string(&path) else {
        return defaults;
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&data) else {
        return defaults;
    };
    // Deserialize into Settings to pull all LLM fields
    let s: Option<Settings> = serde_json::from_value(v).ok();
    match s {
        Some(s) => LlmConfig {
            provider: s.provider,
            base_url: if s.base_url.is_empty() {
                defaults.base_url
            } else {
                s.base_url
            },
            model: if s.model.is_empty() {
                defaults.model
            } else {
                s.model
            },
            api_key: s.api_key,
            num_ctx: s.num_ctx,
        },
        None => defaults,
    }
}

#[derive(Serialize, Deserialize)]
struct Settings {
    #[serde(default)]
    provider: ollama::LlmProvider,
    #[serde(default)]
    base_url: String,
    model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    api_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    num_ctx: Option<u32>,
    logseq_dir: String,
    public_dir: String,
    #[serde(default = "default_client_id")]
    client_id: String,
}

fn default_client_id() -> String {
    auth::DEFAULT_CLIENT_ID.to_string()
}

async fn get_settings(State(state): State<SharedState>) -> impl IntoResponse {
    let lock = state.lock().await;
    Json(Settings {
        provider: lock.llm.provider.clone(),
        base_url: lock.llm.base_url.clone(),
        model: lock.llm.model.clone(),
        api_key: lock.llm.api_key.clone(),
        num_ctx: lock.llm.num_ctx,
        logseq_dir: lock.logseq_dir.to_string_lossy().to_string(),
        public_dir: lock.public_dir.to_string_lossy().to_string(),
        client_id: auth::effective_client_id(),
    })
}

async fn save_settings(
    State(state): State<SharedState>,
    Json(body): Json<Settings>,
) -> impl IntoResponse {
    let path = config_path();
    let json = match serde_json::to_string_pretty(&body) {
        Ok(s) => s,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({"error": e.to_string()})),
            )
                .into_response()
        }
    };

    // Write config with owner-only permissions so API keys aren't world-readable.
    // On non-Unix platforms (Windows) a plain write is used; Windows ACLs protect
    // user-profile files by default.
    let write_result: std::io::Result<()> = {
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&path)
                .and_then(|mut f| {
                    // Tighten permissions on any pre-existing file; warn on failure
                    // rather than silently leaving API keys world-readable.
                    if let Err(e) =
                        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                    {
                        eprintln!("warning: failed to restrict config file permissions: {e}");
                    }
                    f.write_all(json.as_bytes())
                })
        }
        #[cfg(not(unix))]
        {
            std::fs::write(&path, json.as_bytes())
        }
    };

    if let Err(e) = write_result {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": e.to_string()})),
        )
            .into_response();
    }

    let mut lock = state.lock().await;
    lock.llm.provider = body.provider;
    lock.llm.base_url = body.base_url;
    lock.llm.model = body.model;
    lock.llm.api_key = body.api_key;
    lock.llm.num_ctx = body.num_ctx;
    lock.logseq_dir = PathBuf::from(&body.logseq_dir);
    lock.public_dir = PathBuf::from(&body.public_dir);

    (StatusCode::OK, Json(serde_json::json!({"ok": true}))).into_response()
}

async fn llm_test(State(state): State<SharedState>) -> impl IntoResponse {
    let cfg = state.lock().await.llm.clone();
    match ollama::test_connection(&cfg).await {
        Ok(models) => Json(serde_json::json!({"ok": true, "models": models})).into_response(),
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({"ok": false, "error": e})),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct OpenFolderQuery {
    path: String,
}

async fn open_folder(
    State(state): State<SharedState>,
    axum::extract::Query(params): axum::extract::Query<OpenFolderQuery>,
) -> impl IntoResponse {
    let lock = state.lock().await;
    // Only allow opening one of the two known output directories
    let logseq = lock.logseq_dir.to_string_lossy().to_string();
    let public = lock.public_dir.to_string_lossy().to_string();
    drop(lock);

    let requested = std::path::Path::new(&params.path)
        .canonicalize()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();

    let allowed_logseq = std::path::Path::new(&logseq)
        .canonicalize()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or(logseq);
    let allowed_public = std::path::Path::new(&public)
        .canonicalize()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or(public);

    if requested != allowed_logseq && requested != allowed_public {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({"error": "path not allowed"})),
        )
            .into_response();
    }

    // macOS: open in Finder
    let _ = std::process::Command::new("open").arg(&requested).spawn();
    (StatusCode::OK, Json(serde_json::json!({"ok": true}))).into_response()
}

async fn ollama_models(State(state): State<SharedState>) -> impl IntoResponse {
    let base_url = {
        let lock = state.lock().await;
        if lock.llm.provider == crate::ollama::LlmProvider::Ollama {
            lock.llm.base_url.clone()
        } else {
            "http://localhost:11434".to_string()
        }
    };
    let url = format!("{}/api/tags", base_url.trim_end_matches('/'));
    let http = reqwest::Client::new();
    match http
        .get(&url)
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => match resp.json::<serde_json::Value>().await {
            Ok(json) => {
                let models: Vec<String> = json["models"]
                    .as_array()
                    .unwrap_or(&vec![])
                    .iter()
                    .filter_map(|m| m["name"].as_str().map(str::to_string))
                    .collect();
                Json(serde_json::json!({ "models": models })).into_response()
            }
            Err(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({"error": e.to_string()})),
            )
                .into_response(),
        },
        Ok(resp) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({"error": format!("Ollama returned {}", resp.status())})),
        )
            .into_response(),
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({"error": e.to_string()})),
        )
            .into_response(),
    }
}

#[derive(serde::Deserialize)]
struct OpenUrlQuery {
    url: String,
}

async fn open_url(
    axum::extract::Query(params): axum::extract::Query<OpenUrlQuery>,
) -> impl IntoResponse {
    // Allowlist: only Microsoft login/device-code URLs
    let allowed = params.url.starts_with("https://microsoft.com/devicelogin")
        || params
            .url
            .starts_with("https://www.microsoft.com/devicelogin")
        || params.url.starts_with("https://microsoft.com/link")
        || params.url.starts_with("https://www.microsoft.com/link")
        || params.url.starts_with("https://login.microsoftonline.com/");
    if !allowed {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({"error": "url not allowed"})),
        )
            .into_response();
    }
    let _ = open::that(&params.url);
    (StatusCode::OK, Json(serde_json::json!({"ok": true}))).into_response()
}

// Convert days since Unix epoch to (year, month, day) — UTC only, no leap seconds.
fn epoch_days_to_ymd(days: u64) -> (u32, u32, u32) {
    let mut remaining = days + 719468; // shift to 1 Mar 0000 as epoch
    let era = remaining / 146097;
    remaining %= 146097;
    let yoe = (remaining - remaining / 1460 + remaining / 36524 - remaining / 146096) / 365;
    let y = yoe + era * 400;
    let doy = remaining - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as u32, m as u32, d as u32)
}
