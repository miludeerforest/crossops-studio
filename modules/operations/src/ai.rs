use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, anyhow, bail};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore};

use crate::config::AiConfig;

#[derive(Debug, Error)]
pub enum AiConcurrencyError {
    #[error("AI 并发队列已满，请稍后重试")]
    QueueFull,
    #[error("AI 请求排队超时，请稍后重试")]
    QueueTimeout,
}

#[derive(Clone)]
pub struct AiConcurrency {
    queue: Arc<Semaphore>,
    global: Arc<Semaphore>,
    per_account: Arc<Mutex<HashMap<String, AccountConcurrency>>>,
    per_account_limit: usize,
    wait_timeout: Duration,
}

#[derive(Clone)]
struct AccountConcurrency {
    admission: Arc<Semaphore>,
    active: Arc<Semaphore>,
}

pub struct AiPermit {
    _queue: OwnedSemaphorePermit,
    _global: OwnedSemaphorePermit,
    _account_admission: OwnedSemaphorePermit,
    _account: OwnedSemaphorePermit,
}

impl AiConcurrency {
    pub fn new(
        max_concurrency: usize,
        queue_capacity: usize,
        per_account_concurrency: usize,
        queue_timeout_seconds: u64,
    ) -> Self {
        Self {
            queue: Arc::new(Semaphore::new(queue_capacity.max(1))),
            global: Arc::new(Semaphore::new(max_concurrency.max(1))),
            per_account: Arc::new(Mutex::new(HashMap::new())),
            per_account_limit: per_account_concurrency.max(1),
            wait_timeout: Duration::from_secs(queue_timeout_seconds.max(1)),
        }
    }

    pub async fn acquire(&self, account: &str) -> Result<AiPermit, AiConcurrencyError> {
        let deadline = Instant::now() + self.wait_timeout;
        let account_key = if account.trim().is_empty() {
            "system".to_string()
        } else {
            account.trim().to_string()
        };
        let account_gate = {
            let mut semaphores = self.per_account.lock().await;
            semaphores
                .entry(account_key)
                .or_insert_with(|| AccountConcurrency {
                    admission: Arc::new(Semaphore::new(self.per_account_limit.saturating_add(1))),
                    active: Arc::new(Semaphore::new(self.per_account_limit)),
                })
                .clone()
        };
        let account_admission = account_gate
            .admission
            .try_acquire_owned()
            .map_err(|_| AiConcurrencyError::QueueFull)?;
        let queue_permit = self
            .queue
            .clone()
            .try_acquire_owned()
            .map_err(|_| AiConcurrencyError::QueueFull)?;
        let account_permit = acquire_until(account_gate.active, deadline).await?;
        let global_permit = acquire_until(self.global.clone(), deadline).await?;
        Ok(AiPermit {
            _queue: queue_permit,
            _global: global_permit,
            _account_admission: account_admission,
            _account: account_permit,
        })
    }
}

async fn acquire_until(
    semaphore: Arc<Semaphore>,
    deadline: Instant,
) -> Result<OwnedSemaphorePermit, AiConcurrencyError> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(AiConcurrencyError::QueueTimeout);
    }
    tokio::time::timeout(remaining, semaphore.acquire_owned())
        .await
        .map_err(|_| AiConcurrencyError::QueueTimeout)?
        .map_err(|_| AiConcurrencyError::QueueTimeout)
}

pub fn is_concurrency_error(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| cause.downcast_ref::<AiConcurrencyError>().is_some())
}

#[derive(Debug, Clone, Serialize)]
pub struct HsCodeInputLine {
    pub sku: String,
    pub product_name_cn: String,
    pub color: String,
    pub raw_input: String,
}

