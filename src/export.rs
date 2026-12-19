use std::path::{Path, PathBuf};

use anyhow::Result;
use once_cell::sync::Lazy;
use regex::Regex;
use tokio::sync::mpsc;

use crate::{analyzer, auth, converter, logseq, ollama, onenote};

// Matches OneNote Graph resource URLs embedded in page HTML.
static GRAPH_RESOURCE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"https://graph\.microsoft\.com/v1\.0/[^"'\s<>]*/resources/[^"'\s<>]+/content(\?[^"'\s<>]*)?"#).unwrap()
});

pub enum ExportEvent {
    Progress {
        notebook: String,
        section: String,
        title: String,
        count: usize,
    },
    Done {
        total: usize,
        public_count: usize,
    },
    #[allow(dead_code)]
    Error(String),
}

pub struct ExportConfig {
    pub logseq_dir: PathBuf,
    pub public_dir: PathBuf,
    pub use_ollama: bool,
    pub model: String,
    pub ollama_url: String,
    pub notebook_filter: Option<String>,
    pub dry_run: bool,
    pub public_only: bool,
}

pub async fn run(
    http: reqwest::Client,
    cfg: ExportConfig,
    tx: Option<mpsc::Sender<ExportEvent>>,
) -> Result<()> {
    let token = auth::get_token(&http).await?;
    let client = onenote::OneNoteClient::new(http.clone(), token.clone());

    if !cfg.dry_run {
        if !cfg.public_only {
            logseq::write_graph_config(&cfg.logseq_dir)?;
        }
        std::fs::create_dir_all(&cfg.public_dir)?;
    }

    // Assets stored alongside the Logseq graph
    let assets_dir = cfg.logseq_dir.join("assets");
    if !cfg.dry_run && !cfg.public_only {
        std::fs::create_dir_all(&assets_dir)?;
    }

    let mut total = 0usize;
    let mut public_count = 0usize;

    let notebooks = client.get_notebooks().await?;

    for nb in &notebooks {
        if let Some(ref filter) = cfg.notebook_filter {
            if nb.name.to_lowercase() != filter.to_lowercase() {
                continue;
            }
        }

        let sections = client.get_sections(&nb.id, &nb.name).await?;

        for sec in &sections {
            let pages = client.get_pages(sec).await?;

            for mut page in pages {
                total += 1;

                if let Some(ref t) = tx {
                    let _ = t
                        .send(ExportEvent::Progress {
                            notebook: nb.name.clone(),
                            section: sec.name.clone(),
                            title: page.title.clone(),
                            count: total,
                        })
                        .await;
                }

                page.html = match client.get_page_html(&page.content_url).await {
                    Ok(h) => h,
                    Err(e) => {
                        eprintln!("  skip {}: {}", page.title, e);
                        continue;
                    }
                };

                // Extract and save embedded images; rewrite HTML to use local paths.
                let (processed_html, _img_count) = if !cfg.dry_run && !cfg.public_only {
                    extract_and_localise_images(
                        &page.html,
                        &page.id,
                        &token,
                        &http,
                        &assets_dir,
                        &cfg.ollama_url,
                        &cfg.model,
                        cfg.use_ollama,
                    )
                    .await
                } else {
                    (page.html.clone(), 0)
                };

                let md = converter::html_to_markdown(&processed_html);

                // Run AI analysis to score the note, then save score in Logseq
                // properties. We never auto-write to public_dir — only an explicit
                // Approve action in the Review UI does that.
                let result = if cfg.use_ollama {
                    analyzer::analyze_with_ollama(page, &md, &http, &cfg.model, &cfg.ollama_url)
                        .await
                } else {
                    analyzer::analyze_heuristic(page, &md)
                };

                if result.is_public {
                    public_count += 1;
                }

                if !cfg.dry_run && !cfg.public_only {
                    logseq::write_page_scored(
                        &result.page,
                        &md,
                        &cfg.logseq_dir,
                        Some(result.confidence),
                        Some(&result.category),
                    )?;
                }

                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
        }
    }

    if let Some(ref t) = tx {
        let _ = t
            .send(ExportEvent::Done {
                total,
                public_count,
            })
            .await;
    }

    Ok(())
}

/// Download all embedded Graph resource images, save locally, return rewritten HTML.
#[allow(clippy::too_many_arguments)]
async fn extract_and_localise_images(
    html: &str,
    page_id: &str,
    token: &str,
    http: &reqwest::Client,
    assets_dir: &Path,
    ollama_url: &str,
    model: &str,
    use_vision: bool,
) -> (String, usize) {
    let page_assets = assets_dir.join(page_id);
    let mut result = html.to_string();
    let mut count = 0usize;

    let urls: Vec<String> = GRAPH_RESOURCE_RE
        .find_iter(html)
        .map(|m| m.as_str().to_string())
        .collect::<std::collections::HashSet<_>>()
        .into_iter()
        .collect();

    if urls.is_empty() {
        return (result, 0);
    }

    if let Err(e) = std::fs::create_dir_all(&page_assets) {
        eprintln!("  assets dir: {}", e);
        return (result, 0);
    }

    for url in &urls {
        let response = match http
            .get(url)
            .bearer_auth(token)
            .timeout(std::time::Duration::from_secs(30))
            .send()
            .await
        {
            Ok(r) => match r.error_for_status() {
                Ok(r) => r,
                Err(_) => continue,
            },
            Err(_) => continue,
        };

        // Read Content-Type before consuming the response body.
        let ext = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .and_then(|ct| {
                let ct = ct.split(';').next().unwrap_or("").trim();
                match ct {
                    "image/png" => Some("png"),
                    "image/jpeg" => Some("jpg"),
                    "image/gif" => Some("gif"),
                    "image/webp" => Some("webp"),
                    "image/svg+xml" => Some("svg"),
                    _ => None,
                }
            })
            .unwrap_or("png");

        let bytes = match response.bytes().await {
            Ok(b) => b,
            Err(_) => continue,
        };

        let filename = format!("{}.{}", count, ext);
        let local_path = page_assets.join(&filename);

        if let Err(e) = std::fs::write(&local_path, &bytes) {
            eprintln!("  save asset: {}", e);
            continue;
        }

        // Get alt text via vision model if available
        let alt = if use_vision && !bytes.is_empty() {
            ollama::describe_image(ollama_url, model, &bytes).await
        } else {
            String::new()
        };

        let relative = format!("../assets/{}/{}", page_id, filename);
        // Replace the original URL with the local path in both src and data-fullres-src contexts
        result = result.replace(url.as_str(), &relative);

        // Also update any alt="" nearby if we got a description
        if !alt.is_empty() {
            // Best-effort: replace empty alt with the description
            result = result.replacen(
                &format!("src=\"{}\" alt=\"\"", relative),
                &format!(
                    "src=\"{}\" alt=\"{}\"",
                    relative,
                    alt.replace('"', "&quot;")
                ),
                1,
            );
        }

        count += 1;
    }

    (result, count)
}

#[allow(dead_code)]
pub fn write_public_note(
    result: &analyzer::AnalysisResult,
    md: &str,
    public_dir: &Path,
) -> Result<()> {
    let safe_category = sanitise_dirname(&result.category).unwrap_or_else(|| "general".to_string());

    let canonical_base = public_dir.canonicalize()?;
    let cat_dir = canonical_base.join(&safe_category);
    anyhow::ensure!(
        cat_dir.starts_with(&canonical_base),
        "Category path escapes public dir: {}",
        safe_category
    );
    std::fs::create_dir_all(&cat_dir)?;

    let slug = logseq::slugify(&result.page.title);
    let filename = format!("{}.md", slug);

    // Non-destructive: if this note already exists anywhere under public_dir
    // (even in a different category folder), skip it — never overwrite an
    // approved/rewritten note with a fresh auto-export copy.
    let already_exists = std::fs::read_dir(&canonical_base)
        .ok()
        .map(|entries| {
            entries
                .flatten()
                .any(|entry| entry.path().is_dir() && entry.path().join(&filename).exists())
        })
        .unwrap_or(false);
    if already_exists || cat_dir.join(&filename).exists() {
        return Ok(());
    }
    let dest = cat_dir.join(&filename);
    let created = result.page.created.get(..10).unwrap_or("");

    let frontmatter = format!(
        "---\ntitle: {}\ncategory: {}\nsource: onenote\nnotebook: {}\nsection: {}\ncreated: {}\npublic_confidence: {:.2}\n---\n\n",
        yaml_quote(&result.page.title),
        yaml_quote(&safe_category),
        yaml_quote(&result.page.notebook_name),
        yaml_quote(&result.page.section_name),
        created,
        result.confidence,
    );

    std::fs::write(&dest, format!("{}{}", frontmatter, md))?;
    Ok(())
}

#[allow(dead_code)]
pub fn sanitise_dirname(raw: &str) -> Option<String> {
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

#[allow(dead_code)]
pub fn yaml_quote(s: &str) -> String {
    let escaped = s
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r");
    format!("\"{}\"", escaped)
}
