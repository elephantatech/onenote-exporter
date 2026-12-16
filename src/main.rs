mod auth;
mod analyzer;
mod converter;
mod logseq;
mod onenote;

use std::path::{Path, PathBuf};

use analyzer::AnalysisResult;
use anyhow::Result;
use clap::{Parser, Subcommand};
use indicatif::{ProgressBar, ProgressStyle};
use onenote::Page;

#[derive(Parser)]
#[command(name = "onenote-export", about = "Export OneNote notebooks to Logseq Markdown")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Export all OneNote pages to Logseq Markdown
    Export {
        /// Output directory for the Logseq graph
        #[arg(long, default_value = "output/logseq")]
        logseq_dir: PathBuf,

        /// Output directory for public-worthy notes
        #[arg(long, default_value = "output/public")]
        public_dir: PathBuf,

        /// Use local Ollama AI for note classification
        #[arg(long)]
        use_ollama: bool,

        /// Ollama model to use (default: gemma4:latest)
        #[arg(long, default_value = "gemma4:latest")]
        model: String,

        /// Ollama server URL
        #[arg(long, default_value = "http://localhost:11434")]
        ollama_url: String,

        /// Only export this notebook (by name)
        #[arg(long)]
        notebook: Option<String>,

        /// Analyse but don't write any files
        #[arg(long)]
        dry_run: bool,

        /// Skip Logseq output — only write public notes
        #[arg(long)]
        public_only: bool,
    },

    /// List all OneNote notebooks and their sections
    Notebooks,

    /// Clear the saved Microsoft authentication token
    Logout,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let http = reqwest::Client::new();

    match cli.cmd {
        Cmd::Export {
            logseq_dir,
            public_dir,
            use_ollama,
            model,
            ollama_url,
            notebook,
            dry_run,
            public_only,
        } => {
            run_export(
                http,
                logseq_dir,
                public_dir,
                use_ollama,
                model,
                ollama_url,
                notebook,
                dry_run,
                public_only,
            )
            .await
        }

        Cmd::Notebooks => {
            let token = auth::get_token(&http).await?;
            let client = onenote::OneNoteClient::new(http, token);
            list_notebooks(&client).await
        }

        Cmd::Logout => {
            auth::clear_cache();
            println!("Token cache cleared.");
            Ok(())
        }
    }
}

