use anyhow::{bail, Result};
use serde::Deserialize;
use std::time::Duration;

const GRAPH_BASE: &str = "https://graph.microsoft.com/v1.0";

#[derive(Debug, Clone)]
pub struct Page {
    pub id: String,
    pub title: String,
    pub created: String,
    pub modified: String,
    pub section_name: String,
    pub notebook_name: String,
    pub content_url: String,
    pub html: String,
}

#[derive(Debug)]
pub struct Notebook {
    pub id: String,
    pub name: String,
}

#[derive(Debug)]
pub struct Section {
    pub id: String,
    pub name: String,
    pub notebook_name: String,
}

// --- Graph API wire types ---

#[derive(Deserialize)]
struct GNotebook {
    id: String,
    #[serde(rename = "displayName")]
    name: String,
}

#[derive(Deserialize)]
struct GSection {
    id: String,
    #[serde(rename = "displayName")]
    name: String,
}

#[derive(Deserialize)]
struct GPage {
    id: String,
    title: Option<String>,
    #[serde(rename = "createdDateTime")]
    created: Option<String>,
    #[serde(rename = "lastModifiedDateTime")]
    modified: Option<String>,
    #[serde(rename = "contentUrl")]
    content_url: Option<String>,
}

#[derive(Deserialize)]
struct GList<T> {
    value: Vec<T>,
    #[serde(rename = "@odata.nextLink")]
    next_link: Option<String>,
}

// ---

pub struct OneNoteClient {
    http: reqwest::Client,
    token: String,
}

impl OneNoteClient {
    pub fn new(http: reqwest::Client, token: String) -> Self {
        Self { http, token }
    }

    fn auth(&self) -> String {
        format!("Bearer {}", self.token)
    }

    async fn get_all<T: serde::de::DeserializeOwned>(&self, start_url: &str) -> Result<Vec<T>> {
        let mut items: Vec<T> = Vec::new();
        let mut url = start_url.to_string();

        loop {
            // Inner retry loop for rate limiting
            let resp = loop {
                let r = self
                    .http
                    .get(&url)
                    .header("Authorization", self.auth())
                    .send()
                    .await?;

                match r.status().as_u16() {
                    429 => {
                        let wait = r
                            .headers()
                            .get("Retry-After")
                            .and_then(|v| v.to_str().ok())
                            .and_then(|s| s.parse::<u64>().ok())
                            .unwrap_or(10);
                        tokio::time::sleep(Duration::from_secs(wait)).await;
                    }
                    401 => bail!("Unauthorized — run `onenote-export logout` and try again"),
                    403 => bail!("Forbidden — check the app has Notes.Read.All permission"),
                    s if !r.status().is_success() => {
                        bail!(
                            "Graph API error {}: {}",
                            s,
                            r.text().await.unwrap_or_default()
                        )
                    }
                    _ => break r,
                }
            };

            let list: GList<T> = resp.json().await?;
            items.extend(list.value);

            match list.next_link {
                Some(next) => url = next,
                None => break,
            }
        }

        Ok(items)
    }

    pub async fn get_notebooks(&self) -> Result<Vec<Notebook>> {
        let raw: Vec<GNotebook> = self
            .get_all(&format!("{}/me/onenote/notebooks", GRAPH_BASE))
            .await?;
        Ok(raw
            .into_iter()
            .map(|n| Notebook {
                id: n.id,
                name: n.name,
            })
            .collect())
    }

    pub async fn get_sections(
        &self,
        notebook_id: &str,
        notebook_name: &str,
    ) -> Result<Vec<Section>> {
        let raw: Vec<GSection> = self
            .get_all(&format!(
                "{}/me/onenote/notebooks/{}/sections",
                GRAPH_BASE, notebook_id
            ))
            .await?;
        Ok(raw
            .into_iter()
            .map(|s| Section {
                id: s.id,
                name: s.name,
                notebook_name: notebook_name.to_string(),
            })
            .collect())
    }

    pub async fn get_pages(&self, section: &Section) -> Result<Vec<Page>> {
        let url = format!(
            "{}/me/onenote/sections/{}/pages?$select=id,title,createdDateTime,lastModifiedDateTime,contentUrl",
            GRAPH_BASE, section.id
        );
        let raw: Vec<GPage> = self.get_all(&url).await?;
        Ok(raw
            .into_iter()
            .map(|p| Page {
                id: p.id,
                title: p.title.unwrap_or_else(|| "Untitled".to_string()),
                created: p.created.unwrap_or_default(),
                modified: p.modified.unwrap_or_default(),
                section_name: section.name.clone(),
                notebook_name: section.notebook_name.clone(),
                content_url: p.content_url.unwrap_or_default(),
                html: String::new(),
            })
            .collect())
    }

    pub async fn get_page_html(&self, content_url: &str) -> Result<String> {
        loop {
            let r = self
                .http
                .get(content_url)
                .header("Authorization", self.auth())
                .timeout(Duration::from_secs(60))
                .send()
                .await?;

            if r.status().as_u16() == 429 {
                let wait = r
                    .headers()
                    .get("Retry-After")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(10);
                tokio::time::sleep(Duration::from_secs(wait)).await;
                continue;
            }

            return Ok(r.text().await?);
        }
    }
}
