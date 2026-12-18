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
    // Port 0 → OS picks an ephemeral port; eliminates port-squatting risk.
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<(u16, String)>();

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
                0, // bind to port 0 — OS assigns ephemeral port
                Some(ready_tx),
            )
            .await
            {
                eprintln!("Server error: {}", e);
            }
        });
    });

    // Abort if the server fails to start — never fall back to a default port.
    let (bound_port, launch_token) = ready_rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .map_err(|_| anyhow::anyhow!("Server did not start within 10 seconds"))?;

    // Embed the per-launch token in the URL; the JS stores it and sends it
    // as X-App-Token on every subsequent fetch().
    let url = format!("http://127.0.0.1:{}/?t={}", bound_port, launch_token);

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