async fn run_export(
    http: reqwest::Client,
    logseq_dir: PathBuf,
    public_dir: PathBuf,
    use_ollama: bool,
    model: String,
    ollama_url: String,
    notebook_filter: Option<String>,
    dry_run: bool,
    public_only: bool,
) -> Result<()> {
    println!("\x1b[1mOneNote → Logseq Exporter\x1b[0m\n");

    let token = auth::get_token(&http).await?;
    let client = onenote::OneNoteClient::new(http.clone(), token);

    if !dry_run {
        if !public_only {
            logseq::write_graph_config(&logseq_dir)?;
        }
        std::fs::create_dir_all(&public_dir)?;
    }

    let spinner = ProgressBar::new_spinner();
    spinner.set_style(
        ProgressStyle::with_template("{spinner:.cyan} {msg}")
            .unwrap()
            .tick_chars("⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏ "),
    );
    spinner.enable_steady_tick(std::time::Duration::from_millis(80));

    let mut total: usize = 0;
    let mut public_results: Vec<AnalysisResult> = Vec::new();

    let notebooks = client.get_notebooks().await?;

    for nb in &notebooks {
        if let Some(ref filter) = notebook_filter {
            if nb.name.to_lowercase() != filter.to_lowercase() {
                continue;
            }
        }

        let sections = client.get_sections(&nb.id, &nb.name).await?;

        for sec in &sections {
            let pages = client.get_pages(sec).await?;

            for mut page in pages {
                spinner.set_message(format!(
                    "\x1b[36m{}\x1b[0m / {} / {}",
                    nb.name,
                    sec.name,
                    &page.title[..page.title.len().min(50)]
                ));

                page.html = client.get_page_html(&page.content_url).await?;
                let md = converter::html_to_markdown(&page.html);

                if !dry_run && !public_only {
                    logseq::write_page(&page, &md, &logseq_dir)?;
                }

                let result = if use_ollama {
                    analyzer::analyze_with_ollama(page, &md, &http, &model, &ollama_url).await
                } else {
                    analyzer::analyze_heuristic(page, &md)
                };

                if result.is_public {
                    if !dry_run {
                        write_public_note(&result, &md, &public_dir)?;
                    }
                    public_results.push(result);
                }

                total += 1;
                // Polite rate limiting
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
        }
    }

    spinner.finish_and_clear();

    println!("\x1b[32m✓ Exported {} pages\x1b[0m", total);
    println!("\x1b[33m★ {} notes flagged as public-worthy\x1b[0m\n", public_results.len());

    if !public_only {
        println!("Logseq graph → \x1b[1m{}\x1b[0m", logseq_dir.display());
        println!("  Open Logseq → Add Graph → select that folder\n");
    }

    if !public_results.is_empty() {
        print_public_table(&public_results);
        if !dry_run {
            write_public_index(&public_results, &public_dir)?;
            println!("\nPublic notes → \x1b[1m{}\x1b[0m", public_dir.display());
        }
    }

    if dry_run {
        println!("\n\x1b[2m(dry run — no files written)\x1b[0m");
    }

    Ok(())
}

fn write_public_note(result: &AnalysisResult, md: &str, public_dir: &Path) -> Result<()> {
    let cat_dir = public_dir.join(&result.category);
    std::fs::create_dir_all(&cat_dir)?;

    let slug = logseq::slugify(&result.page.title);
    let created = result.page.created.get(..10).unwrap_or("");

    let frontmatter = format!(
        "---\ntitle: \"{}\"\ncategory: {}\nsource: onenote\nnotebook: {}\nsection: {}\ncreated: {}\npublic_confidence: {:.2}\n---\n\n",
        result.page.title,
        result.category,
        result.page.notebook_name,
        result.page.section_name,
        created,
        result.confidence,
    );

    std::fs::write(cat_dir.join(format!("{}.md", slug)), format!("{}{}", frontmatter, md))?;
    Ok(())
}

fn write_public_index(results: &[AnalysisResult], public_dir: &Path) -> Result<()> {
    use std::collections::BTreeMap;

    let mut by_cat: BTreeMap<&str, Vec<&AnalysisResult>> = BTreeMap::new();
    for r in results {
        by_cat.entry(&r.category).or_default().push(r);
    }

    let mut lines = vec![
        "# Public Knowledge Base\n".to_string(),
        "_Exported from OneNote — notes worth sharing._\n".to_string(),
    ];

    for (cat, items) in &by_cat {
        lines.push(format!("\n## {}\n", capitalise(cat)));
        let mut sorted = items.to_vec();
        sorted.sort_by(|a, b| b.confidence.partial_cmp(&a.confidence).unwrap());
        for item in sorted {
            let slug = logseq::slugify(&item.page.title);
            lines.push(format!(
                "- [{}]({}/{}.md) — {}",
                item.page.title, cat, slug, item.reason
            ));
        }
    }

    std::fs::write(public_dir.join("README.md"), lines.join("\n"))?;
    Ok(())
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        None => String::new(),
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
    }
}

fn print_public_table(results: &[AnalysisResult]) {
    let mut sorted = results.to_vec();
    sorted.sort_by(|a, b| b.confidence.partial_cmp(&a.confidence).unwrap());

    println!("{:<42} {:<20} {:<12} {}", "Title", "Notebook", "Category", "Confidence");
    println!("{}", "─".repeat(90));
    for r in &sorted {
        println!(
            "{:<42} {:<20} {:<12} {:.0}%",
            truncate(&r.page.title, 41),
            truncate(&r.page.notebook_name, 19),
            r.category,
            r.confidence * 100.0,
        );
    }
    println!();
}

fn truncate(s: &str, max: usize) -> &str {
    if s.len() <= max {
        s
    } else {
        &s[..max]
    }
}

async fn list_notebooks(client: &onenote::OneNoteClient) -> Result<()> {
    let nbs = client.get_notebooks().await?;
    println!("\n\x1b[1mYour OneNote Notebooks\x1b[0m\n");
    for nb in &nbs {
        println!("  \x1b[1m{}\x1b[0m  ({})", nb.name, nb.id);
        let sections = client.get_sections(&nb.id, &nb.name).await?;
        for sec in &sections {
            println!("    └─ {}  ({})", sec.name, sec.id);
        }
    }
    Ok(())
}
