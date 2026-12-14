use crate::{
    ai,
    config::{AiConfig, AppConfig},
    hsciq, mercado, mlm_watch, model_settings,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Extension, Multipart, Path, State},
    http::StatusCode,
    routing::{get, post, put},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::{
    sync::{RwLock, Semaphore},
    task::JoinSet,
};
type ApiResult<T> = Result<T, (StatusCode, Json<Value>)>;
#[derive(Clone)]
struct AppState {
    config: Arc<AppConfig>,
    ai_config: Arc<RwLock<AiConfig>>,
    ai_concurrency: ai::AiConcurrency,
    mlm_watch_tasks: mlm_watch::MlmWatchTaskManager,
    pool: sqlx::PgPool,
    online: bool,
}

pub async fn router(pool: sqlx::PgPool, online: bool) -> anyhow::Result<Router> {
    let mut config = AppConfig::from_env();
    if !online {
        config.hsciq_rpc_url.clear();
        config.api_key.clear();
        config.hsciq_api_key.clear();
    }
    let mut model = AiConfig::from_app_config(&config);
    if let Some((url, name, key)) = sqlx::query_as::<_, (String, String, String)>(
        "SELECT model_url,model_name,api_key FROM logistics.model_settings",
    )
    .fetch_optional(&pool)
    .await?
    {
        model = AiConfig {
            model_url: url,
            model_name: name,
            api_key: model_vault::open("operations", &key)?,
        };
    }
    let tasks = mlm_watch::MlmWatchTaskManager::new(config.mlm_watch_concurrency);
    tasks.spawn_cleanup();
    let state = AppState {
        ai_concurrency: ai::AiConcurrency::new(
            config.ai_concurrency,
            config.ai_queue_capacity,
            config.ai_per_account_concurrency,
            config.ai_queue_timeout_seconds,
        ),
        config: Arc::new(config),
        ai_config: Arc::new(RwLock::new(model)),
        mlm_watch_tasks: tasks,
        pool,
        online,
    };
    Ok(Router::new()
        .route("/api/dashboard", get(dashboard))
        .route("/api/dashboard/refresh", post(refresh))
        .route("/api/settings", get(settings).put(schedule))
        .route("/api/model-settings", put(save_model_settings))
        .route("/api/model-settings/models", post(fetch_model_models))
        .route("/api/hs-code/query", post(hs_code_batch_query))
        .route("/api/hs-code/batch-query", post(hs_code_batch_query))
        .route("/api/hs-code/detail", post(hs_code_detail))
        .route("/api/mercado/analyze", post(mercado_analyze))
        .route(
            "/api/mlm-watch/analyze",
            post(mlm_watch_analyze).layer(DefaultBodyLimit::max(86 * 1024 * 1024)),
        )
        .route(
            "/api/mlm-watch/tasks",
            get(mlm_watch_tasks)
                .post(mlm_watch_analyze)
                .layer(DefaultBodyLimit::max(86 * 1024 * 1024)),
        )
        .route("/api/mlm-watch/tasks/{id}", get(mlm_watch_task))
        .with_state(state))
}
fn offline() -> (StatusCode, Json<Value>) {
    api_error(
        StatusCode::SERVICE_UNAVAILABLE,
        "外部服务未启用，未发送请求。",
    )
}
async fn dashboard(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(
        crate::dashboard::snapshot(&state.pool)
            .await
            .map_err(internal_error)?,
    ))
}
async fn refresh(
    State(state): State<AppState>,
    Extension(account): Extension<String>,
) -> ApiResult<Json<Value>> {
    if !state.online {
        return Err(offline());
    }
    let config = state.ai_config.read().await.clone();
    Ok(Json(
        crate::dashboard::refresh(
            &state.pool,
            &state.config,
            &config,
            &state.ai_concurrency,
            &account,
        )
        .await
        .map_err(internal_error)?,
    ))
}
fn status(c: &AiConfig) -> Value {
    json!({"model_url":c.model_url,"model_name":c.model_name,"api_key_configured":!c.api_key.is_empty()})
}
async fn settings(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let time: String = sqlx::query_scalar("select daily_update_time from logistics.preferences")
        .fetch_one(&state.pool)
        .await
        .map_err(internal_error)?;
    let carriers=state.config.carriers.iter().map(|c|json!({"code":c.code,"name":c.name,"prefix":c.prefix,"prefixes":c.waybill_prefixes()})).collect::<Vec<_>>();
    let model = status(&*state.ai_config.read().await);
    Ok(Json(
        json!({"settings":{"daily_update_time":time},"model":model,"carriers":carriers,"credentials":[],"online":state.online}),
    ))
}
async fn schedule(
    State(state): State<AppState>,
    Json(input): Json<Value>,
) -> ApiResult<Json<Value>> {
    let times = crate::schedule::normalize_daily_times(
        input["daily_update_time"].as_str().unwrap_or_default(),
    )
    .ok_or_else(|| bad_request("时间无效"))?;
    sqlx::query("update logistics.preferences set daily_update_time=$1")
        .bind(times)
        .execute(&state.pool)
        .await
        .map_err(internal_error)?;
    Ok(Json(json!({"ok":true,"enabled":false})))
}
#[derive(Deserialize)]
struct HsCodeBatchQueryInput {
    text: String,
}

