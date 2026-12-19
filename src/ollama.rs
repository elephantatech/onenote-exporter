use serde::{Deserialize, Serialize};

// ── Provider config ───────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum LlmProvider {
    #[default]
    Ollama,
    Anthropic,
    OpenAI,
    Custom,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmConfig {
    #[serde(default)]
    pub provider: LlmProvider,
    pub base_url: String,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub num_ctx: Option<u32>,
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            provider: LlmProvider::Ollama,
            base_url: "http://localhost:11434".to_string(),
            model: "gemma4:latest".to_string(),
            api_key: None,
            num_ctx: None,
        }
    }
}

impl LlmConfig {
    #[allow(dead_code)]
    pub fn completion_url(&self) -> String {
        format!(
            "{}/v1/chat/completions",
            self.base_url.trim_end_matches('/')
        )
    }

    pub fn chat_url(&self) -> String {
        match self.provider {
            LlmProvider::Ollama => format!("{}/api/chat", self.base_url.trim_end_matches('/')),
            _ => format!(
                "{}/v1/chat/completions",
                self.base_url.trim_end_matches('/')
            ),
        }
    }
}

/// Test connectivity to the configured LLM provider.
/// Returns Ok(model_list) for Ollama, Ok(vec![]) for API providers.
pub async fn test_connection(cfg: &LlmConfig) -> Result<Vec<String>, String> {
    let client = reqwest::Client::new();
    match cfg.provider {
        LlmProvider::Ollama => {
            let url = format!("{}/api/tags", cfg.base_url.trim_end_matches('/'));
            let resp = client
                .get(&url)
                .timeout(std::time::Duration::from_secs(10))
                .send()
                .await
                .map_err(|e| e.to_string())?;
            if !resp.status().is_success() {
                return Err(format!("Ollama returned HTTP {}", resp.status()));
            }
            #[derive(Deserialize)]
            struct Tags {
                models: Vec<TagModel>,
            }
            #[derive(Deserialize)]
            struct TagModel {
                name: String,
            }
            let tags: Tags = resp.json().await.map_err(|e| e.to_string())?;
            Ok(tags.models.into_iter().map(|m| m.name).collect())
        }
        _ => {
            // For API providers: send a minimal completion to verify key + endpoint
            let url = format!("{}/v1/chat/completions", cfg.base_url.trim_end_matches('/'));
            let body = serde_json::json!({
                "model": cfg.model,
                "messages": [{"role": "user", "content": "hi"}],
                "max_tokens": 1,
                "stream": false
            });
            let mut req = client
                .post(&url)
                .json(&body)
                .timeout(std::time::Duration::from_secs(15));
            if let Some(key) = &cfg.api_key {
                req = req.header("Authorization", format!("Bearer {}", key));
            }
            let resp = req.send().await.map_err(|e| e.to_string())?;
            if resp.status() == 401 {
                return Err("Invalid API key (401 Unauthorized)".to_string());
            }
            if !resp.status().is_success() {
                return Err(format!("HTTP {}", resp.status()));
            }
            Ok(vec![])
        }
    }
}

/// Describe an image using Ollama's vision API (e.g. gemma4:latest).
/// Returns a brief alt-text description, or an empty string on failure.
pub async fn describe_image(base_url: &str, model: &str, image_bytes: &[u8]) -> String {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(image_bytes);

    #[derive(Serialize)]
    struct VisionReq {
        model: String,
        prompt: String,
        images: Vec<String>,
        stream: bool,
    }
    #[derive(Deserialize)]
    struct VisionResp {
        response: Option<String>,
    }

    let req = VisionReq {
        model: model.to_string(),
        prompt: "Describe this image in one concise sentence suitable for an alt-text attribute. Focus on the technical content if it is a diagram or screenshot.".to_string(),
        images: vec![b64],
        stream: false,
    };

    let url = format!("{}/api/generate", base_url.trim_end_matches('/'));
    let client = reqwest::Client::new();
    match client
        .post(&url)
        .json(&req)
        .timeout(std::time::Duration::from_secs(60))
        .send()
        .await
    {
        Ok(r) => r
            .json::<VisionResp>()
            .await
            .ok()
            .and_then(|v| v.response)
            .unwrap_or_default()
            .trim()
            .to_string(),
        Err(_) => String::new(),
    }
}

pub fn completion_url(base: &str) -> String {
    format!("{}/v1/chat/completions", base.trim_end_matches('/'))
}

#[allow(dead_code)]
pub fn chat_url(base: &str) -> String {
    format!("{}/api/chat", base.trim_end_matches('/'))
}

// --- Non-streaming: /v1/chat/completions (used by analyzer) ---

#[derive(Serialize)]
pub struct CompletionRequest {
    pub model: String,
    pub messages: Vec<OllamaMsg>,
    pub stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub num_ctx: Option<u32>,
}

#[derive(Serialize, Clone)]
pub struct OllamaMsg {
    pub role: String,
    pub content: String,
}

#[derive(Deserialize)]
pub struct CompletionResponse {
    pub choices: Vec<CompletionChoice>,
}

#[derive(Deserialize)]
pub struct CompletionChoice {
    pub message: CompletionMsgOut,
}

#[derive(Deserialize)]
pub struct CompletionMsgOut {
    pub content: String,
}

// --- Streaming: /api/chat (Ollama native NDJSON, used by review) ---

#[derive(Serialize)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<OllamaMsg>,
    pub stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub num_ctx: Option<u32>,
}

/// One NDJSON line from Ollama /api/chat with stream:true
#[derive(Deserialize)]
pub struct ChatStreamChunk {
    pub message: Option<ChatStreamMsg>,
    pub done: bool,
}

#[derive(Deserialize)]
pub struct ChatStreamMsg {
    pub content: Option<String>,
}