pub fn parse_input_lines(text: &str) -> anyhow::Result<Vec<HsCodeInputLine>> {
    let mut items = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty()
            || line
                .chars()
                .all(|character| matches!(character, '-' | '_' | '=' | ' '))
        {
            continue;
        }
        if line.chars().count() > 300 {
            bail!("单行商品信息不能超过 300 个字符");
        }
        items.push(parse_input_line(line));
    }
    if items.is_empty() {
        bail!("请至少输入一行商品主品名");
    }
    if items.len() > 50 {
        bail!("单次最多批量查询 50 个商品");
    }
    Ok(items)
}

fn parse_input_line(line: &str) -> HsCodeInputLine {
    let sku_separator = line.char_indices().find_map(|(index, character)| {
        if character != '-' {
            return None;
        }
        let suffix = line[index + character.len_utf8()..].trim_start();
        let first = suffix.chars().next()?;
        if !first.is_ascii_alphanumeric() {
            Some(index)
        } else {
            None
        }
    });
    let (sku, product_part) = sku_separator
        .filter(|index| *index > 0)
        .map(|index| {
            (
                line[..index].trim().to_string(),
                line[index + 1..].trim().to_string(),
            )
        })
        .unwrap_or_else(|| (String::new(), line.to_string()));
    let (product_name_cn, color) = split_color(&product_part);
    HsCodeInputLine {
        sku,
        product_name_cn,
        color,
        raw_input: line.to_string(),
    }
}

fn split_color(value: &str) -> (String, String) {
    let Some(index) = value.rfind('-') else {
        return (value.trim().to_string(), String::new());
    };
    let color = value[index + 1..].trim();
    if is_color(color) {
        (value[..index].trim().to_string(), color.to_string())
    } else {
        (value.trim().to_string(), String::new())
    }
}

fn is_color(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "黑色"
            | "白色"
            | "粉色"
            | "红色"
            | "蓝色"
            | "黄色"
            | "绿色"
            | "橙色"
            | "紫色"
            | "灰色"
            | "金色"
            | "银色"
            | "棕色"
            | "咖色"
            | "米色"
            | "彩色"
            | "black"
            | "white"
            | "pink"
            | "red"
            | "blue"
            | "yellow"
            | "green"
            | "orange"
            | "purple"
            | "gray"
            | "grey"
    )
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HsCodeAttributes {
    #[serde(default)]
    pub sku: String,
    #[serde(default)]
    pub product_name_cn: String,
    #[serde(
        default,
        alias = "core_product_keyword_cn",
        alias = "core_product_keyword",
        alias = "main_keyword"
    )]
    pub main_product_keyword_cn: String,
    #[serde(default)]
    pub declaration_name_cn: String,
    #[serde(default)]
    pub color: String,
    #[serde(default, alias = "hs_code")]
    pub hs_code_candidate: String,
    #[serde(default)]
    pub product_name_en: String,
    #[serde(default)]
    pub material: String,
    #[serde(default)]
    pub material_cn: String,
    #[serde(default)]
    pub purpose: String,
    #[serde(default)]
    pub search_keyword: String,
    #[serde(default)]
    pub other_info: String,
    #[serde(default)]
    pub confidence: String,
}