async fn hs_code_batch_query(
    State(state): State<AppState>,
    Extension(account): Extension<String>,
    Json(input): Json<HsCodeBatchQueryInput>,
) -> ApiResult<Json<Value>> {
    if !state.online {
        return Err(offline());
    }
    let inputs = ai::parse_input_lines(&input.text).map_err(bad_request)?;
    let ai_config = state.ai_config.read().await.clone();
    let attributes =
        ai::infer_hs_code_attributes_batch(&ai_config, &state.ai_concurrency, &account, &inputs)
            .await
            .map_err(ai_error)?;
    if attributes.len() != inputs.len() {
        return Err(api_error(
            StatusCode::BAD_GATEWAY,
            "AI 返回的商品数量与输入行数不一致",
        ));
    }

    let client = Arc::new(
        hsciq::HsciqClient::new(&state.config.hsciq_rpc_url, &state.config.hsciq_api_key)
            .map_err(|error| api_error(StatusCode::BAD_GATEWAY, error.to_string()))?,
    );
    let semaphore = Arc::new(Semaphore::new(4));
    let mut jobs = JoinSet::new();
    for (index, (input_line, item_attributes)) in inputs
        .iter()
        .cloned()
        .zip(attributes.into_iter())
        .enumerate()
    {
        let client = client.clone();
        let semaphore = semaphore.clone();
        jobs.spawn(async move {
            let _permit = semaphore.acquire_owned().await.ok();
            (
                index,
                process_hs_batch_item(client, input_line, item_attributes, index).await,
            )
        });
    }

    let mut results: Vec<Option<Value>> = (0..inputs.len()).map(|_| None).collect();
    while let Some(result) = jobs.join_next().await {
        let (index, item) = result.map_err(internal_error)?;
        results[index] = Some(item);
    }
    let items = results
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            item.unwrap_or_else(|| {
                json!({
                    "line_number": index + 1,
                    "verified": false,
                    "qualified_for_common_goods": false,
                    "error": "批量任务未返回结果",
                })
            })
        })
        .collect::<Vec<_>>();
    let verified_count = items
        .iter()
        .filter(|item| item.get("verified").and_then(Value::as_bool) == Some(true))
        .count();
    let qualified_count = items
        .iter()
        .filter(|item| {
            item.get("qualified_for_common_goods")
                .and_then(Value::as_bool)
                == Some(true)
        })
        .count();
    let all_verified = verified_count == items.len();
    Ok(Json(json!({
        "items": items,
        "total": inputs.len(),
        "verified_count": verified_count,
        "qualified_count": qualified_count,
        "failed_count": inputs.len().saturating_sub(verified_count),
        "all_verified": all_verified,
        "copy_text": hs_batch_copy_text(&items, all_verified),
    })))
}

