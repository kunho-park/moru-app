//! Only the preconfigured loopback routes are queried. A name, model family,
//! `thinking` capability flag, or a boolean on/off switch is not a level list.

use std::time::Duration;

use moru_llm::Effort;
use reqwest::RequestBuilder;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
use tokio::sync::OnceCell;

use super::{CatalogEntry, Workbench, push_catalog, valid_model_id};
use crate::detail;

async fn metadata<T: DeserializeOwned>(req: RequestBuilder) -> Result<T, String> {
    let mut response = req
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .map_err(|_| "로컬 모델 서버에 연결할 수 없어요.")?
        .error_for_status()
        .map_err(|_| "로컬 서버에서 모델 정보를 확인할 수 없어요.")?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "로컬 모델 정보를 읽을 수 없어요.")?
    {
        if chunk.len() > 1024 * 1024 - bytes.len() {
            return Err("로컬 모델 정보가 너무 커요.".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "로컬 모델 정보 형식을 확인할 수 없어요.".into())
}

/// An absent runner should cost a moment: Windows takes about two seconds to
/// refuse a loopback connection, and setup asks every runner.
async fn listening(origin: &url::Url) -> bool {
    let Ok(addresses) = origin.socket_addrs(|| None) else {
        return false;
    };
    for address in addresses {
        let connect = tokio::net::TcpStream::connect(address);
        if let Ok(Ok(_)) = tokio::time::timeout(Duration::from_millis(500), connect).await {
            return true;
        }
    }
    false
}

#[derive(Deserialize)]
struct OllamaTags {
    models: Vec<OllamaName>,
}
#[derive(Deserialize)]
struct OllamaName {
    name: String,
}
#[derive(Deserialize)]
struct OpenAiList {
    data: Vec<Instance>,
}
#[derive(Deserialize)]
struct Instance {
    id: String,
}

#[derive(Deserialize)]
struct OllamaShow {
    thinking: Option<OllamaThinking>,
}
#[derive(Deserialize)]
struct OllamaThinking {
    values: Vec<Value>,
}

#[derive(Deserialize)]
struct LmStudio {
    models: Vec<LmModel>,
}
#[derive(Deserialize)]
struct LmModel {
    #[serde(rename = "type")]
    kind: String,
    key: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    loaded_instances: Vec<Instance>,
    capabilities: Option<LmCapabilities>,
}
#[derive(Deserialize)]
struct LmCapabilities {
    reasoning: Option<LmReasoning>,
}
#[derive(Deserialize)]
struct LmReasoning {
    allowed_options: Vec<String>,
}

impl LmModel {
    fn efforts(&self) -> Vec<Effort> {
        let Some(reasoning) = self
            .capabilities
            .as_ref()
            .and_then(|c| c.reasoning.as_ref())
        else {
            return Vec::new();
        };
        // LM Studio's public reasoning options are off/on/low/medium/high.
        [Effort::Low, Effort::Medium, Effort::High]
            .into_iter()
            .filter(|e| reasoning.allowed_options.iter().any(|v| v == e.as_str()))
            .collect()
    }
}

async fn lm_studio(wb: &Workbench) -> Result<LmStudio, String> {
    let (origin, _) = wb.local_route("lm-studio")?;
    metadata(
        wb.0.model_transport
            .get(origin.join("/api/v1/models").map_err(detail)?),
    )
    .await
}

/// Reuse a server's single native list across roles in this IPC call only;
/// never reuse mutable capabilities across saves, jobs or account changes.
#[derive(Default)]
pub(super) struct LocalEfforts {
    lm: OnceCell<Result<LmStudio, String>>,
}

impl LocalEfforts {
    pub(super) async fn get(
        &self,
        wb: &Workbench,
        provider: &str,
        id: &str,
    ) -> Result<Vec<Effort>, String> {
        match provider {
            "ollama" => {
                let (origin, _) = wb.local_route(provider)?;
                let show: OllamaShow = metadata(
                    wb.0.model_transport
                        .post(origin.join("/api/show").map_err(detail)?)
                        .json(&serde_json::json!({"model":id})),
                )
                .await?;
                Ok(show.thinking.map_or_else(Vec::new, |t| {
                    Effort::ALL
                        .into_iter()
                        .filter(|e| t.values.iter().any(|v| v.as_str() == Some(e.as_str())))
                        .collect()
                }))
            }
            "lm-studio" => {
                let list = self
                    .lm
                    .get_or_init(|| lm_studio(wb))
                    .await
                    .as_ref()
                    .map_err(Clone::clone)?;
                Ok(list
                    .models
                    .iter()
                    .find(|row| {
                        row.kind == "llm"
                            && (row.key == id
                                || row
                                    .loaded_instances
                                    .iter()
                                    .any(|instance| instance.id == id))
                    })
                    .map_or_else(Vec::new, LmModel::efforts))
            }
            _ => Ok(Vec::new()),
        }
    }
}

pub(super) async fn list(
    wb: &Workbench,
    out: &mut Vec<CatalogEntry>,
    provider: &str,
    query: &str,
) -> Result<(), String> {
    let (origin, _) = wb.local_route(provider)?;
    if !listening(&origin).await {
        return Err("로컬 모델 서버에 연결할 수 없어요.".into());
    }
    if provider == "lm-studio"
        && let Ok(native) = lm_studio(wb).await
    {
        for model in native.models.iter().filter(|m| m.kind == "llm") {
            for id in std::iter::once(&model.key).chain(
                model
                    .loaded_instances
                    .iter()
                    .map(|i| &i.id)
                    .filter(|id| *id != &model.key),
            ) {
                if valid_model_id(id)
                    && let Some(row) =
                        push_catalog(out, provider, id, &model.display_name, query, None)
                {
                    row.efforts = model.efforts();
                }
            }
        }
    } else if provider == "ollama" {
        let list: OllamaTags = metadata(
            wb.0.model_transport
                .get(origin.join("/api/tags").map_err(detail)?),
        )
        .await?;
        for row in list.models.into_iter().filter(|m| valid_model_id(&m.name)) {
            push_catalog(out, provider, &row.name, &row.name, query, None);
        }
    } else {
        // Older LM Studio and other OpenAI-compatible servers list only IDs.
        let list: OpenAiList = metadata(
            wb.0.model_transport
                .get(origin.join("/v1/models").map_err(detail)?),
        )
        .await?;
        for row in list.data.into_iter().filter(|m| valid_model_id(&m.id)) {
            push_catalog(out, provider, &row.id, &row.id, query, None);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lm_studio_exposes_only_its_advertised_named_controls() {
        let row = |options: Value| -> LmModel {
            serde_json::from_value(json!({
                "type":"llm", "key":"luna",
                "capabilities":{"reasoning":{"allowed_options": options}}
            }))
            .unwrap()
        };
        assert_eq!(
            row(json!(["high", "low", "low", "off", "other"])).efforts(),
            [Effort::Low, Effort::High]
        );
        assert!(row(json!(["on", "off"])).efforts().is_empty());
        assert!(row(json!([])).efforts().is_empty());
    }
}
