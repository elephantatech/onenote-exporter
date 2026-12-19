use std::path::PathBuf;

use anyhow::Result;
use tokio::sync::mpsc;

use crate::ollama::{self, CompletionRequest, OllamaMsg};

#[derive(Debug, Clone, Copy, PartialEq, clap::ValueEnum)]
pub enum ReformatMode {
    Reformat,
    Explain,
    Both,
}

pub enum ReformatEvent {
    Progress {
        file: String,
        count: usize,
        total: usize,
    },
    Done {
        processed: usize,
    },
    #[allow(dead_code)]
    Error(String),
}

pub struct ReformatConfig {
    pub logseq_dir: PathBuf,
    pub mode: ReformatMode,
    pub model: String,
    pub ollama_url: String,
    pub dry_run: bool,
    pub notebook_filter: Option<String>,
}

pub async fn run(cfg: ReformatConfig, tx: Option<mpsc::Sender<ReformatEvent>>) -> Result<()> {
    let pages_dir = cfg.logseq_dir.join("pages");
    if !pages_dir.exists() {
        anyhow::bail!(
            "No pages found at {}. Run export first.",
            pages_dir.display()
        );
    }

    let mut entries: Vec<_> = std::fs::read_dir(&pages_dir)?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "md"))
        .collect();
    entries.sort_by_key(|e| e.file_name());

    // Apply notebook filter if set (matches against filename prefix)
    if let Some(ref filter) = cfg.notebook_filter {
        let slug = filter.to_lowercase().replace(' ', "-");
        entries.retain(|e| {
            e.file_name()
                .to_string_lossy()
                .to_lowercase()
                .contains(&slug)
        });
    }

    let total = entries.len();
    let mut processed = 0usize;
    let http = reqwest::Client::new();

    for entry in &entries {
        let path = entry.path();
        let filename = path.file_name().unwrap().to_string_lossy().to_string();

        let content = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(_) => continue,
        };

        processed += 1;

        if let Some(ref t) = tx {
            let _ = t
                .send(ReformatEvent::Progress {
                    file: filename.clone(),
                    count: processed,
                    total,
                })
                .await;
        }

        // Split Logseq property block from body before sending to the LLM.
        // Properties must be preserved exactly; the LLM only sees the body.
        let (props_block, body) = split_props(&content);

        let updated_body = match cfg.mode {
            ReformatMode::Reformat => reformat_note(body, &http, &cfg.model, &cfg.ollama_url).await,
            ReformatMode::Explain => explain_note(body, &http, &cfg.model, &cfg.ollama_url).await,
            ReformatMode::Both => {
                let r = reformat_note(body, &http, &cfg.model, &cfg.ollama_url).await;
                explain_note(&r, &http, &cfg.model, &cfg.ollama_url).await
            }
        };

        // Guard against empty LLM response — never overwrite a note with just its property block.
        if updated_body.trim().is_empty() {
            continue;
        }

        // Unconditionally re-prepend the property block so metadata is never lost.
        let updated = format!("{}{}", props_block, updated_body);

        if updated != content {
            if cfg.dry_run {
                // dry_run: show what the LLM would change without writing to disk.
                print_diff(&content, &updated, &filename);
            } else if let Err(e) = std::fs::write(&path, &updated) {
                eprintln!("  write {}: {}", filename, e);
            }
        }

        // Rate limiting
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }

    if let Some(ref t) = tx {
        let _ = t.send(ReformatEvent::Done { processed }).await;
    }

    Ok(())
}

/// Sends note body to Ollama for structure cleanup: fix headers, normalize bullets,
/// improve code block language tags. Returns original on failure.
async fn reformat_note(
    content: &str,
    http: &reqwest::Client,
    model: &str,
    ollama_url: &str,
) -> String {
    let req = CompletionRequest {
        model: model.to_string(),
        stream: false,
        num_ctx: None,
        messages: vec![
            OllamaMsg {
                role: "system".to_string(),
                content: "You are a Markdown formatter. Clean up the structure of the note below: \
                          fix inconsistent heading levels, normalize bullet lists, remove stray HTML \
                          artefacts, add language tags to fenced code blocks where missing. \
                          Return ONLY the cleaned Markdown — no commentary, no preamble. \
                          Preserve ALL content; do not add or remove information.".to_string(),
            },
            OllamaMsg {
                role: "user".to_string(),
                content: content.to_string(),
            },
        ],
    };

    call_ollama(http, ollama_url, req)
        .await
        .unwrap_or_else(|| content.to_string())
}

/// For tech notes (those containing code blocks), adds brief explanations under
/// each shell command or CLI flag as a blockquote. Returns original on failure.
async fn explain_note(
    content: &str,
    http: &reqwest::Client,
    model: &str,
    ollama_url: &str,
) -> String {
    if !is_tech_note(content) {
        return content.to_string();
    }

    let req = CompletionRequest {
        model: model.to_string(),
        stream: false,
        num_ctx: None,
        messages: vec![
            OllamaMsg {
                role: "system".to_string(),
                content: "You are a technical documentation writer. For the note below, add a brief \
                          blockquote explanation (starting with '>') immediately after each shell \
                          command, CLI invocation, or code snippet that would benefit from clarification. \
                          Explain what the command does and any important flags used. \
                          Return ONLY the improved Markdown — no commentary, no preamble. \
                          Preserve ALL original content.".to_string(),
            },
            OllamaMsg {
                role: "user".to_string(),
                content: content.to_string(),
            },
        ],
    };

    call_ollama(http, ollama_url, req)
        .await
        .unwrap_or_else(|| content.to_string())
}