async fn mercado_analyze(
    State(state): State<AppState>,
    Extension(account): Extension<String>,
    Json(input): Json<mercado::MercadoAnalyzeInput>,
) -> ApiResult<Json<Value>> {
    let mut ai_config = state.ai_config.read().await.clone();
    if !state.online {
        ai_config.api_key.clear();
    }
    let result = mercado::analyze(
        &state.config,
        &ai_config,
        &state.ai_concurrency,
        &account,
        input,
    )
    .await
    .map_err(|error| {
        if ai::is_concurrency_error(&error) {
            ai_error(error)
        } else {
            bad_request(error)
        }
    })?;
    Ok(Json(serde_json::to_value(result).map_err(internal_error)?))
}

async fn mlm_watch_analyze(
    State(state): State<AppState>,
    Extension(account): Extension<String>,
    mut multipart: Multipart,
) -> ApiResult<(StatusCode, Json<Value>)> {
    if !state.online {
        return Err(offline());
    }
    let mut screenshots = Vec::new();
    let mut sequence = 0usize;
    while let Some(field) = multipart.next_field().await.map_err(internal_error)? {
        let field_name = field.name().unwrap_or_default().to_string();
        if field_name == "links" {
            return Err(api_error(
                StatusCode::BAD_REQUEST,
                "MLM 盯盘已取消链接输入，请上传截图或直接粘贴截图",
            ));
        }
        if field_name != "screenshots" && field_name != "files" && field_name != "file" {
            continue;
        }
        let filename = field.file_name().unwrap_or("screenshot.png").to_string();
        let mime_type = field.content_type().unwrap_or("image/png").to_string();
        let bytes = field.bytes().await.map_err(internal_error)?.to_vec();
        sequence += 1;
        screenshots.push(mlm_watch::MlmWatchScreenshot {
            filename,
            mime_type,
            bytes,
            sequence,
        });
    }
    mlm_watch::validate_screenshots(&screenshots).map_err(bad_request)?;
    let task = state
        .mlm_watch_tasks
        .submit(
            state.config.clone(),
            state.ai_config.clone(),
            state.ai_concurrency.clone(),
            account,
            screenshots,
        )
        .await
        .map_err(|error| match error {
            mlm_watch::MlmWatchTaskSubmitError::QueueFull => api_error(
                StatusCode::TOO_MANY_REQUESTS,
                "美客多盯盘后台任务较多，请稍后再提交",
            ),
        })?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({"ok": true, "task": task})),
    ))
}

async fn mlm_watch_tasks(
    State(state): State<AppState>,
    Extension(account): Extension<String>,
) -> ApiResult<Json<Value>> {
    let tasks = state.mlm_watch_tasks.list(&account).await;
    Ok(Json(json!({"tasks": tasks})))
}

async fn mlm_watch_task(
    State(state): State<AppState>,
    Extension(account): Extension<String>,
    Path(task_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let task = state
        .mlm_watch_tasks
        .get(&account, &task_id)
        .await
        .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "任务不存在或无权访问"))?;
    Ok(Json(json!({"task": task})))
}

