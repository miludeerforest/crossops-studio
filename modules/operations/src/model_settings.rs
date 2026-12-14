use std::collections::HashSet;
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use reqwest::{Client, StatusCode, Url};
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Serialize)]
pub struct ModelOption {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owned_by: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelList {
    pub endpoint: String,
    pub models: Vec<ModelOption>,
}

pub fn validate_model_url(value: &str) -> anyhow::Result<()> {
    parse_http_url(value).map(|_| ())
}

pub async fn fetch_model_list(model_url: &str, api_key: &str) -> anyhow::Result<ModelList> {
    let api_key = api_key.trim();
    if api_key.is_empty() {
        bail!("大模型 API Key 未配置");
    }
    let endpoints = model_list_endpoints(model_url)?;
    let client = Client::builder().timeout(Duration::from_secs(30)).build()?;
    let mut failures = Vec::new();

    for (index, endpoint) in endpoints.iter().enumerate() {
        let response = client
            .get(endpoint)
            .header("Accept", "application/json")
            .bearer_auth(api_key)
            .send()
            .await
            .with_context(|| format!("读取模型列表失败：{endpoint}"))?;
        let status = response.status();
        let body = response
            .text()
            .await
            .with_context(|| format!("读取模型列表响应失败：{endpoint}"))?;

        if !status.is_success() {
            failures.push(format!("{endpoint} 返回 HTTP {status}"));
            if matches!(
                status,
                StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
            ) && index + 1 < endpoints.len()
            {
                continue;
            }
            bail!(
                "读取模型列表失败：{}",
                format_model_list_error(status, &body)
            );
        }

        let payload: Value = serde_json::from_str(&body)
            .with_context(|| format!("模型列表响应不是有效 JSON：{}", truncate(&body, 240)))?;
        match parse_model_list(&payload) {
            Ok(models) if !models.is_empty() => {
                return Ok(ModelList {
                    endpoint: endpoint.clone(),
                    models,
                });
            }
            Ok(_) => failures.push(format!("{endpoint} 未返回模型")),
            Err(error) => failures.push(format!("{endpoint}：{error}")),
        }
        if index + 1 == endpoints.len() {
            break;
        }
    }

    bail!(
        "读取模型列表失败：{}",
        if failures.is_empty() {
            "响应中没有可识别的模型".to_string()
        } else {
            failures.join("；")
        }
    )
}

pub fn model_list_endpoints(model_url: &str) -> anyhow::Result<Vec<String>> {
    let parsed = parse_http_url(model_url)?;
    let mut base = parsed.clone();
    let path = strip_model_endpoint_suffix(parsed.path());
    base.set_path(&path);
    base.set_query(None);
    base.set_fragment(None);

    let primary = append_path(&base, "models");
    let mut endpoints = vec![primary.clone()];
    if !has_api_version_segment(&path) {
        let fallback = append_path(&base, "v1/models");
        if fallback != primary {
            endpoints.push(fallback);
        }
    }
    Ok(endpoints)
}

pub fn parse_model_list(payload: &Value) -> anyhow::Result<Vec<ModelOption>> {
    let containers = [
        payload.get("data"),
        payload.get("models"),
        payload.get("result"),
        payload.pointer("/result/data"),
        payload.pointer("/result/models"),
    ];
    let mut models = Vec::new();
    let mut seen = HashSet::new();

    for container in containers.into_iter().flatten() {
        collect_model_options(container, &mut models, &mut seen);
    }
    if models.is_empty() && payload.is_array() {
        collect_model_options(payload, &mut models, &mut seen);
    }
    if models.is_empty() {
        return Err(anyhow!("响应中没有 data/models 模型数组"));
    }
    Ok(models)
}

fn collect_model_options(value: &Value, models: &mut Vec<ModelOption>, seen: &mut HashSet<String>) {
    match value {
        Value::Array(values) => {
            for value in values {
                collect_model_options(value, models, seen);
            }
        }
        Value::String(value) => {
            let trimmed = value.trim();
            if (trimmed.starts_with('{') || trimmed.starts_with('['))
                && let Ok(nested) = serde_json::from_str::<Value>(trimmed)
            {
                collect_model_options(&nested, models, seen);
            } else {
                insert_model(value, None, models, seen);
            }
        }
        Value::Object(object) => {
            if let Some(id) = ["id", "model", "name"]
                .into_iter()
                .find_map(|key| object.get(key).and_then(Value::as_str))
            {
                let owned_by = object
                    .get("owned_by")
                    .or_else(|| object.get("ownedBy"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(ToOwned::to_owned);
                insert_model(id, owned_by, models, seen);
                return;
            }
            for key in ["data", "models"] {
                if let Some(nested) = object.get(key) {
                    collect_model_options(nested, models, seen);
                }
            }
        }
        _ => {}
    }
}

fn insert_model(
    value: &str,
    owned_by: Option<String>,
    models: &mut Vec<ModelOption>,
    seen: &mut HashSet<String>,
) {
    let id = value.trim();
    if id.is_empty() || !seen.insert(id.to_string()) {
        return;
    }
    models.push(ModelOption {
        id: id.to_string(),
        owned_by,
    });
}

fn parse_http_url(value: &str) -> anyhow::Result<Url> {
    let value = value.trim();
    if value.is_empty() {
        bail!("大模型 URL 未配置");
    }
    let url = Url::parse(value).context("大模型 URL 格式无效")?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        bail!("大模型 URL 必须是 http 或 https 地址");
    }
    Ok(url)
}

fn strip_model_endpoint_suffix(path: &str) -> String {
    let path = path.trim_end_matches('/');
    ["/chat/completions", "/models"]
        .into_iter()
        .find_map(|suffix| path.strip_suffix(suffix))
        .filter(|base| !base.is_empty())
        .unwrap_or(path)
        .to_string()
}

fn append_path(base: &Url, suffix: &str) -> String {
    let mut url = base.clone();
    let path = format!("{}/{}", url.path().trim_end_matches('/'), suffix);
    url.set_path(&path);
    url.to_string()
}

fn has_api_version_segment(path: &str) -> bool {
    path.split('/').any(|segment| {
        matches!(segment, "v1" | "v2" | "v3")
            || segment.starts_with("v1beta")
            || segment.starts_with("v1alpha")
    })
}

fn format_model_list_error(status: StatusCode, body: &str) -> String {
    let detail = truncate(body, 240);
    if detail.is_empty() {
        format!("HTTP {status}")
    } else {
        format!("HTTP {status}: {detail}")
    }
}

fn truncate(value: &str, max_chars: usize) -> String {
    let mut chars = value.chars();
    let result = chars.by_ref().take(max_chars).collect::<String>();
    if chars.next().is_some() {
        format!("{result}…")
    } else {
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn supports_newapi_model_endpoint_suffixes() {
        assert_eq!(
            model_list_endpoints("https://example.test/v1").unwrap(),
            vec!["https://example.test/v1/models"]
        );
        assert_eq!(
            model_list_endpoints("https://example.test/v1/chat/completions").unwrap(),
            vec!["https://example.test/v1/models"]
        );
        assert_eq!(
            model_list_endpoints("https://example.test/v1/models/").unwrap(),
            vec!["https://example.test/v1/models"]
        );
    }

    #[test]
    fn falls_back_to_v1_models_for_a_host_only_url() {
        assert_eq!(
            model_list_endpoints("https://example.test").unwrap(),
            vec![
                "https://example.test/models",
                "https://example.test/v1/models"
            ]
        );
    }

    #[test]
    fn preserves_newapi_ids_with_prefixes_and_suffixes() {
        let payload = json!({
            "object": "list",
            "success": true,
            "data": [
                {"id": "provider/gemini-3.7-flash:thinking", "owned_by": "google"},
                {"id": "deepseek-v4-high"}
            ]
        });
        let models = parse_model_list(&payload).unwrap();
        assert_eq!(models[0].id, "provider/gemini-3.7-flash:thinking");
        assert_eq!(models[1].id, "deepseek-v4-high");
    }

    #[test]
    fn accepts_string_and_gemini_style_model_lists() {
        let payload = json!({
            "models": ["gemini-3.7-flash", {"name": "models/gemini-2.5-pro"}]
        });
        let models = parse_model_list(&payload).unwrap();
        assert_eq!(
            models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            ["gemini-3.7-flash", "models/gemini-2.5-pro"]
        );
    }

    #[test]
    fn accepts_stringified_model_list_payloads() {
        let payload = json!({
            "result": r#"{"data":[{"id":"provider/model:latest"}]}"#
        });
        let models = parse_model_list(&payload).unwrap();
        assert_eq!(models[0].id, "provider/model:latest");
    }
}