pub async fn infer_hs_code_attributes_batch(
    config: &AiConfig,
    concurrency: &AiConcurrency,
    account: &str,
    inputs: &[HsCodeInputLine],
) -> anyhow::Result<Vec<HsCodeAttributes>> {
    if inputs.is_empty() {
        bail!("没有可供 AI 提取的商品主品名");
    }
    if config.model_url.trim().is_empty() {
        bail!("大模型地址未配置，请检查 model_url 或 MODEL_URL");
    }
    if config.api_key.trim().is_empty() {
        bail!("大模型 API Key 未配置，请检查 api_key 或 API_KEY");
    }

    let input_json = inputs
        .iter()
        .map(|item| {
            json!({
                "sku": item.sku,
                "product_name_cn": item.product_name_cn,
                "color": item.color,
            })
        })
        .collect::<Vec<_>>();
    let prompt = format!(
        "请为下面每个商品提取 HS Code 查询和规范化报关所需属性。只能根据主品名和颜色生成候选信息，不要把不确定事实伪装成确定事实；材质、用途、工艺和监管属性仍必须按实物复核。\n\n核心规则：1）先从复杂主品名中只提取一个最能代表实体商品的中文核心关键词（优先使用名词，建议 2-8 个汉字），写入 main_product_keyword_cn。只允许一个词或短语，不能包含颜色、型号、品牌、数量、营销词、用途场景、包装词、多个候选或完整句子；例如“欧码款割草机打草头”只提取“打草头”，“迷你文具套装”只提取“文具套装”。2）HSCIQ 查询只能使用这个核心关键词，search_keyword 必须与 main_product_keyword_cn 完全相同，绝不能把完整原始品名提交给 HSCIQ。3）product_name_en 只翻译核心产品，保持简洁；declaration_name_cn 也应围绕核心产品生成简洁、真实的中文申报品名。4）预测材质必须同时返回中文和英文对照名；material_cn 为中文材质名，material 为单个英文材质单词，二者必须表达同一种材质；无法判断时分别填“未知”和 Unknown。\n\n输入商品：{}\n\n只输出一个 JSON 对象，不要 Markdown，不要解释文字，格式必须是 {{\"items\":[...]}}。items 必须与输入顺序一致，每项必须包含：sku、product_name_cn（原始中文品名）、main_product_keyword_cn（唯一核心产品关键词）、declaration_name_cn（围绕核心关键词的简洁中文申报品名）、color、hs_code_candidate（如果能根据核心产品提出候选则填写 10 位中国 HS Code，否则留空）、product_name_en（核心产品的简洁英文品名）、material_cn（预测材质中文名）、material（与 material_cn 对应的单个英文主材质单词）、purpose（英文用途，例如 Learning、Fastening、Fitness、Lighting、Measuring、Home）、search_keyword（必须与 main_product_keyword_cn 完全相同，供 HSCIQ 查询）、other_info（仅填写需要人工核实的事项）、confidence（low、medium 或 high）。不要根据颜色生成新的商品类别，也不要为了规避监管改写真实品名。",
        serde_json::to_string(&input_json)?
    );
    let endpoint = chat_completions_endpoint(&config.model_url);
    let _permit = concurrency.acquire(account).await?;
    let response = Client::builder()
        .timeout(Duration::from_secs(90))
        .build()?
        .post(endpoint)
        .bearer_auth(config.api_key.trim())
        .json(&json!({
            "model": config.model_name,
            "temperature": 0.1,
            "max_tokens": (inputs.len() * 520).clamp(2400, 12000),
            "messages": [
                {
                    "role": "system",
                    "content": "你是中国海关 HS Code 查询辅助 AI。你负责提取候选商品属性，不替代海关归类，不编造材质，不通过改名规避监管。"
                },
                {"role": "user", "content": prompt}
            ]
        }))
        .send()
        .await
        .context("请求 HS Code 属性提取 AI 失败")?;
    let status = response.status();
    let body_text = response.text().await.context("读取 HS Code AI 响应失败")?;
    if !status.is_success() {
        bail!(
            "HS Code 属性提取 AI HTTP {status}: {}",
            truncate(&body_text, 500)
        );
    }

    let body: Value = serde_json::from_str(&body_text)
        .with_context(|| format!("解析 HS Code AI 响应失败: {}", truncate(&body_text, 500)))?;
    if body
        .pointer("/choices/0/finish_reason")
        .and_then(Value::as_str)
        == Some("length")
    {
        bail!("HS Code 属性提取 AI 输出达到长度上限");
    }
    let message = body
        .pointer("/choices/0/message")
        .context("HS Code AI 响应缺少消息")?;
    let content = message
        .get("content")
        .and_then(content_text)
        .filter(|text| !text.trim().is_empty())
        .or_else(|| message.get("reasoning_content").and_then(content_text))
        .filter(|text| !text.trim().is_empty())
        .context("HS Code AI 响应缺少属性内容")?;
    let payload = parse_json_value(&content)?;
    let values = payload
        .get("items")
        .and_then(Value::as_array)
        .or_else(|| payload.as_array())
        .context("HS Code AI 返回结果缺少 items 数组")?;
    if values.is_empty() {
        bail!("HS Code AI 没有返回商品属性");
    }

    let parsed = values
        .iter()
        .map(|value| serde_json::from_value::<HsCodeAttributes>(value.clone()))
        .collect::<Result<Vec<_>, _>>()
        .context("HS Code AI 返回的商品属性格式错误")?;
    if parsed.len() != inputs.len() {
        bail!(
            "HS Code AI 返回 {} 条商品属性，但输入有 {} 条",
            parsed.len(),
            inputs.len()
        );
    }
    Ok(align_attributes(inputs, parsed))
}