async fn process_hs_batch_item(
    client: Arc<hsciq::HsciqClient>,
    input: ai::HsCodeInputLine,
    attributes: ai::HsCodeAttributes,
    line_number: usize,
) -> Value {
    let risk_context = format!(
        "原始主品名：{}；颜色：{}；{}",
        input.product_name_cn, input.color, attributes.other_info
    );
    let mut analysis = hsciq::analyze_product(
        &attributes.declaration_name_cn,
        &attributes.product_name_en,
        &attributes.material,
        &attributes.purpose,
        &attributes.search_keyword,
        &risk_context,
    );
    analysis.attribute_source = "AI 推断 + 规则风控".into();
    let mut object = serde_json::Map::new();
    object.insert("line_number".into(), json!(line_number + 1));
    object.insert("raw_input".into(), json!(input.raw_input));
    object.insert("sku".into(), json!(attributes.sku));
    object.insert("color".into(), json!(attributes.color));
    object.insert(
        "attributes".into(),
        serde_json::to_value(&attributes).unwrap_or(Value::Null),
    );
    object.insert(
        "analysis".into(),
        serde_json::to_value(analysis).unwrap_or(Value::Null),
    );
    object.insert("query_keyword".into(), json!(attributes.search_keyword));
    object.insert("candidates".into(), json!([]));
    object.insert("instances".into(), json!([]));
    object.insert("detail".into(), Value::Null);
    object.insert("declaration".into(), Value::Null);
    object.insert("verified".into(), json!(false));
    object.insert("qualified_for_common_goods".into(), json!(false));
    object.insert("error".into(), Value::Null);

    let search_result = tokio::try_join!(
        client.search_code(&attributes.search_keyword),
        client.search_instance(&attributes.search_keyword),
    );
    let (code_result, instance_result) = match search_result {
        Ok(result) => result,
        Err(error) => {
            object.insert("error".into(), json!(error.to_string()));
            return Value::Object(object);
        }
    };
    let candidates = hsciq::normalize_codes(&code_result);
    let instances = hsciq::normalize_instances(&instance_result);
    object.insert("candidates".into(), json!(candidates));
    object.insert("instances".into(), json!(instances));
    let hint = attributes.hs_code_candidate.trim();
    let ai_code_selected = is_valid_hs_code(hint);
    let selected_code = if ai_code_selected {
        Some(hint.to_string())
    } else {
        candidates.first().map(|candidate| candidate.code.clone())
    };
    let Some(selected_code) = selected_code else {
        object.insert(
            "error".into(),
            json!("HSCIQ 未返回匹配的中国 HS Code，AI 也未提供可核验候选"),
        );
        return Value::Object(object);
    };
    object.insert(
        "selected_code_source".into(),
        json!(if ai_code_selected {
            "AI 候选 + HSCIQ 详情核验"
        } else {
            "HSCIQ 搜索首选 + 详情核验"
        }),
    );

    let raw_detail = match client.get_code_detail(&selected_code).await {
        Ok(value) => value,
        Err(error) => {
            object.insert("error".into(), json!(error.to_string()));
            return Value::Object(object);
        }
    };
    let detail = hsciq::normalize_detail(&raw_detail, &selected_code);
    let declaration = declaration_card_with_name(
        &attributes.declaration_name_cn,
        &attributes.product_name_en,
        &attributes.material,
        &attributes.material_cn,
        &attributes.purpose,
        &detail,
    );
    object.insert("detail".into(), json!(detail));
    object.insert("declaration".into(), declaration);
    object.insert("verified".into(), json!(true));
    object.insert(
        "qualified_for_common_goods".into(),
        json!(detail.qualified_for_common_goods),
    );
    Value::Object(object)
}

fn declaration_card_with_name(
    declaration_name_cn: &str,
    product_name_en: &str,
    material: &str,
    material_cn: &str,
    purpose: &str,
    detail: &hsciq::CodeDetail,
) -> Value {
    let mut declaration = declaration_card(
        declaration_name_cn,
        product_name_en,
        material,
        purpose,
        detail,
    );
    if let Some(object) = declaration.as_object_mut() {
        object.insert(
            "declaration_name_cn".into(),
            json!(declaration_name_cn.trim()),
        );
        object.insert("material_cn".into(), json!(material_cn.trim()));
    }
    declaration
}

