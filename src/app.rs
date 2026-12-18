use std::path::PathBuf;

use anyhow::Result;
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoop},
    window::WindowBuilder,
};
use wry::WebViewBuilder;

/// Launch the desktop window. This function takes over the main thread (required
/// by macOS WKWebView) and starts the axum server in a background tokio thread.
pub fn run(
    logseq_dir: PathBuf,
    public_dir: PathBuf,
    model: String,
    ollama_url: String,
    port: u16,
) -> Result<()> {
    // Channel to receive the port the server actually bound to.
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<u16>();

    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        rt.block_on(async move {
            let llm = crate::ollama::LlmConfig {
                model,
                base_url: ollama_url,
                ..crate::ollama::LlmConfig::default()
            };
            if let Err(e) = crate::review::run_server(
                logseq_dir,
                public_dir,
                llm,
                port,
                Some(ready_tx),
            )
            .await
            {
                eprintln!("Server error: {}", e);
            }
        });
    });

    // Wait up to 5 s for the server to be ready, then open the window.
    let bound_port = ready_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap_or(port);

    let url = format!("http://127.0.0.1:{}", bound_port);

    let event_loop = EventLoop::new();

    let window = WindowBuilder::new()
        .with_title("OneNote Exporter")
        .with_inner_size(LogicalSize::new(1280u32, 900u32))
        .with_min_inner_size(LogicalSize::new(900u32, 600u32))
        .build(&event_loop)
        .map_err(|e| anyhow::anyhow!("Window creation failed: {}", e))?;

    let _webview = WebViewBuilder::new()
        .with_url(&url)
        .build(&window)
        .map_err(|e| anyhow::anyhow!("WebView creation failed: {}", e))?;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            *control_flow = ControlFlow::Exit;
        }
    });
}
