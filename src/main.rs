mod app;
mod auth;
mod analyzer;
mod converter;
mod export;
mod logseq;
mod onenote;
mod ollama;
mod reformat;
mod review;

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};
use indicatif::{ProgressBar, ProgressStyle};

#[derive(Parser)]
#[command(
    name = "onenote-export",
    about = "Export OneNote notebooks to Logseq Markdown\n\nRun without a subcommand to open the desktop app."
)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,

    /// Port for the local server (desktop app + review UI)
    #[arg(long, global = true, default_value_t = 8080)]
    port: u16,

    /// Ollama model to use
    #[arg(long, global = true, default_value = "gemma4:latest")]
    model: String,

    /// Ollama server URL
    #[arg(long, global = true, default_value = "http://localhost:11434")]
    ollama_url: String,
}

#[derive(Subcommand)]
enum Cmd {
    /// Export all OneNote pages to Logseq Markdown (headless)
    Export {
        #[arg(long, default_value = "output/logseq")]
        logseq_dir: PathBuf,
        #[arg(long, default_value = "output/public")]
        public_dir: PathBuf,
        #[arg(long)]
        use_ollama: bool,
        #[arg(long)]
        notebook: Option<String>,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        public_only: bool,
    },

    /// List all OneNote notebooks and their sections
    Notebooks,

    /// Clear the saved Microsoft authentication token
    Logout,

    /// Start the interactive note review UI (browser-based)
    Review {
        #[arg(long, default_value = "output/logseq")]
        logseq_dir: PathBuf,
        #[arg(long, default_value = "output/public")]
        public_dir: PathBuf,
    },

    /// Bulk reformat or add explanations to exported notes
    Reformat {
        #[arg(long, default_value = "output/logseq")]
        logseq_dir: PathBuf,
        #[arg(long, default_value = "explain")]
        mode: reformat::ReformatMode,
        #[arg(long)]
        notebook: Option<String>,
        #[arg(long)]
        dry_run: bool,
    },
}

// main() is a plain fn — wry requires the main thread for WKWebView on macOS.
// CLI subcommands spin up their own tokio runtime manually.
fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.cmd {
        None => {
            // No subcommand → open the desktop app
            app::run(
                PathBuf::from("output/logseq"),
                PathBuf::from("output/public"),
                cli.model,
                cli.ollama_url,
                cli.port,
            )
        }

        Some(cmd) => {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?
                .block_on(dispatch(cmd, cli.port, cli.model, cli.ollama_url))
        }
    }
}

async fn dispatch(cmd: Cmd, port: u16, model: String, ollama_url: String) -> Result<()> {
    let http = reqwest::Client::new();

    match cmd {
        Cmd::Export {
            logseq_dir,
            public_dir,
            use_ollama,
            notebook,
            dry_run,
            public_only,
        } => {
            println!("\x1b[1mOneNote → Logseq Exporter\x1b[0m\n");

            let spinner = ProgressBar::new_spinner();
            spinner.set_style(
                ProgressStyle::with_template("{spinner:.cyan} {msg}")
                    .unwrap()
                    .tick_chars("⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏ "),
            );
            spinner.enable_steady_tick(std::time::Duration::from_millis(80));

            let (progress_tx, mut progress_rx) = tokio::sync::mpsc::channel::<export::ExportEvent>(64);

            let spinner2 = spinner.clone();
            tokio::spawn(async move {
                while let Some(evt) = progress_rx.recv().await {
                    match evt {
                        export::ExportEvent::Progress { notebook, section, title, count } => {
                            spinner2.set_message(format!(
                                "\x1b[36m{}\x1b[0m / {} / {} ({})",
                                notebook, section, &title[..title.len().min(50)], count
                            ));
                        }
                        export::ExportEvent::Done { total, public_count } => {
                            spinner2.finish_and_clear();
                            println!("\x1b[32m✓ Exported {} pages\x1b[0m", total);
                            println!("\x1b[33m★ {} notes flagged as public-worthy\x1b[0m\n", public_count);
                        }
                        export::ExportEvent::Error(msg) => {
                            spinner2.finish_and_clear();
                            eprintln!("\x1b[31m✗ Export error: {}\x1b[0m", msg);
                        }
                    }
                }
            });

            let cfg = export::ExportConfig {
                logseq_dir,
                public_dir,
                use_ollama,
                model,
                ollama_url,
                notebook_filter: notebook,
                dry_run,
                public_only,
            };

            export::run(http, cfg, Some(progress_tx)).await
        }

        Cmd::Notebooks => {
            let token = auth::get_token(&http).await?;
            let client = onenote::OneNoteClient::new(http, token);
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

        Cmd::Logout => {
            auth::clear_cache();
            println!("Token cache cleared.");
            Ok(())
        }

        Cmd::Review { logseq_dir, public_dir } => {
            review::run(logseq_dir, public_dir, model, ollama_url, port).await
        }

        Cmd::Reformat { logseq_dir, mode, notebook, dry_run } => {
            println!("\x1b[1mReformat Notes\x1b[0m  mode={:?}\n", mode);

            let (progress_tx, mut progress_rx) = tokio::sync::mpsc::channel::<reformat::ReformatEvent>(64);

            tokio::spawn(async move {
                while let Some(evt) = progress_rx.recv().await {
                    match evt {
                        reformat::ReformatEvent::Progress { file, count, total } => {
                            println!("  [{}/{}] {}", count, total, file);
                        }
                        reformat::ReformatEvent::Done { processed } => {
                            println!("\n\x1b[32m✓ Processed {} notes\x1b[0m", processed);
                        }
                        reformat::ReformatEvent::Error(msg) => {
                            eprintln!("\x1b[31m✗ Error: {}\x1b[0m", msg);
                        }
                    }
                }
            });

            let cfg = reformat::ReformatConfig {
                logseq_dir,
                mode,
                model,
                ollama_url,
                dry_run,
                notebook_filter: notebook,
            };

            reformat::run(cfg, Some(progress_tx)).await
        }
    }
}