fn hs_batch_copy_text(items: &[Value], all_verified: bool) -> String {
    let blocks = items
        .iter()
        .map(|item| {
            let attributes = item.get("attributes").unwrap_or(&Value::Null);
            let declaration = item
                .get("declaration")
                .filter(|value| !value.is_null())
                .unwrap_or(attributes);
            let text = |value: &Value, key: &str, fallback: &str| {
                value
                    .get(key)
                    .and_then(Value::as_str)
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or(fallback)
                    .to_string()
            };
            let mut block = format!(
                "SKU: {}\n主产品关键词: {}\n申报中文品名: {}\nEnglish Product Name: {}\nHS Code: {}\nUse: {}\nMaterial / 材质: {} / {}",
                text(attributes, "sku", "—"),
                text(attributes, "main_product_keyword_cn", "未生成"),
                text(declaration, "declaration_name_cn", "未生成"),
                text(declaration, "declaration_name_en", "未生成"),
                text(declaration, "hs_code", "未核验"),
                text(declaration, "purpose", "未生成"),
                text(declaration, "material_cn", "未知"),
                text(declaration, "material", "Unknown"),
            );
            if let Some(error) = item.get("error").and_then(Value::as_str) {
                block.push_str(&format!("\n处理状态: {error}"));
            }
            block
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let note = if all_verified {
        "注：以上海关编码均已通过 HSCIQ 接口详情校验。"
    } else {
        "注：部分商品未完成 HSCIQ 详情校验，请人工复核后再使用。"
    };
    format!("{blocks}\n\n---\n{note}")
}

fn is_valid_hs_code(value: &str) -> bool {
    value.len() == 10 && value.chars().all(|character| character.is_ascii_digit())
}

#[derive(Deserialize)]
struct HsCodeDetailInput {
    code: String,
    product_name_cn: String,
    #[serde(default)]
    product_name_en: String,
    material: String,
    purpose: String,
    #[serde(default)]
    search_keyword: String,
    #[serde(default)]
    other_info: String,
}

async fn hs_code_detail(
    State(state): State<AppState>,
    Json(input): Json<HsCodeDetailInput>,
) -> ApiResult<Json<Value>> {
    if !state.online {
        return Err(offline());
    }
    let code = input.code.trim();
    if code.len() != 10 || !code.chars().all(|character| character.is_ascii_digit()) {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "中国海关编码必须是 10 位数字",
        ));
    }
    let product_name_cn = input.product_name_cn.trim();
    if product_name_cn.is_empty() {
        return Err(api_error(StatusCode::BAD_REQUEST, "申报中文品名不能为空"));
    }
    let purpose = input.purpose.trim();
    if purpose.is_empty() {
        return Err(api_error(StatusCode::BAD_REQUEST, "核心用途不能为空"));
    }
    let material = hsciq::validate_material(&input.material).map_err(bad_request)?;
    let keyword = if input.search_keyword.trim().is_empty() {
        product_name_cn.to_string()
    } else {
        input.search_keyword.trim().to_string()
    };
    let analysis = hsciq::analyze_product(
        product_name_cn,
        &input.product_name_en,
        &material,
        purpose,
        &keyword,
        &input.other_info,
    );
    let client = hsciq::HsciqClient::new(&state.config.hsciq_rpc_url, &state.config.hsciq_api_key)
        .map_err(internal_error)?;
    let raw_detail = client
        .get_code_detail(code)
        .await
        .map_err(|error| api_error(StatusCode::BAD_GATEWAY, error.to_string()))?;
    let detail = hsciq::normalize_detail(&raw_detail, code);
    let declaration = declaration_card(
        product_name_cn,
        &input.product_name_en,
        &material,
        purpose,
        &detail,
    );
    Ok(Json(json!({
        "analysis": analysis,
        "detail": detail,
        "declaration": declaration,
        "verified": true,
        "qualified_for_common_goods": declaration["qualified_for_common_goods"],
    })))
}

