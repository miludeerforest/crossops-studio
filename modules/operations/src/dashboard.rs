use std::collections::BTreeMap;

use anyhow::{Context, anyhow};
use chrono::{DateTime, Datelike, Duration, FixedOffset, NaiveDate, Utc};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    ai::AiConcurrency,
    config::{AiConfig, AppConfig},
};

const DEFAULT_EXCHANGE_RATE_URL: &str = "https://open.er-api.com/v6/latest/USD";
const MEXICO_TIMEZONE: i32 = -6 * 60 * 60;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DashboardSnapshot {
    pub generated_at: String,
    pub data_as_of: String,
    pub mexico_time: String,
    pub exchange_rates: ExchangeRateView,
    pub periods: Vec<PeriodStats>,
    pub ai_summary: String,
    pub ai_generated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExchangeRateView {
    pub usd_mxn: f64,
    pub cny_mxn: f64,
    pub rate_updated_at: String,
    pub fetched_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeriodStats {
    pub key: String,
    pub label: String,
    pub start_date: String,
    pub end_date: String,
    pub total: usize,
    pub updated: usize,
    pub pending: usize,
    pub failed: usize,
    pub carrier_counts: Vec<MetricItem>,
    pub status_counts: Vec<MetricItem>,
    pub route_status_counts: Vec<MetricItem>,
    pub top_products: Vec<MetricItem>,
    pub daily_counts: Vec<DailyPoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricItem {
    pub label: String,
    pub value: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyPoint {
    pub date: String,
    pub value: usize,
}

#[derive(Debug, Deserialize)]
struct ExchangeRateResponse {
    #[serde(default)]
    result: String,
    #[serde(default)]
    time_last_update_unix: i64,
    rates: BTreeMap<String, f64>,
}

#[derive(sqlx::FromRow)]
struct Shipment {
    carrier_name: String,
    route_time: String,
    route_info: String,
    product_name: String,
    status: String,
    updated_at: String,
}
async fn periods(pool: &sqlx::PgPool) -> anyhow::Result<Vec<PeriodStats>> {
    let now = Utc::now().with_timezone(&FixedOffset::east_opt(MEXICO_TIMEZONE).unwrap());
    let rows:Vec<Shipment>=sqlx::query_as("SELECT carrier_name,route_time,route_info,product_name,status,updated_at FROM logistics.shipments WHERE NOT EXISTS(SELECT FROM logistics.hidden_shipments WHERE shipment_id=shipments.id)").fetch_all(pool).await?;
    Ok(build_periods(&rows, now.date_naive()))
}
pub async fn snapshot(pool: &sqlx::PgPool) -> anyhow::Result<Value> {
    let mut result: Value = sqlx::query_scalar("SELECT payload FROM logistics.insights")
        .fetch_one(pool)
        .await?;
    result["periods"] = json!(periods(pool).await?);
    let now = Utc::now();
    result["data_as_of"] = json!(now.to_rfc3339());
    result["mexico_time"] = json!(
        now.with_timezone(&FixedOffset::east_opt(MEXICO_TIMEZONE).unwrap())
            .format("%Y-%m-%d %H:%M:%S")
            .to_string()
    );
    Ok(result)
}
pub async fn refresh(
    pool: &sqlx::PgPool,
    config: &AppConfig,
    ai: &AiConfig,
    limiter: &AiConcurrency,
    account: &str,
) -> anyhow::Result<Value> {
    let mut result = snapshot(pool).await?;
    let now = Utc::now().with_timezone(&FixedOffset::east_opt(MEXICO_TIMEZONE).unwrap());
    let url = if config.exchange_rate_url.is_empty() {
        DEFAULT_EXCHANGE_RATE_URL
    } else {
        &config.exchange_rate_url
    };
    let mut changed = false;
    if let Ok(rate) = fetch_exchange_rates(url, now).await {
        result["exchange_rates"] = json!(rate);
        changed = true;
    }
    let period: Vec<PeriodStats> = serde_json::from_value(result["periods"].clone())?;
    if !ai.api_key.is_empty()
        && let Ok(summary) = call_model(ai, &period, Some(limiter), account).await
    {
        result["ai_summary"] = json!(summary);
        result["ai_generated_at"] = json!(now.to_rfc3339());
        changed = true;
    }
    anyhow::ensure!(changed, "No update available");
    result["generated_at"] = json!(now.to_rfc3339());
    sqlx::query("UPDATE logistics.insights SET payload=$1")
        .bind(&result)
        .execute(pool)
        .await?;
    Ok(result)
}
async fn fetch_exchange_rates(
    url: &str,
    mexico_now: DateTime<FixedOffset>,
) -> anyhow::Result<ExchangeRateView> {
    let response = Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent("first-leg-logistics/1.0")
        .build()?
        .get(url)
        .send()
        .await
        .context("请求汇率接口失败")?
        .error_for_status()
        .context("汇率接口返回错误")?
        .json::<ExchangeRateResponse>()
        .await
        .context("解析汇率接口失败")?;
    if !response.result.is_empty() && response.result != "success" {
        return Err(anyhow!("汇率接口返回 {}", response.result));
    }
    let usd_mxn = *response
        .rates
        .get("MXN")
        .filter(|value| **value > 0.0)
        .context("汇率接口缺少 USD/MXN")?;
    let usd_cny = *response
        .rates
        .get("CNY")
        .filter(|value| **value > 0.0)
        .context("汇率接口缺少 USD/CNY")?;
    let rate_updated_at = DateTime::from_timestamp(response.time_last_update_unix, 0)
        .map(|time| {
            time.with_timezone(mexico_now.offset())
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| mexico_now.format("%Y-%m-%d %H:%M:%S").to_string());
    Ok(ExchangeRateView {
        usd_mxn,
        cny_mxn: usd_mxn / usd_cny,
        rate_updated_at,
        fetched_at: Utc::now().to_rfc3339(),
    })
}

fn build_periods(shipments: &[Shipment], today: NaiveDate) -> Vec<PeriodStats> {
    let month_start = today.with_day(1).unwrap_or(today);
    [
        ("daily", "今天", today),
        ("weekly", "近 7 天", today - Duration::days(6)),
        ("fifteen", "近 15 天", today - Duration::days(14)),
        ("monthly", "本月", month_start),
    ]
    .into_iter()
    .map(|(key, label, start)| build_period(key, label, start, today, shipments))
    .collect()
}

fn build_period(
    key: &str,
    label: &str,
    start: NaiveDate,
    end: NaiveDate,
    shipments: &[Shipment],
) -> PeriodStats {
    let mut carrier_counts = BTreeMap::new();
    let mut status_counts = BTreeMap::new();
    let mut route_status_counts = BTreeMap::new();
    let mut product_counts = BTreeMap::new();
    let mut daily_counts = BTreeMap::new();
    let mut total = 0;
    let mut updated = 0;
    let mut pending = 0;
    let mut failed = 0;

    for shipment in shipments {
        let Some(date) = shipment_route_date(shipment) else {
            continue;
        };
        if date < start || date > end {
            continue;
        }
        total += 1;
        *carrier_counts
            .entry(shipment.carrier_name.clone())
            .or_insert(0) += 1;
        *status_counts.entry(shipment.status.clone()).or_insert(0) += 1;
        *route_status_counts
            .entry(route_status(&shipment.route_info))
            .or_insert(0) += 1;
        let product = shipment.product_name.trim();
        if !product.is_empty() {
            *product_counts.entry(product.to_string()).or_insert(0) += 1;
        }
        *daily_counts.entry(date).or_insert(0) += 1;
        match shipment.status.as_str() {
            "已更新" => updated += 1,
            "更新失败" => failed += 1,
            _ => pending += 1,
        }
    }

    let mut date = start;
    let daily_counts = std::iter::from_fn(|| {
        if date > end {
            return None;
        }
        let point = DailyPoint {
            date: date.format("%m-%d").to_string(),
            value: daily_counts.get(&date).copied().unwrap_or_default(),
        };
        date += Duration::days(1);
        Some(point)
    })
    .collect();
    PeriodStats {
        key: key.into(),
        label: label.into(),
        start_date: start.format("%Y-%m-%d").to_string(),
        end_date: end.format("%Y-%m-%d").to_string(),
        total,
        updated,
        pending,
        failed,
        carrier_counts: metrics(carrier_counts),
        status_counts: metrics(status_counts),
        route_status_counts: metrics(route_status_counts),
        top_products: metrics(product_counts).into_iter().take(8).collect(),
        daily_counts,
    }
}

fn shipment_route_date(shipment: &Shipment) -> Option<NaiveDate> {
    shipment
        .route_time
        .get(..10)
        .and_then(|value| NaiveDate::parse_from_str(value, "%Y-%m-%d").ok())
        .or_else(|| {
            shipment
                .updated_at
                .get(..10)
                .and_then(|value| NaiveDate::parse_from_str(value, "%Y-%m-%d").ok())
        })
}

fn metrics(values: BTreeMap<String, usize>) -> Vec<MetricItem> {
    let mut values = values.into_iter().collect::<Vec<_>>();
    values.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
    values
        .into_iter()
        .map(|(label, value)| MetricItem { label, value })
        .collect()
}

fn route_status(route_info: &str) -> String {
    let text = route_info.trim().replace([' ', '\t', '\n', '\r'], "");
    if text.is_empty() || text.contains("等待更新路由信息") || text.contains("暂无路由")
    {
        return "待更新".into();
    }
    if (text.contains('签') && text.contains('收'))
        || text.contains("妥投")
        || text.contains("已收货")
    {
        return "已签收".into();
    }
    if text.contains("等待拆柜清点")
        || text.contains("等待清点")
        || text.contains("待清点")
        || text.contains("拆柜清点")
    {
        return "待清点".into();
    }
    if text.contains("待约仓") || text.contains("等待约仓") {
        return "待约仓".into();
    }
    if text.contains("清点上架") {
        return if text.contains("已约仓")
            || text.contains("已预约")
            || text.contains("约仓成功")
            || text.contains("已安排仓位")
        {
            "约仓".into()
        } else {
            "待约仓".into()
        };
    }
    if text.contains("等待提柜") || text.contains("待提柜") || text.contains("提柜") {
        return "待提柜".into();
    }
    if text.contains("起运")
        || text.contains("开船")
        || text.contains("离港")
        || text.contains("已发运")
        || text.contains("运输中")
    {
        return "已起运".into();
    }
    if text.contains("到港") || text.contains("港口") {
        return "到港".into();
    }
    if text.contains("到仓")
        || text.contains("入仓")
        || text.contains("海外仓")
        || text.contains("仓库")
    {
        return "已到仓".into();
    }
    "其他".into()
}

async fn call_model(
    config: &AiConfig,
    periods: &[PeriodStats],
    concurrency: Option<&AiConcurrency>,
    account: &str,
) -> anyhow::Result<String> {
    if config.model_url.trim().is_empty() || config.api_key.trim().is_empty() {
        return Ok("未配置大模型地址或密钥，当前展示结构化统计。".into());
    }
    let endpoint = if config
        .model_url
        .trim_end_matches('/')
        .ends_with("/chat/completions")
    {
        config.model_url.trim_end_matches('/').to_string()
    } else {
        format!(
            "{}/chat/completions",
            config.model_url.trim_end_matches('/')
        )
    };
    let _permit = match concurrency {
        Some(concurrency) => Some(concurrency.acquire(account).await?),
        None => None,
    };
    let input = json!({
        "说明": "你只能分析下面提供的头程物流统计汇总，不得假设、补写或修改数据库数据。请用简体中文输出 3-5 条经营洞察，覆盖趋势、异常和建议；每条不超过 100 个汉字；不要输出 Markdown 表格，不要编造数字。",
        "统计周期": periods,
    });
    let response = Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .build()?
        .post(endpoint)
        .bearer_auth(&config.api_key)
        .json(&json!({
            "model": config.model_name,
            "temperature": 0.2,
            "max_tokens": 3000,
            "messages": [
                {"role":"system","content":"你是物流 BI 分析助手，只读输入的统计数据。"},
                {"role":"user","content":input.to_string()}
            ]
        }))
        .send()
        .await
        .context("请求大模型分析失败")?;
    let status = response.status();
    let body: Value = response.json().await.context("解析大模型响应失败")?;
    if body
        .pointer("/choices/0/finish_reason")
        .and_then(Value::as_str)
        == Some("length")
    {
        return Err(anyhow!("大模型输出达到长度上限，未保存不完整内容"));
    }
    if !status.is_success() {
        return Err(anyhow!(
            "大模型 HTTP {}: {}",
            status,
            truncate(&body.to_string(), 400)
        ));
    }
    let message = body
        .pointer("/choices/0/message")
        .context("大模型响应缺少消息")?;
    let content = message
        .get("content")
        .and_then(content_text)
        .filter(|text| !text.trim().is_empty())
        .or_else(|| message.get("reasoning_content").and_then(content_text))
        .filter(|text| !text.trim().is_empty())
        .context("大模型响应缺少分析内容")?;
    Ok(truncate(content.trim(), 4000))
}

fn content_text(value: &Value) -> Option<String> {
    match value {
        Value::String(value) => Some(value.clone()),
        Value::Array(values) => Some(
            values
                .iter()
                .filter_map(|value| value.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(""),
        ),
        _ => None,
    }
}

fn truncate(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shipment(route_time: &str, route_info: &str, status: &str) -> Shipment {
        Shipment {
            carrier_name: "星瀚".into(),
            route_time: route_time.into(),
            route_info: route_info.into(),
            product_name: "示例商品".into(),
            status: status.into(),
            updated_at: "2026-08-27 12:00:00".into(),
        }
    }

    #[test]
    fn builds_period_counts_from_route_date() {
        let rows = vec![shipment("2026-08-27 02:00:00", "已到仓", "已更新")];
        let periods = build_periods(&rows, NaiveDate::from_ymd_opt(2026, 8, 27).unwrap());
        assert_eq!(periods[0].total, 1);
        assert_eq!(periods[0].route_status_counts[0].label, "已到仓");
        assert_eq!(periods[3].daily_counts.len(), 27);
    }

    #[test]
    fn classifies_route_status_without_changing_detail() {
        assert_eq!(route_status("已到美国港口，等待提柜"), "待提柜");
        assert_eq!(route_status("已清点上架，美客多可以预约"), "待约仓");
        assert_eq!(route_status("已清点上架，已预约"), "约仓");
        assert_eq!(route_status("已签收"), "已签收");
    }
}