fn align_attributes(
    inputs: &[HsCodeInputLine],
    parsed: Vec<HsCodeAttributes>,
) -> Vec<HsCodeAttributes> {
    let mut used = vec![false; parsed.len()];
    inputs
        .iter()
        .enumerate()
        .map(|(index, input)| {
            let available = parsed
                .iter()
                .enumerate()
                .filter(|(i, _)| !used[*i])
                .collect::<Vec<_>>();
            let mut candidates = available
                .iter()
                .copied()
                .filter(|(_, item)| {
                    !input.sku.trim().is_empty()
                        && item.sku.trim().eq_ignore_ascii_case(input.sku.trim())
                })
                .collect::<Vec<_>>();
            if candidates.is_empty() {
                candidates = available
                    .iter()
                    .copied()
                    .filter(|(_, item)| {
                        (input.sku.trim().is_empty() || item.sku.trim().is_empty())
                            && item
                                .product_name_cn
                                .trim()
                                .eq_ignore_ascii_case(input.product_name_cn.trim())
                    })
                    .collect();
            }
            if candidates.len() > 1 {
                candidates.retain(|(_, item)| {
                    item.product_name_cn
                        .trim()
                        .eq_ignore_ascii_case(input.product_name_cn.trim())
                        && item.color.trim().eq_ignore_ascii_case(input.color.trim())
                });
            }
            let candidate_index = if candidates.len() == 1 {
                Some(candidates[0].0)
            } else if candidates.is_empty() {
                parsed
                    .get(index)
                    .filter(|item| {
                        !used[index]
                            && item.sku.trim().is_empty()
                            && item.product_name_cn.trim().is_empty()
                    })
                    .map(|_| index)
            } else {
                None
            };
            let mut attributes = if let Some(i) = candidate_index {
                used[i] = true;
                parsed[i].clone()
            } else {
                HsCodeAttributes {
                    other_info:
                        "模型结果无法唯一匹配此商品，未采用其候选属性；请重新查询或人工核实".into(),
                    confidence: "low".into(),
                    ..Default::default()
                }
            };
            normalize_attributes(&mut attributes, input);
            attributes
        })
        .collect()
}

fn chat_completions_endpoint(model_url: &str) -> String {
    let base = model_url.trim_end_matches('/');
    if base.ends_with("/chat/completions") {
        base.to_string()
    } else {
        format!("{base}/chat/completions")
    }
}

