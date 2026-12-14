use std::{
    collections::{BTreeMap, HashSet},
    time::Duration,
};

use anyhow::{Context, bail};
use reqwest::Client as HttpClient;
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Clone)]
pub struct HsciqClient {
    http: HttpClient,
    endpoint: String,
    api_key: String,
}

impl HsciqClient {
    pub fn new(endpoint: &str, api_key: &str) -> anyhow::Result<Self> {
        Ok(Self {
            http: HttpClient::builder()
                .timeout(Duration::from_secs(45))
                .build()?,
            endpoint: endpoint.trim().to_string(),
            api_key: api_key.trim().to_string(),
        })
    }

    async fn call_tool(&self, name: &str, arguments: Value) -> anyhow::Result<Value> {
        if self.endpoint.is_empty() {
            bail!("HSCIQ RPC 地址未配置");
        }
        if self.api_key.is_empty() {
            bail!("HSCIQ API Key 未配置");
        }
        let response = self
            .http
            .post(&self.endpoint)
            .header("Accept", "application/json, text/event-stream")
            .header("X-API-Key", &self.api_key)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": name,
                    "arguments": arguments,
                },
            }))
            .send()
            .await
            .with_context(|| format!("HSCIQ {name} 请求失败"))?;
        let status = response.status();
        let body = response.text().await.context("读取 HSCIQ 响应失败")?;
        if !status.is_success() {
            bail!("HSCIQ 返回 HTTP {status}: {}", truncate(&body, 500));
        }
        let envelope = parse_rpc_payload(&body)?;
        extract_tool_payload(envelope)
    }

    pub async fn search_code(&self, keywords: &str) -> anyhow::Result<Value> {
        self.call_tool(
            "search_code",
            json!({
                "keywords": keywords,
                "country": "CN",
                "pageIndex": 1,
                "pageSize": 20,
                "filterFailureCode": true,
            }),
        )
        .await
    }

    pub async fn search_instance(&self, keywords: &str) -> anyhow::Result<Value> {
        self.call_tool(
            "search_instance",
            json!({
                "keywords": keywords,
                "country": "CN",
                "pageIndex": 1,
                "pageSize": 10,
            }),
        )
        .await
    }

    pub async fn get_code_detail(&self, code: &str) -> anyhow::Result<Value> {
        self.call_tool(
            "get_code_detail",
            json!({
                "country": "CN",
                "code": code,
            }),
        )
        .await
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CodeCandidate {
    pub code: String,
    pub name: String,
    pub category_name: String,
    pub unit1: String,
    pub unit2: String,
    pub unit_of_measure: String,
    pub import_rate: String,
    pub export_rate: String,
    pub update_time: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstanceCandidate {
    pub name: String,
    pub count: i64,
    pub category: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReportingItem {
    pub key: String,
    pub value: String,
    pub required: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RegulatoryCode {
    pub code: String,
    pub name: String,
    pub flag: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CodeDetail {
    pub country: String,
    pub code: String,
    pub name: String,
    pub status: String,
    pub update_time: String,
    pub unit1: String,
    pub unit2: String,
    pub unit_of_measure: String,
    pub remark: String,
    pub taxes: BTreeMap<String, String>,
    pub import_rate: String,
    pub vat_rate: String,
    pub export_tax_rebate_rate: String,
    pub regulatory: BTreeMap<String, String>,
    pub inspection: BTreeMap<String, String>,
    pub regulatory_status: String,
    pub inspection_status: String,
    pub reporting: Vec<ReportingItem>,
    pub regulatory_codes: Vec<RegulatoryCode>,
    pub ciqs: Vec<ReportingItem>,
    pub qualified_for_common_goods: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProductAnalysis {
    pub product_name_cn: String,
    pub product_name_en: String,
    pub material: String,
    pub purpose: String,
    pub search_keyword: String,
    pub attribute_source: String,
    pub risk_level: String,
    pub sensitive_matches: Vec<String>,
    pub warnings: Vec<String>,
    pub suggested_name_cn: Option<String>,
    pub suggested_name_en: Option<String>,
}

pub fn validate_material(value: &str) -> anyhow::Result<String> {
    let material = value.trim();
    if material.is_empty() {
        bail!("主要材质不能为空");
    }
    if !material
        .chars()
        .all(|character| character.is_ascii_alphabetic())
    {
        bail!("主要材质必须是单个英文单词，例如 Polyester");
    }
    Ok(material.to_string())
}

pub fn analyze_product(
    product_name_cn: &str,
    product_name_en: &str,
    material: &str,
    purpose: &str,
    search_keyword: &str,
    other_info: &str,
) -> ProductAnalysis {
    let combined = format!(
        "{product_name_cn} {product_name_en} {material} {purpose} {search_keyword} {other_info}"
    )
    .to_lowercase();
    let patterns = [
        ("农药", "农药"),
        ("药浸", "药剂处理"),
        ("杀虫", "杀虫/农药"),
        ("insecticide", "杀虫剂"),
        ("mosquito net", "防蚊网/蚊帐"),
        ("mosquito", "蚊虫相关"),
        ("treated", "可能经过化学处理"),
        ("impregnated", "药剂浸渍"),
        ("endangered wood", "濒危木材"),
        ("rosewood", "受保护木材"),
        ("cites", "濒危物种/许可证"),
        ("特种电气", "特种电气"),
        ("explosion-proof", "防爆电气"),
        ("high voltage", "高压电气"),
        ("lithium", "锂电池"),
        ("battery", "电池"),
    ];
    let mut seen = HashSet::new();
    let sensitive_matches = patterns
        .iter()
        .filter(|(pattern, _)| combined.contains(pattern))
        .filter_map(|(_, label)| seen.insert(*label).then_some((*label).to_string()))
        .collect::<Vec<_>>();
    let mut warnings = Vec::new();
    let (suggested_name_cn, suggested_name_en) = if combined.contains("蚊帐")
        || combined.contains("防蚊")
        || combined.contains("mosquito net")
        || combined.contains("mosquito")
    {
        warnings.push(
            "如实物确为普通床幔/床帘且不含杀虫剂或药剂处理属性，可考虑使用更中性的品名；不得为了规避真实监管虚构品名。".into(),
        );
        (Some("床幔".into()), Some("Bed Canopy".into()))
    } else {
        (None, None)
    };
    if sensitive_matches.is_empty() {
        warnings.push("未命中预设敏感词；仍须以实物、材质、用途及 HSCIQ 详情核验结果为准。".into());
    } else {
        warnings.insert(
            0,
            "已命中潜在涉证或法检风险词，不能仅凭更换品名规避监管，请先核对真实材质、工艺和用途。"
                .into(),
        );
    }
    ProductAnalysis {
        product_name_cn: product_name_cn.trim().to_string(),
        product_name_en: product_name_en.trim().to_string(),
        material: material.trim().to_string(),
        purpose: purpose.trim().to_string(),
        search_keyword: search_keyword.trim().to_string(),
        attribute_source: "规则风控".into(),
        risk_level: if sensitive_matches.is_empty() {
            "clear"
        } else {
            "review"
        }
        .into(),
        sensitive_matches,
        warnings,
        suggested_name_cn,
        suggested_name_en,
    }
}

pub fn normalize_codes(value: &Value) -> Vec<CodeCandidate> {
    extract_items(value)
        .iter()
        .filter_map(|item| {
            let code = text_field(item, &["Code", "code"]);
            if code.is_empty() {
                return None;
            }
            Some(CodeCandidate {
                code,
                name: clean_text(&text_field(item, &["Name", "name"])),
                category_name: clean_text(&text_field(item, &["CategoryName", "categoryName"])),
                unit1: text_field(item, &["Unit1", "unit1"]),
                unit2: text_field(item, &["Unit2", "unit2"]),
                unit_of_measure: text_field(
                    item,
                    &["UnitofMeasure", "UnitOfMeasure", "unitOfMeasure"],
                ),
                import_rate: text_field(item, &["Import", "import"]),
                export_rate: text_field(item, &["Export", "export"]),
                update_time: text_field(item, &["UpdateTime", "updateTime"]),
                status: text_field(item, &["Status", "status"]),
            })
        })
        .collect()
}

pub fn normalize_instances(value: &Value) -> Vec<InstanceCandidate> {
    extract_items(value)
        .iter()
        .filter_map(|item| {
            let name = clean_text(&text_field(
                item,
                &["InstanceNamePlain", "InstanceName", "name"],
            ));
            if name.is_empty() {
                return None;
            }
            Some(InstanceCandidate {
                name,
                count: integer_field(item, &["Count", "count"]),
                category: clean_text(&text_field(
                    item,
                    &[
                        "Index6CodeName",
                        "Index4CodeName",
                        "Index2CodeName",
                        "categoryName",
                    ],
                )),
            })
        })
        .collect()
}

pub fn normalize_detail(value: &Value, fallback_code: &str) -> CodeDetail {
    let code = text_field(value, &["Code", "code"]);
    let code = if code.is_empty() {
        fallback_code.to_string()
    } else {
        code
    };
    let extensions = get_field(value, &["Extensions", "extensions"]);
    let cn = extensions.and_then(|item| get_field(item, &["Cn", "CN", "cn"]));
    let regulatory_value = cn.and_then(|item| get_field(item, &["Regulatory", "regulatory"]));
    let inspection_value =
        cn.and_then(|item| get_field(item, &["Inspect", "Inspection", "inspect", "inspection"]));
    let regulatory = string_map(regulatory_value);
    let inspection = string_map(inspection_value);
    let taxes = string_map(get_field(value, &["Taxes", "taxes"]));
    let reporting = array_field(cn, &["Reporting", "reporting"])
        .into_iter()
        .map(|item| ReportingItem {
            key: text_field(item, &["Key", "key"]),
            value: clean_text(&text_field(item, &["Value", "value"])),
            required: bool_field(item, &["IsRequired", "isRequired", "required"]),
        })
        .filter(|item| !item.key.is_empty() || !item.value.is_empty())
        .collect();
    let regulatory_codes = array_field(cn, &["RegulatoryCodes", "regulatoryCodes"])
        .into_iter()
        .map(|item| RegulatoryCode {
            code: text_field(item, &["Code", "code"]),
            name: clean_text(&text_field(item, &["Name", "name"])),
            flag: text_field(item, &["Iemark", "IEMark", "flag"]),
        })
        .filter(|item| !item.code.is_empty() || !item.name.is_empty())
        .collect();
    let ciqs = array_field(cn, &["Ciqs", "CIQs", "ciqs"])
        .into_iter()
        .map(|item| ReportingItem {
            key: text_field(item, &["Key", "key", "Code", "code"]),
            value: clean_text(&text_field(item, &["Value", "value", "Name", "name"])),
            required: bool_field(item, &["IsRequired", "isRequired", "required"]),
        })
        .filter(|item| !item.key.is_empty() || !item.value.is_empty())
        .collect();
    let regulatory_status = condition_status(regulatory_value, &regulatory);
    let inspection_status = condition_status(inspection_value, &inspection);
    CodeDetail {
        country: text_field(value, &["Country", "country"]),
        code,
        name: clean_text(&text_field(value, &["Name", "name"])),
        status: text_field(value, &["Status", "status"]),
        update_time: text_field(value, &["UpdateTime", "updateTime"]),
        unit1: text_field(value, &["Unit1", "unit1"]),
        unit2: text_field(value, &["Unit2", "unit2"]),
        unit_of_measure: text_field(value, &["UnitOfMeasure", "UnitofMeasure", "unitOfMeasure"]),
        remark: clean_text(&text_field(value, &["Remark", "remark"])),
        import_rate: tax_value(&taxes, &["mfnImportRate", "generalImportRate"]),
        vat_rate: tax_value(&taxes, &["vatRate"]),
        export_tax_rebate_rate: tax_value(&taxes, &["exportTaxRebateRate"]),
        taxes,
        regulatory,
        inspection,
        qualified_for_common_goods: regulatory_status == "无" && inspection_status == "无",
        regulatory_status,
        inspection_status,
        reporting,
        regulatory_codes,
        ciqs,
    }
}

fn parse_rpc_payload(body: &str) -> anyhow::Result<Value> {
    let trimmed = body.trim();
    if let Ok(value) = serde_json::from_str(trimmed) {
        return Ok(value);
    }
    let mut last_data = None;
    for line in body.lines() {
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            continue;
        }
        if let Ok(value) = serde_json::from_str::<Value>(data) {
            last_data = Some(value);
        }
    }
    last_data.context("HSCIQ 响应不是有效的 JSON 或 MCP 事件流")
}

fn extract_tool_payload(value: Value) -> anyhow::Result<Value> {
    if let Some(error) = value.get("error") {
        bail!("HSCIQ RPC 错误：{}", error_message(error));
    }
    let result = value.get("result").unwrap_or(&value);
    if result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        bail!("HSCIQ 工具调用失败：{}", error_message(result));
    }
    for key in ["structuredContent", "data"] {
        if let Some(payload) = result.get(key).filter(|item| !item.is_null()) {
            return parse_embedded_payload(payload.clone());
        }
    }
    if let Some(content) = result.get("content").and_then(Value::as_array) {
        for item in content.iter().rev() {
            if let Some(text) = get_field(item, &["text"]).and_then(Value::as_str) {
                if let Ok(payload) = serde_json::from_str::<Value>(text) {
                    return Ok(payload);
                }
                return Ok(Value::String(text.to_string()));
            }
        }
    }
    Ok(result.clone())
}

fn parse_embedded_payload(value: Value) -> anyhow::Result<Value> {
    let value = if let Value::String(text) = &value {
        serde_json::from_str(text).context("HSCIQ 工具返回的结构化内容不是 JSON")?
    } else {
        value
    };
    if let Some(result) = value.get("result")
        && result.is_object()
        && (result.get("code").is_some() || result.get("items").is_some())
    {
        return Ok(result.clone());
    }
    Ok(value)
}

fn error_message(value: &Value) -> String {
    if let Some(message) = get_field(value, &["message", "error", "text"]).and_then(Value::as_str) {
        return message.to_string();
    }
    if let Some(content) = value.get("content").and_then(Value::as_array)
        && let Some(message) = content
            .iter()
            .rev()
            .filter_map(|item| get_field(item, &["text"]).and_then(Value::as_str))
            .next()
    {
        return message.to_string();
    }
    truncate(&value.to_string(), 500)
}

fn extract_items(value: &Value) -> Vec<Value> {
    if let Some(items) = get_field(value, &["items"]).and_then(Value::as_array) {
        return items.clone();
    }
    for key in ["data", "result", "structuredContent"] {
        if let Some(nested) = value.get(key) {
            let items = extract_items(nested);
            if !items.is_empty() {
                return items;
            }
        }
    }
    Vec::new()
}

fn get_field<'a>(value: &'a Value, names: &[&str]) -> Option<&'a Value> {
    let object = value.as_object()?;
    names.iter().find_map(|name| object.get(*name)).or_else(|| {
        object
            .iter()
            .find(|(key, _)| names.iter().any(|name| key.eq_ignore_ascii_case(name)))
            .map(|(_, value)| value)
    })
}

fn text_field(value: &Value, names: &[&str]) -> String {
    get_field(value, names).map(value_text).unwrap_or_default()
}

fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.trim().to_string(),
        Value::Null => String::new(),
        _ => value.to_string(),
    }
}