fn is_tech_note(content: &str) -> bool {
    // Must contain a fenced code block, or a shell prompt inside an indented line.
    // Deliberately NOT matching bare "--" (too common in prose) or plain "$ " outside code.
    if content.contains("```") {
        return true;
    }
    // Indented code block: a line that starts with 4+ spaces and contains a shell prompt
    content
        .lines()
        .any(|l| l.starts_with("    ") && (l.contains("$ ") || l.contains("# ")))
}

/// Split a Logseq page into its property block and the rest of the body.
/// The property block is the leading run of `key:: value` lines (and blank lines
/// between them). Returns `(props, body)` where `props` already ends with a newline.
/// Handles both LF and CRLF line endings by tracking byte offsets in the original.
fn split_props(content: &str) -> (&str, &str) {
    let mut end = 0;
    let mut remaining = content;
    loop {
        // Find the end of the next line in the original bytes (handles LF and CRLF).
        let line_end = remaining
            .find('\n')
            .map(|i| i + 1)
            .unwrap_or(remaining.len());
        let line = &remaining[..line_end];
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.contains(":: ") || trimmed.ends_with("::") {
            end += line_end;
            remaining = &content[end..];
            if line_end == remaining.len() + line_end {
                break;
            } // EOF
            if remaining.is_empty() {
                break;
            }
        } else {
            break;
        }
    }
    (&content[..end], &content[end..])
}

async fn call_ollama(
    http: &reqwest::Client,
    ollama_url: &str,
    req: CompletionRequest,
) -> Option<String> {
    http.post(ollama::completion_url(ollama_url))
        .json(&req)
        .timeout(std::time::Duration::from_secs(120))
        .send()
        .await
        .ok()?
        .json::<crate::ollama::CompletionResponse>()
        .await
        .ok()?
        .choices
        .into_iter()
        .next()
        .map(|c| c.message.content)
}

/// Print a diff-style summary to stdout (for CLI --dry-run)
pub fn print_diff(original: &str, updated: &str, filename: &str) {
    if original == updated {
        println!("  {} — no changes", filename);
        return;
    }
    let orig_lines: Vec<&str> = original.lines().collect();
    let new_lines: Vec<&str> = updated.lines().collect();
    let added = new_lines.iter().filter(|l| !orig_lines.contains(l)).count();
    let removed = orig_lines.iter().filter(|l| !new_lines.contains(l)).count();
    println!("  {} — +{} lines, -{} lines", filename, added, removed);
}

#[cfg(test)]
mod tests {
    use super::*;

    // is_tech_note ----------------------------------------------------------------

    #[test]
    fn tech_note_detects_fenced_code_block() {
        assert!(is_tech_note("Some text\n```bash\necho hi\n```\n"));
    }

    #[test]
    fn tech_note_detects_indented_shell_prompt() {
        assert!(is_tech_note("Steps:\n    $ apt-get install vim\n"));
    }

    #[test]
    fn tech_note_ignores_bare_double_dash_in_prose() {
        assert!(!is_tech_note("I went to the store -- it was closed."));
    }

    #[test]
    fn tech_note_ignores_plain_dollar_in_sentence() {
        assert!(!is_tech_note("It costs $5 and $ alone is not a prompt."));
    }

    #[test]
    fn tech_note_false_for_plain_prose() {
        assert!(!is_tech_note("Just a regular meeting note with no code."));
    }

    // split_props -----------------------------------------------------------------

    #[test]
    fn split_props_separates_logseq_properties() {
        let content = "title:: Hello\ntags:: rust\n\nBody text here.\n";
        let (props, body) = split_props(content);
        assert!(props.contains("title:: Hello"));
        assert!(props.contains("tags:: rust"));
        assert!(body.contains("Body text here."));
        assert!(!body.contains("title::"));
    }

    #[test]
    fn split_props_handles_no_properties() {
        let content = "No properties here.\nJust body.\n";
        let (props, body) = split_props(content);
        assert!(props.is_empty());
        assert_eq!(body, content);
    }

    #[test]
    fn split_props_handles_crlf_line_endings() {
        let content = "title:: CRLF note\r\ntags:: test\r\n\r\nBody.\r\n";
        let (props, body) = split_props(content);
        assert!(props.contains("title::"));
        assert!(body.contains("Body."));
    }

    #[test]
    fn split_props_roundtrips_content() {
        let content = "title:: Test\ntags:: alpha\n\nBody content.\n";
        let (props, body) = split_props(content);
        assert_eq!(format!("{}{}", props, body), content);
    }

    #[test]
    fn split_props_property_at_eof_no_body() {
        let content = "title:: No body";
        let (props, body) = split_props(content);
        assert!(props.contains("title::"));
        assert!(body.is_empty());
    }
}