fn content_text(value: &Value) -> Option<String> {
    match value {
        Value::String(value) => Some(value.clone()),
        Value::Array(values) => {
            let text = values
                .iter()
                .filter_map(|value| value.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("");
            (!text.is_empty()).then_some(text)
        }
        _ => None,
    }
}

fn parse_json_value(content: &str) -> anyhow::Result<Value> {
    let trimmed = content.trim();
    if let Ok(value) = serde_json::from_str(trimmed) {
        return Ok(value);
    }
    let without_fence = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```JSON"))
        .or_else(|| trimmed.strip_prefix("```"))
        .unwrap_or(trimmed)
        .strip_suffix("```")
        .unwrap_or(trimmed)
        .trim();
    if let Ok(value) = serde_json::from_str(without_fence) {
        return Ok(value);
    }
    let object_start = without_fence.find('{');
    let array_start = without_fence.find('[');
    let (start, end) = match (object_start, array_start) {
        (Some(start), Some(array_start)) if array_start < start => {
            (array_start, without_fence.rfind(']'))
        }
        (Some(start), _) => (start, without_fence.rfind('}')),
        (None, Some(start)) => (start, without_fence.rfind(']')),
        (None, None) => (0, None),
    };
    let end = end.ok_or_else(|| anyhow!("AI 输出中未找到完整 JSON"))?;
    serde_json::from_str(&without_fence[start..=end]).context("AI 输出的 JSON 无法解析")
}

fn normalize_attributes(attributes: &mut HsCodeAttributes, input: &HsCodeInputLine) {
    attributes.sku = input.sku.trim().to_string();
    attributes.product_name_cn = input.product_name_cn.trim().to_string();
    attributes.main_product_keyword_cn = normalize_main_product_keyword(
        &attributes.main_product_keyword_cn,
        &attributes.search_keyword,
        &attributes.declaration_name_cn,
        &input.product_name_cn,
    );
    attributes.search_keyword = attributes.main_product_keyword_cn.clone();
    attributes.declaration_name_cn = truncate_nonempty(
        &attributes.declaration_name_cn,
        &attributes.main_product_keyword_cn,
        80,
    );
    attributes.color = input.color.trim().to_string();
    attributes.product_name_en =
        truncate_nonempty(&attributes.product_name_en, "Unknown Product", 120);
    let material_from_english = normalize_material(&attributes.material);
    let material_from_chinese = normalize_material(&attributes.material_cn);
    attributes.material = if material_from_english == "Unknown" {
        material_from_chinese
    } else {
        material_from_english
    };
    attributes.material_cn = normalize_material_cn(&attributes.material_cn, &attributes.material);
    attributes.purpose = truncate_nonempty(&attributes.purpose, "General", 80);
    attributes.other_info = truncate_nonempty(
        &attributes.other_info,
        "仅根据主品名由 AI 推断，材质、用途和工艺需按实物核实。",
        500,
    );
    attributes.confidence = match attributes.confidence.trim().to_ascii_lowercase().as_str() {
        "high" => "high".into(),
        "medium" => "medium".into(),
        _ => "low".into(),
    };
}

fn normalize_material(value: &str) -> String {
    let trimmed = value.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("polyester") || trimmed.contains("聚酯") {
        return "Polyester".into();
    }
    if lower.contains("plastic") || lower.contains("plastics") || trimmed.contains("塑料") {
        return "Plastic".into();
    }
    if lower.contains("steel")
        || lower.contains("metal")
        || lower.contains("aluminum")
        || lower.contains("aluminium")
        || lower.contains("iron")
        || lower.contains("alloy")
        || trimmed.contains('钢')
        || trimmed.contains('铝')
        || trimmed.contains("金属")
    {
        return "Metal".into();
    }
    if lower.contains("cotton") || trimmed.contains('棉') {
        return "Cotton".into();
    }
    if lower.contains("nylon") || trimmed.contains("尼龙") {
        return "Nylon".into();
    }
    if lower.contains("rubber") || trimmed.contains("橡胶") {
        return "Rubber".into();
    }
    if lower.contains("glass") || trimmed.contains("玻璃") {
        return "Glass".into();
    }
    if lower.contains("wood") || trimmed.contains('木') {
        return "Wood".into();
    }
    if lower.contains("silicone") || trimmed.contains("硅胶") {
        return "Silicone".into();
    }
    if lower.contains("paper") || trimmed.contains('纸') {
        return "Paper".into();
    }
    if lower.contains("ceramic") || trimmed.contains("陶瓷") {
        return "Ceramic".into();
    }
    if lower.contains("leather") || trimmed.contains("皮革") {
        return "Leather".into();
    }
    if lower.contains("bamboo") || trimmed.contains('竹') {
        return "Bamboo".into();
    }
    trimmed
        .split(|character: char| !character.is_ascii_alphabetic())
        .find(|part| !part.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| "Unknown".into())
}

pub fn material_name_cn(material: &str) -> String {
    match material.to_ascii_lowercase().as_str() {
        "polyester" => "聚酯纤维",
        "plastic" => "塑料",
        "metal" => "金属",
        "wood" => "木制",
        "glass" => "玻璃",
        "cotton" => "棉",
        "nylon" => "尼龙",
        "silicone" => "硅胶",
        "rubber" => "橡胶",
        "paper" => "纸",
        "ceramic" => "陶瓷",
        "leather" => "皮革",
        "bamboo" => "竹制",
        _ => "未知",
    }
    .into()
}

fn normalize_main_product_keyword(
    primary: &str,
    legacy: &str,
    declaration_name: &str,
    input_name: &str,
) -> String {
    [primary, legacy, declaration_name, input_name]
        .into_iter()
        .filter_map(clean_product_keyword)
        .next()
        .unwrap_or_else(|| "商品".into())
}

fn clean_product_keyword(value: &str) -> Option<String> {
    let candidate = value.trim().trim_matches(|character: char| {
        matches!(
            character,
            '"' | '\'' | ',' | '，' | '、' | '/' | '／' | '|' | ';' | '；' | '。'
        )
    });
    let candidate = candidate
        .strip_prefix("核心产品关键词")
        .or_else(|| candidate.strip_prefix("主产品关键词"))
        .unwrap_or(candidate)
        .trim_start_matches([':', '：'])
        .trim();
    let candidate = candidate
        .split(|character: char| {
            matches!(
                character,
                ',' | '，' | '、' | '/' | '／' | '|' | ';' | '；' | '。' | ':' | '：'
            )
        })
        .map(str::trim)
        .find(|value| !value.is_empty())?;
    if candidate.is_empty() || !candidate.chars().any(is_chinese) {
        return None;
    }
    Some(candidate.chars().take(12).collect())
}

fn is_chinese(character: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&character)
}