fn declaration_card(
    product_name_cn: &str,
    product_name_en: &str,
    material: &str,
    purpose: &str,
    detail: &hsciq::CodeDetail,
) -> Value {
    let material_cn = ai::material_name_cn(material);
    let declaration_name_cn = if product_name_cn.contains('制') || material_cn == "未知" {
        product_name_cn.to_string()
    } else {
        format!("{material_cn}制{product_name_cn}")
    };
    let declaration_name_en = if product_name_en.trim().is_empty() {
        product_name_cn.to_string()
    } else {
        product_name_en.trim().to_string()
    };
    json!({
        "declaration_name_cn": declaration_name_cn,
        "declaration_name_en": declaration_name_en,
        "hs_code": detail.code,
        "purpose": purpose,
        "material": material,
        "material_cn": material_cn,
        "regulatory": detail.regulatory_status,
        "inspection": detail.inspection_status,
        "qualified_for_common_goods": detail.qualified_for_common_goods,
    })
}
#[derive(Deserialize)]
struct ModelSettingsInput {
    model_url: String,
    model_name: String,
    #[serde(default)]
    api_key: Option<String>,
}

#[derive(Deserialize)]
struct ModelListInput {
    #[serde(default)]
    model_url: String,
    #[serde(default)]
    api_key: Option<String>,
}

async fn save_model_settings(
    State(state): State<AppState>,
    Json(input): Json<ModelSettingsInput>,
) -> ApiResult<Json<Value>> {
    let mut model = state.ai_config.write().await;
    let url = input.model_url.trim();
    model_settings::validate_model_url(url).map_err(bad_request)?;
    if !url.starts_with("https://") || input.model_name.trim().is_empty() {
        return Err(bad_request("请填写 HTTPS 地址和模型名称"));
    }
    let key = match input.api_key.filter(|k| !k.is_empty()) {
        Some(k) => k,
        None if url == model.model_url => model.api_key.clone(),
        None => String::new(),
    };
    let sealed = model_vault::seal("operations", &key).map_err(internal_error)?;
    sqlx::query("INSERT INTO logistics.model_settings(id,model_url,model_name,api_key) VALUES(true,$1,$2,$3) ON CONFLICT(id) DO UPDATE SET model_url=excluded.model_url,model_name=excluded.model_name,api_key=excluded.api_key").bind(url).bind(&input.model_name).bind(sealed).execute(&state.pool).await.map_err(internal_error)?;
    *model = AiConfig {
        model_url: url.into(),
        model_name: input.model_name,
        api_key: key,
    };
    Ok(Json(json!({"ok":true,"model":status(&model)})))
}

async fn fetch_model_models(
    State(state): State<AppState>,
    Json(input): Json<ModelListInput>,
) -> ApiResult<Json<Value>> {
    if !state.online {
        return Err(offline());
    }
    let current = state.ai_config.read().await.clone();
    let model_url = if input.model_url.trim().is_empty() {
        current.model_url.clone()
    } else {
        input.model_url
    };
    let api_key = input
        .api_key
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| {
            if model_url == current.model_url {
                current.api_key
            } else {
                String::new()
            }
        });
    let model_list = model_settings::fetch_model_list(&model_url, &api_key)
        .await
        .map_err(bad_request)?;
    Ok(Json(
        serde_json::to_value(model_list).map_err(internal_error)?,
    ))
}
fn ai_error(error: anyhow::Error) -> (StatusCode, Json<Value>) {
    let status = if ai::is_concurrency_error(&error) {
        StatusCode::TOO_MANY_REQUESTS
    } else {
        StatusCode::BAD_GATEWAY
    };
    api_error(status, error.to_string())
}

fn api_error(status: StatusCode, message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({"error":message.into()})))
}
fn internal_error(error: impl std::fmt::Display) -> (StatusCode, Json<Value>) {
    tracing::error!(error=%error, "请求处理失败");
    api_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "服务器处理失败，请查看日志",
    )
}
fn bad_request(error: impl std::fmt::Display) -> (StatusCode, Json<Value>) {
    api_error(StatusCode::BAD_REQUEST, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn maps_ai_congestion_to_too_many_requests() {
        let (status, _) = ai_error(anyhow::Error::new(ai::AiConcurrencyError::QueueFull));
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    }
}