fn integer_field(value: &Value, names: &[&str]) -> i64 {
    get_field(value, names)
        .and_then(|item| match item {
            Value::Number(number) => number.as_i64(),
            Value::String(text) => text.trim().parse().ok(),
            _ => None,
        })
        .unwrap_or_default()
}

fn bool_field(value: &Value, names: &[&str]) -> bool {
    get_field(value, names)
        .and_then(|item| match item {
            Value::Bool(value) => Some(*value),
            Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" => Some(true),
                "false" | "0" | "no" => Some(false),
                _ => None,
            },
            _ => None,
        })
        .unwrap_or(false)
}

fn array_field<'a>(value: Option<&'a Value>, names: &[&str]) -> Vec<&'a Value> {
    value
        .and_then(|item| get_field(item, names))
        .and_then(Value::as_array)
        .map(|items| items.iter().collect())
        .unwrap_or_default()
}

fn string_map(value: Option<&Value>) -> BTreeMap<String, String> {
    value
        .and_then(Value::as_object)
        .map(|object| {
            object
                .iter()
                .filter_map(|(key, value)| {
                    let value = clean_text(&value_text(value));
                    (!value.is_empty()).then_some((key.clone(), value))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn tax_value(taxes: &BTreeMap<String, String>, keys: &[&str]) -> String {
    for expected in keys {
        if let Some((_, value)) = taxes
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(expected))
        {
            return value.clone();
        }
    }
    String::new()
}

fn condition_status(raw: Option<&Value>, values: &BTreeMap<String, String>) -> String {
    let Some(raw) = raw else {
        return "未返回".into();
    };
    if values.is_empty() && raw.is_object() {
        return "无".into();
    }
    if values.is_empty() {
        return value_text(raw);
    }
    let all_none = values.values().all(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "无" | "none" | "null" | "n/a" | "无要求"
        )
    });
    if all_none {
        return "无".into();
    }
    values
        .iter()
        .map(|(key, value)| {
            if key.trim().is_empty() {
                value.clone()
            } else {
                format!("{key}: {value}")
            }
        })
        .collect::<Vec<_>>()
        .join("；")
}

fn clean_text(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let mut in_tag = false;
    for character in value.chars() {
        match character {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => output.push(character),
            _ => {}
        }
    }
    output
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .trim()
        .to_string()
}

fn truncate(value: &str, max_chars: usize) -> String {
    let mut output = value.chars().take(max_chars).collect::<String>();
    if value.chars().count() > max_chars {
        output.push('…');
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mcp_sse_payload() {
        let payload = parse_rpc_payload(
            "event: message\ndata: {\"jsonrpc\":\"2.0\",\"result\":{\"structuredContent\":{\"items\":[]}}}\n\n",
        )
        .unwrap();
        assert_eq!(payload["result"]["structuredContent"]["items"], json!([]));
        let unwrapped = parse_embedded_payload(json!({"result":{"code":"3926909090"}})).unwrap();
        assert_eq!(unwrapped["code"], "3926909090");
    }

    #[test]
    fn normalizes_detail_and_marks_plain_goods() {
        let detail = normalize_detail(
            &json!({
                "Country": "CN",
                "Code": "3926909090",
                "Name": "其他塑料制品",
                "Taxes": {
                    "mfnImportRate": "6%",
                    "generalImportRate": "130%",
                    "vatRate": "13%",
                    "exportTaxRebateRate": "13%"
                },
                "Extensions": {
                    "Cn": {
                        "Regulatory": {"监管条件": "无"},
                        "Inspect": {"检验检疫": "无"},
                        "Reporting": [{"Key": "材质", "Value": "塑料", "IsRequired": true}]
                    }
                }
            }),
            "3926909090",
        );
        assert_eq!(detail.regulatory_status, "无");
        assert_eq!(detail.inspection_status, "无");
        assert!(detail.qualified_for_common_goods);
        assert_eq!(detail.import_rate, "6%");
        assert_eq!(detail.vat_rate, "13%");
        assert_eq!(detail.reporting.len(), 1);
    }

    #[test]
    fn flags_sensitive_terms_and_suggests_factual_neutral_name() {
        let analysis = analyze_product("防蚊网", "Mosquito Net", "Polyester", "Home", "防蚊网", "");
        assert_eq!(analysis.risk_level, "review");
        assert!(
            analysis
                .sensitive_matches
                .iter()
                .any(|item| item == "防蚊网/蚊帐")
        );
        assert_eq!(analysis.suggested_name_en.as_deref(), Some("Bed Canopy"));
    }
}