fn normalize_material_cn(value: &str, english: &str) -> String {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    let known_chinese = [
        ("聚酯", "聚酯纤维"),
        ("塑料", "塑料"),
        ("树脂", "塑料"),
        ("不锈钢", "金属"),
        ("金属", "金属"),
        ("钢", "金属"),
        ("铝", "金属"),
        ("木", "木制"),
        ("竹", "竹制"),
        ("玻璃", "玻璃"),
        ("棉", "棉"),
        ("尼龙", "尼龙"),
        ("橡胶", "橡胶"),
        ("硅胶", "硅胶"),
        ("纸", "纸"),
        ("陶瓷", "陶瓷"),
        ("皮革", "皮革"),
    ];
    if let Some((_, normalized)) = known_chinese
        .iter()
        .find(|(pattern, _)| value.contains(pattern))
    {
        return (*normalized).into();
    }
    if !value.is_empty() && !matches!(lower.as_str(), "unknown" | "n/a" | "无法判断" | "未知")
    {
        if value.is_ascii()
            && value
                .chars()
                .any(|character| character.is_ascii_alphabetic())
        {
            return material_name_cn(english);
        }
        return value.chars().take(30).collect();
    }
    material_name_cn(english)
}

fn truncate_nonempty(value: &str, fallback: &str, max_chars: usize) -> String {
    let value = value.trim();
    if value.is_empty() {
        fallback.chars().take(max_chars).collect()
    } else {
        value.chars().take(max_chars).collect()
    }
}

