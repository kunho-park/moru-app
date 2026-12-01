//! The OpenAI-compatible server named in settings: a runner on another
//! machine, a gateway, a reseller. Its models are whatever `/models` lists.

use std::time::Duration;

use serde::Deserialize;

use super::{CUSTOM, CatalogEntry, Workbench, push_catalog, valid_model_id};

#[cfg(test)]
mod tests;

#[derive(Deserialize)]
struct List {
    data: Vec<Listed>,
}

#[derive(Deserialize)]
struct Listed {
    id: String,
}

const LIST_LIMIT: usize = 4 * 1024 * 1024;

pub(super) async fn list(
    wb: &Workbench,
    out: &mut Vec<CatalogEntry>,
    query: &str,
) -> Result<(), String> {
    let base = wb.custom_server()?;
    let key = wb.custom_key().await?;
    let mut request =
        wb.0.model_transport
            .get(format!("{}/models", base.as_str().trim_end_matches('/')))
            .timeout(Duration::from_secs(10));
    if let Some(key) = &key {
        request = request.bearer_auth(key);
    }
    let mut response = request
        .send()
        .await
        .map_err(|_| "커스텀 서버에 연결할 수 없어요.")?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!(
            "커스텀 서버가 모델 목록을 주지 않았어요 (HTTP {}).",
            status.as_u16()
        ));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "커스텀 서버의 모델 목록을 읽을 수 없어요.")?
    {
        if chunk.len() > LIST_LIMIT - bytes.len() {
            return Err("커스텀 서버의 모델 목록이 너무 커요.".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    let list: List = serde_json::from_slice(&bytes)
        .map_err(|_| "커스텀 서버의 모델 목록 형식을 확인할 수 없어요.")?;
    for row in list.data.into_iter().filter(|row| valid_model_id(&row.id)) {
        push_catalog(out, CUSTOM, &row.id, &row.id, query, None);
    }
    Ok(())
}