fn truncate(value: &str, max_chars: usize) -> String {
    let mut result = value.chars().take(max_chars).collect::<String>();
    if value.chars().count() > max_chars {
        result.push('…');
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_concurrency(
        max_concurrency: usize,
        queue_capacity: usize,
        per_account_concurrency: usize,
    ) -> AiConcurrency {
        let mut concurrency =
            AiConcurrency::new(max_concurrency, queue_capacity, per_account_concurrency, 1);
        concurrency.wait_timeout = Duration::from_millis(25);
        concurrency
    }

    #[tokio::test]
    async fn limits_concurrent_requests_per_account() {
        let concurrency = test_concurrency(2, 4, 1);
        let first = concurrency.acquire("alice").await.unwrap();
        assert!(matches!(
            concurrency.acquire("alice").await,
            Err(AiConcurrencyError::QueueTimeout)
        ));
        drop(first);
        assert!(concurrency.acquire("alice").await.is_ok());
    }

    #[tokio::test]
    async fn caps_waiting_requests_for_one_account() {
        let concurrency = test_concurrency(2, 8, 1);
        let first = concurrency.acquire("alice").await.unwrap();
        let waiting = {
            let concurrency = concurrency.clone();
            tokio::spawn(async move { concurrency.acquire("alice").await })
        };
        tokio::time::sleep(Duration::from_millis(5)).await;
        assert!(matches!(
            concurrency.acquire("alice").await,
            Err(AiConcurrencyError::QueueFull)
        ));
        drop(first);
        assert!(waiting.await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn allows_different_accounts_until_global_limit() {
        let concurrency = test_concurrency(1, 2, 1);
        let first = concurrency.acquire("alice").await.unwrap();
        let waiting = {
            let concurrency = concurrency.clone();
            tokio::spawn(async move { concurrency.acquire("bob").await })
        };
        tokio::time::sleep(Duration::from_millis(5)).await;
        assert!(!waiting.is_finished());
        drop(first);
        assert!(waiting.await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn rejects_when_global_queue_is_full() {
        let concurrency = test_concurrency(1, 1, 1);
        let first = concurrency.acquire("alice").await.unwrap();
        assert!(matches!(
            concurrency.acquire("bob").await,
            Err(AiConcurrencyError::QueueFull)
        ));
        drop(first);
    }
    fn input(sku: &str, name: &str) -> HsCodeInputLine {
        HsCodeInputLine {
            sku: sku.into(),
            product_name_cn: name.into(),
            color: "黑色".into(),
            raw_input: format!("{sku}-{name}-黑色"),
        }
    }

    #[test]
    fn parses_sku_with_internal_hyphen_and_trailing_color() {
        let items = parse_input_lines(
            "BGWJ023-迷你文具套装-粉色\nMKD-A171-煤气罐角阀工具扳手-黑色\n电子激光测量水平仪",
        )
        .unwrap();
        assert_eq!(items[0].sku, "BGWJ023");
        assert_eq!(items[0].product_name_cn, "迷你文具套装");
        assert_eq!(items[0].color, "粉色");
        assert_eq!(items[1].sku, "MKD-A171");
        assert_eq!(items[1].product_name_cn, "煤气罐角阀工具扳手");
        assert_eq!(items[1].color, "黑色");
        assert!(items[2].sku.is_empty());
        assert_eq!(items[2].product_name_cn, "电子激光测量水平仪");
    }

    #[test]
    fn parses_fenced_batch_json_and_normalizes_attributes() {
        let content = r#"```json
{"items":[{"sku":"A-1","product_name_cn":"煤气罐角阀工具扳手","declaration_name_cn":"煤气罐角阀扳手","color":"黑色","product_name_en":"Valve Wrench","material":"Stainless Steel","purpose":"Fastening","search_keyword":"角阀扳手","other_info":"请核实是否适用于燃气设备","confidence":"medium"}]}
```"#;
        let payload = parse_json_value(content).unwrap();
        let parsed = payload
            .get("items")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .map(|value| serde_json::from_value::<HsCodeAttributes>(value.clone()).unwrap())
            .collect::<Vec<_>>();
        let attributes = align_attributes(&[input("A-1", "煤气罐角阀工具扳手")], parsed)
            .pop()
            .unwrap();
        assert_eq!(attributes.declaration_name_cn, "煤气罐角阀扳手");
        assert_eq!(attributes.material, "Metal");
        assert_eq!(attributes.confidence, "medium");
    }

    #[test]
    fn matching_prioritizes_sku_over_shared_product_name() {
        let parsed = vec![
            HsCodeAttributes {
                sku: "B".into(),
                product_name_cn: "杯子".into(),
                declaration_name_cn: "B属性".into(),
                ..Default::default()
            },
            HsCodeAttributes {
                sku: "A".into(),
                product_name_cn: "杯子".into(),
                declaration_name_cn: "A属性".into(),
                ..Default::default()
            },
        ];
        let aligned = align_attributes(&[input("A", "杯子"), input("B", "杯子")], parsed);
        assert_eq!(aligned[0].declaration_name_cn, "A属性");
        assert_eq!(aligned[1].declaration_name_cn, "B属性");
        let conflict = align_attributes(
            &[input("A", "杯子")],
            vec![HsCodeAttributes {
                sku: "WRONG".into(),
                product_name_cn: "杯子".into(),
                material: "Metal".into(),
                ..Default::default()
            }],
        );
        assert_eq!(conflict[0].material, "Unknown");
        assert!(conflict[0].other_info.contains("匹配"));
    }

    #[test]
    fn aligns_out_of_order_items_by_sku_and_keeps_input_identity() {
        let parsed = vec![
            HsCodeAttributes {
                sku: "B-2".into(),
                declaration_name_cn: "第二件".into(),
                ..Default::default()
            },
            HsCodeAttributes {
                sku: "A-1".into(),
                declaration_name_cn: "第一件".into(),
                ..Default::default()
            },
        ];
        let attributes =
            align_attributes(&[input("A-1", "原始一"), input("B-2", "原始二")], parsed);
        assert_eq!(attributes[0].sku, "A-1");
        assert_eq!(attributes[0].declaration_name_cn, "第一件");
        assert_eq!(attributes[1].sku, "B-2");
        assert_eq!(attributes[1].declaration_name_cn, "第二件");
    }

    #[test]
    fn appends_chat_completions_only_once() {
        assert_eq!(
            chat_completions_endpoint("https://example.test/v1"),
            "https://example.test/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_endpoint("https://example.test/v1/chat/completions/"),
            "https://example.test/v1/chat/completions"
        );
    }

    #[test]
    fn keeps_one_core_keyword_and_syncs_hsciq_search_keyword() {
        let mut attributes = HsCodeAttributes {
            main_product_keyword_cn: "激光水平仪、测量工具".into(),
            declaration_name_cn: "电子激光测量水平仪".into(),
            material: "Stainless Steel".into(),
            ..Default::default()
        };
        normalize_attributes(
            &mut attributes,
            &input("WJCL042", "新款电子激光测量水平仪测距工具套装"),
        );
        assert_eq!(attributes.main_product_keyword_cn, "激光水平仪");
        assert_eq!(attributes.search_keyword, "激光水平仪");
        assert_eq!(attributes.material, "Metal");
        assert_eq!(attributes.material_cn, "金属");
    }

    #[test]
    fn preserves_a_bilingual_material_prediction() {
        let mut attributes = HsCodeAttributes {
            main_product_keyword_cn: "挖球勺".into(),
            product_name_en: "Ice Cream Scoop".into(),
            material: "Steel".into(),
            material_cn: "不锈钢".into(),
            ..Default::default()
        };
        normalize_attributes(&mut attributes, &input("A-1", "冰淇淋挖球勺"));
        assert_eq!(attributes.material, "Metal");
        assert_eq!(attributes.material_cn, "金属");
    }
}
