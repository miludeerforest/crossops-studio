use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, anyhow, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::{Datelike, FixedOffset, Utc};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    sync::{OwnedSemaphorePermit, RwLock, Semaphore},
    task::JoinSet,
};

use crate::{
    ai::AiConcurrency,
    config::{AiConfig, AppConfig},
};

pub const MAX_LINKS: usize = 5;
pub const MAX_SCREENSHOTS: usize = 10;
const MAX_SCREENSHOT_BYTES: usize = 8 * 1024 * 1024;
const MAX_BACKGROUND_TASKS: usize = 16;
const MAX_BACKGROUND_TASK_BYTES: usize = 256 * 1024 * 1024;
const MAX_RETAINED_TASKS_PER_ACCOUNT: usize = 50;
const MAX_RETAINED_TASKS_TOTAL: usize = 200;

#[derive(Debug, Clone)]
pub struct MlmWatchScreenshot {
    pub filename: String,
    pub mime_type: String,
    pub bytes: Vec<u8>,
    pub sequence: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct MlmWatchPeriod {
    pub mlm_id: String,
    pub plugin_version: String,
    pub source: String,
    pub sales_7d: Option<i64>,
    pub sales_30d: Option<i64>,
    pub price_mxn: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MlmWatchLinkResult {
    pub link_number: usize,
    pub mlm_id: String,
    pub status: String,
    pub pair_note: String,
    pub trend: String,
    pub data_complete: bool,
    pub previous: Option<MlmWatchPeriod>,
    pub current: Option<MlmWatchPeriod>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MlmWatchSourceIssue {
    pub source: String,
    pub error: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct MlmWatchQueueSummary {
    pub max_tasks: usize,
    pub concurrency: usize,
    pub queued_tasks: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct MlmWatchResult {
    pub analyzed_at: String,
    pub report_date: String,
    pub benchmark_link_number: Option<usize>,
    pub overall_trend: String,
    pub links: Vec<MlmWatchLinkResult>,
    pub report: String,
    pub warnings: Vec<String>,
    pub source_issues: Vec<MlmWatchSourceIssue>,
    pub queue: MlmWatchQueueSummary,
}

#[derive(Debug, Clone, Serialize)]
pub struct MlmWatchTaskSummary {
    pub id: String,
    pub status: String,
    pub screenshot_count: usize,
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub result_available: bool,
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MlmWatchTaskDetail {
    pub id: String,
    pub status: String,
    pub screenshot_count: usize,
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<MlmWatchResult>,
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MlmWatchTaskSubmitError {
    QueueFull,
}

#[derive(Clone)]
pub struct MlmWatchTaskManager {
    inner: Arc<MlmWatchTaskManagerInner>,
}

struct MlmWatchTaskManagerInner {
    tasks: RwLock<HashMap<String, MlmWatchTaskRecord>>,
    queue_slots: Arc<Semaphore>,
    memory_slots: Arc<Semaphore>,
    worker_slots: Arc<Semaphore>,
}

struct MlmWatchTaskRecord {
    account: String,
    id: String,
    status: String,
    screenshot_count: usize,
    created_at: String,
    started_at: Option<String>,
    finished_at: Option<String>,
    error: Option<String>,
    result: Option<MlmWatchResult>,
}

struct MlmWatchTaskJob {
    account: String,
    config: Arc<AppConfig>,
    ai_config: Arc<RwLock<AiConfig>>,
    ai_concurrency: AiConcurrency,
    screenshots: Vec<MlmWatchScreenshot>,
    _memory_slot: OwnedSemaphorePermit,
}

impl MlmWatchTaskManager {
    pub fn new(concurrency: usize) -> Self {
        Self {
            inner: Arc::new(MlmWatchTaskManagerInner {
                tasks: RwLock::new(HashMap::new()),
                queue_slots: Arc::new(Semaphore::new(MAX_BACKGROUND_TASKS)),
                memory_slots: Arc::new(Semaphore::new(MAX_BACKGROUND_TASK_BYTES)),
                worker_slots: Arc::new(Semaphore::new(concurrency.clamp(1, MAX_LINKS))),
            }),
        }
    }

    pub fn spawn_cleanup(&self) {
        let weak = Arc::downgrade(&self.inner);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(60)).await;
                let Some(inner) = weak.upgrade() else {
                    break;
                };
                let mut tasks = inner.tasks.write().await;
                prune_expired_tasks(&mut tasks, Utc::now());
            }
        });
    }

    pub async fn submit(
        &self,
        config: Arc<AppConfig>,
        ai_config: Arc<RwLock<AiConfig>>,
        ai_concurrency: AiConcurrency,
        account: String,
        screenshots: Vec<MlmWatchScreenshot>,
    ) -> Result<MlmWatchTaskSummary, MlmWatchTaskSubmitError> {
        let queue_slot = self
            .inner
            .queue_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| MlmWatchTaskSubmitError::QueueFull)?;
        let total_bytes = screenshots
            .iter()
            .map(|screenshot| screenshot.bytes.len())
            .sum::<usize>();
        let memory_permits = u32::try_from(total_bytes.max(1)).unwrap_or(u32::MAX);
        let memory_slot = match self
            .inner
            .memory_slots
            .clone()
            .try_acquire_many_owned(memory_permits)
        {
            Ok(slot) => slot,
            Err(_) => {
                drop(queue_slot);
                return Err(MlmWatchTaskSubmitError::QueueFull);
            }
        };
        let id = uuid::Uuid::new_v4().to_string();
        let screenshot_count = screenshots.len();
        let job = MlmWatchTaskJob {
            account: account.clone(),
            config,
            ai_config,
            ai_concurrency,
            screenshots,
            _memory_slot: memory_slot,
        };
        let record = MlmWatchTaskRecord {
            account: account.clone(),
            id: id.clone(),
            status: "queued".into(),
            screenshot_count,
            created_at: Utc::now().to_rfc3339(),
            started_at: None,
            finished_at: None,
            error: None,
            result: None,
        };
        let summary = record.summary();
        {
            let mut tasks = self.inner.tasks.write().await;
            tasks.insert(id.clone(), record);
            prune_finished_tasks(&mut tasks, &account);
        }
        let manager = self.clone();
        tokio::spawn(async move {
            manager.run_task(id, job, queue_slot).await;
        });
        Ok(summary)
    }

    pub async fn list(&self, account: &str) -> Vec<MlmWatchTaskSummary> {
        let mut tasks = self.inner.tasks.write().await;
        prune_expired_tasks(&mut tasks, Utc::now());
        let mut summaries = tasks
            .values()
            .filter(|task| task.account == account)
            .map(MlmWatchTaskRecord::summary)
            .collect::<Vec<_>>();
        summaries.sort_by(|left, right| right.created_at.cmp(&left.created_at));
        summaries
    }

    pub async fn get(&self, account: &str, id: &str) -> Option<MlmWatchTaskDetail> {
        let mut tasks = self.inner.tasks.write().await;
        prune_expired_tasks(&mut tasks, Utc::now());
        tasks
            .get(id)
            .filter(|task| task.account == account)
            .map(MlmWatchTaskRecord::detail)
    }

    async fn run_task(&self, id: String, job: MlmWatchTaskJob, _queue_slot: OwnedSemaphorePermit) {
        let worker_slot = match self.inner.worker_slots.clone().acquire_owned().await {
            Ok(slot) => slot,
            Err(_) => {
                self.finish_task(&id, Err(anyhow!("美客多盯盘后台队列已关闭")))
                    .await;
                return;
            }
        };
        self.mark_running(&id).await;
        let current_ai_config = job.ai_config.read().await.clone();
        let result = analyze(
            &job.config,
            &current_ai_config,
            &job.ai_concurrency,
            &job.account,
            job.screenshots,
        )
        .await;
        self.finish_task(&id, result).await;
        drop(worker_slot);
    }

    async fn mark_running(&self, id: &str) {
        let mut tasks = self.inner.tasks.write().await;
        if let Some(task) = tasks.get_mut(id) {
            task.status = "running".into();
            task.started_at = Some(Utc::now().to_rfc3339());
        }
    }

    async fn finish_task(&self, id: &str, result: anyhow::Result<MlmWatchResult>) {
        let mut tasks = self.inner.tasks.write().await;
        let Some(task) = tasks.get_mut(id) else {
            return;
        };
        task.finished_at = Some(Utc::now().to_rfc3339());
        match result {
            Ok(result) => {
                task.status = "completed".into();
                task.result = Some(result);
            }
            Err(error) => {
                task.status = "failed".into();
                task.error = Some(error.to_string());
            }
        }
    }
}

impl MlmWatchTaskRecord {
    fn expires_at(&self) -> Option<chrono::DateTime<Utc>> {
        if !matches!(self.status.as_str(), "completed" | "failed") {
            return None;
        }
        chrono::DateTime::parse_from_rfc3339(
            self.finished_at.as_deref().unwrap_or(&self.created_at),
        )
        .ok()
        .map(|finished| finished.with_timezone(&Utc) + chrono::Duration::hours(24))
    }
    fn summary(&self) -> MlmWatchTaskSummary {
        MlmWatchTaskSummary {
            id: self.id.clone(),
            status: self.status.clone(),
            screenshot_count: self.screenshot_count,
            created_at: self.created_at.clone(),
            started_at: self.started_at.clone(),
            finished_at: self.finished_at.clone(),
            error: self.error.clone(),
            result_available: self.result.is_some(),
            expires_at: self.expires_at().map(|date| date.to_rfc3339()),
        }
    }

    fn detail(&self) -> MlmWatchTaskDetail {
        MlmWatchTaskDetail {
            id: self.id.clone(),
            status: self.status.clone(),
            screenshot_count: self.screenshot_count,
            created_at: self.created_at.clone(),
            started_at: self.started_at.clone(),
            finished_at: self.finished_at.clone(),
            error: self.error.clone(),
            result: self.result.clone(),
            expires_at: self.expires_at().map(|date| date.to_rfc3339()),
        }
    }
}

fn prune_expired_tasks(
    tasks: &mut HashMap<String, MlmWatchTaskRecord>,
    now: chrono::DateTime<Utc>,
) {
    tasks.retain(|_, task| {
        !matches!(task.status.as_str(), "completed" | "failed")
            || task.expires_at().is_some_and(|expiry| expiry > now)
    });
}

fn prune_finished_tasks(tasks: &mut HashMap<String, MlmWatchTaskRecord>, account: &str) {
    prune_expired_tasks(tasks, Utc::now());
    let mut account_finished = tasks
        .values()
        .filter(|task| {
            task.account == account && matches!(task.status.as_str(), "completed" | "failed")
        })
        .map(|task| (task.id.clone(), task.created_at.clone()))
        .collect::<Vec<_>>();
    account_finished.sort_by(|left, right| left.1.cmp(&right.1));
    let account_remove_count = account_finished
        .len()
        .saturating_sub(MAX_RETAINED_TASKS_PER_ACCOUNT);
    for (id, _) in account_finished.into_iter().take(account_remove_count) {
        tasks.remove(&id);
    }

    let mut all_finished = tasks
        .values()
        .filter(|task| matches!(task.status.as_str(), "completed" | "failed"))
        .map(|task| (task.id.clone(), task.created_at.clone()))
        .collect::<Vec<_>>();
    all_finished.sort_by(|left, right| left.1.cmp(&right.1));
    let total_remove_count = all_finished.len().saturating_sub(MAX_RETAINED_TASKS_TOTAL);
    for (id, _) in all_finished.into_iter().take(total_remove_count) {
        tasks.remove(&id);
    }
}

#[derive(Debug, Clone, Default)]
struct Identity {
    brand: String,
    title: String,
    listing_time: String,
    first_leg_fee: String,
}

#[derive(Debug, Clone)]
struct ExtractedSnapshot {
    mlm_ids: Vec<String>,
    plugin_version: String,
    source: String,
    sequence: usize,
    is_screenshot: bool,
    sales_7d: Option<i64>,
    sales_30d: Option<i64>,
    price_mxn: Option<f64>,
    identity: Identity,
    notes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PairKind {
    Exact,
    OcrTolerated,
    Single,
}

#[derive(Debug, Clone)]
struct SnapshotGroup {
    snapshots: Vec<ExtractedSnapshot>,
    pair_kind: PairKind,
}

#[derive(Debug, Deserialize, Default)]
struct SnapshotDraft {
    #[serde(default, alias = "mlm", alias = "product_id", alias = "item_id")]
    mlm_id: Value,
    #[serde(default, alias = "ids", alias = "product_ids")]
    mlm_ids: Value,
    #[serde(
        default,
        alias = "sales_7d",
        alias = "seven_day_sales",
        alias = "sales7d"
    )]
    seven_day_sales: Value,
    #[serde(
        default,
        alias = "sales_30d",
        alias = "thirty_day_sales",
        alias = "sales30d"
    )]
    thirty_day_sales: Value,
    #[serde(
        default,
        alias = "price_mxn",
        alias = "discounted_price",
        alias = "discounted_price_mxn",
        alias = "current_price_mxn"
    )]
    discounted_price_mxn: Value,
    #[serde(default, alias = "version", alias = "plugin_ver")]
    plugin_version: Value,
    #[serde(default)]
    brand: Value,
    #[serde(default, alias = "product_title", alias = "name")]
    title: Value,
    #[serde(default, alias = "listing_date", alias = "listed_at")]
    listing_time: Value,
    #[serde(default, alias = "head_fee", alias = "first_leg_cost")]
    first_leg_fee: Value,
    #[serde(default)]
    notes: Value,
}

pub async fn analyze(
    config: &AppConfig,
    ai_config: &AiConfig,
    ai_concurrency: &AiConcurrency,
    account: &str,
    screenshots: Vec<MlmWatchScreenshot>,
) -> anyhow::Result<MlmWatchResult> {
    validate_screenshots(&screenshots)?;
    let concurrency = config.mlm_watch_concurrency.clamp(1, MAX_LINKS);
    let task_count = screenshots.len();
    let task_semaphore = Arc::new(Semaphore::new(concurrency));
    let mut jobs = JoinSet::new();

    for screenshot in screenshots {
        let sequence = screenshot.sequence;
        let source = if screenshot.filename.trim().is_empty() {
            format!("截图 {sequence}")
        } else {
            screenshot.filename.clone()
        };
        let task_semaphore = task_semaphore.clone();
        let ai_config = ai_config.clone();
        let ai_concurrency = ai_concurrency.clone();
        let account = account.to_string();
        jobs.spawn(async move {
            let result = async {
                let _slot = task_semaphore
                    .acquire_owned()
                    .await
                    .map_err(|_| anyhow!("美客多盯盘任务队列已关闭"))?;
                extract_image_snapshot(&ai_config, &ai_concurrency, &account, screenshot, &source)
                    .await
            }
            .await;
            (source, result)
        });
    }

    let mut snapshots = Vec::new();
    let mut source_issues = Vec::new();
    while let Some(result) = jobs.join_next().await {
        match result {
            Ok((_source, Ok(snapshot))) => snapshots.push(snapshot),
            Ok((source, Err(error))) => source_issues.push(MlmWatchSourceIssue {
                source,
                error: error.to_string(),
            }),
            Err(error) => source_issues.push(MlmWatchSourceIssue {
                source: "盯盘任务".into(),
                error: format!("任务异常：{error}"),
            }),
        }
    }
    if snapshots.is_empty() {
        let detail = source_issues
            .iter()
            .map(|issue| issue.error.as_str())
            .collect::<Vec<_>>()
            .join("；");
        bail!(
            "没有识别到有效的 MLM 盯盘数据{}",
            if detail.is_empty() {
                String::new()
            } else {
                format!("：{detail}")
            }
        );
    }

    snapshots.sort_by_key(|snapshot| snapshot.sequence);
    let groups = pair_snapshots(snapshots);
    if groups.len() > MAX_LINKS {
        bail!("最多支持 {} 条对标链接，请减少截图后重试", MAX_LINKS);
    }

    let mut warnings = source_issues
        .iter()
        .map(|issue| format!("{}：{}", issue.source, issue.error))
        .collect::<Vec<_>>();
    let results = groups
        .into_iter()
        .enumerate()
        .map(|(index, group)| build_link_result(index + 1, group))
        .collect::<Vec<_>>();
    for item in &results {
        warnings.extend(item.warnings.iter().cloned());
    }
    if results.iter().all(|item| item.previous.is_none()) {
        warnings.push("当前没有可用于前后期比对的双期数据，整体走势仅作中性呈现".into());
    }
    let overall_trend = determine_overall_trend(&results);
    let benchmark_link_number = choose_benchmark(&results);
    if benchmark_link_number.is_none() {
        warnings.push("没有足够的当前销量数据，暂无法确立最强对标链接".into());
    }
    let report_date = beijing_date_label();
    let report = build_report(
        &report_date,
        benchmark_link_number,
        &overall_trend,
        &results,
    );

    Ok(MlmWatchResult {
        analyzed_at: Utc::now().to_rfc3339(),
        report_date,
        benchmark_link_number,
        overall_trend,
        links: results,
        report,
        warnings,
        source_issues,
        queue: MlmWatchQueueSummary {
            max_tasks: MAX_LINKS,
            concurrency,
            queued_tasks: task_count.saturating_sub(concurrency),
        },
    })
}

pub fn validate_screenshots(screenshots: &[MlmWatchScreenshot]) -> anyhow::Result<()> {
    if screenshots.is_empty() {
        bail!("请至少上传一张竞品截图");
    }
    if screenshots.len() > MAX_SCREENSHOTS {
        bail!(
            "最多上传 {} 张截图（最多 5 条链接的前期/现期数据）",
            MAX_SCREENSHOTS
        );
    }
    for screenshot in screenshots {
        if screenshot.bytes.is_empty() {
            bail!("截图 {} 内容为空", screenshot.filename);
        }
        if screenshot.bytes.len() > MAX_SCREENSHOT_BYTES {
            bail!("截图 {} 不能超过 8 MB", screenshot.filename);
        }
        if !screenshot
            .mime_type
            .to_ascii_lowercase()
            .starts_with("image/")
        {
            bail!("文件 {} 不是有效图片", screenshot.filename);
        }
    }
    Ok(())
}

async fn extract_image_snapshot(
    config: &AiConfig,
    ai_concurrency: &AiConcurrency,
    account: &str,
    screenshot: MlmWatchScreenshot,
    label: &str,
) -> anyhow::Result<ExtractedSnapshot> {
    let mime_type = if screenshot.mime_type.trim().is_empty() {
        "image/png"
    } else {
        screenshot.mime_type.trim()
    };
    let encoded = STANDARD.encode(screenshot.bytes);
    let prompt = extraction_prompt(
        &format!("文件名：{label}"),
        "只读取截图中实际可见的插件数据，字段缺失必须返回 null，不得根据商品标题或常识推测销量和价格。",
    );
    let content = json!([
        {"type":"text", "text":prompt},
        {"type":"image_url", "image_url":{"url":format!("data:{mime_type};base64,{encoded}")}}
    ]);
    let payload = call_model_json(config, ai_concurrency, account, content, 1_600).await?;
    parse_snapshot(payload, label, screenshot.sequence, true)
}

fn extraction_prompt(source: &str, extra: &str) -> String {
    format!(
        "你是美客多（Mercado Libre Mexico）竞品盯盘 OCR 结构化解析器。\n{source}\n{extra}\n\n只提取真实可见的数据，不要补猜，不要使用普通商品描述推算插件销量。核心字段只有：MLM 编号、7天销量、30天销量、折后现价（MXN）。折后现价必须是买家前台最终支付价，优先取折后价格，忽略划线原价、人民币价格、美元价格和运费。7天/30天销量若显示为“24(3)”只取 24。插件版本用于区分前期和现期，版本号越旧越可能是前期。\n\n为了处理 OCR 配对误差，额外提取品牌、商品标题、上架时间、头程费作为内部身份校验字段，但最终报告不能输出品牌名，也不能输出这些冗余字段。MLM 编号请把页面中所有形如 MLM 加数字的商品编号放入 mlm_ids；如果有多个，全部保留。\n\n严格只输出一个 JSON 对象，不要 Markdown，不要解释，格式：{{\"mlm_id\":\"\",\"mlm_ids\":[],\"seven_day_sales\":null,\"thirty_day_sales\":null,\"discounted_price_mxn\":null,\"plugin_version\":\"\",\"brand\":\"\",\"title\":\"\",\"listing_time\":\"\",\"first_leg_fee\":\"\",\"notes\":\"\"}}。字段不清楚就填空字符串或 null。",
    )
}

async fn call_model_json(
    config: &AiConfig,
    ai_concurrency: &AiConcurrency,
    account: &str,
    content: Value,
    max_tokens: usize,
) -> anyhow::Result<Value> {
    if config.model_url.trim().is_empty() {
        bail!("大模型地址未配置，请检查 model_url 或 MODEL_URL");
    }
    if config.api_key.trim().is_empty() {
        bail!("大模型 API Key 未配置，请检查 api_key 或 API_KEY");
    }
    let _permit = ai_concurrency.acquire(account).await?;
    let response = Client::builder()
        .timeout(Duration::from_secs(90))
        .build()?
        .post(chat_completions_endpoint(&config.model_url))
        .bearer_auth(config.api_key.trim())
        .json(&json!({
            "model": config.model_name,
            "temperature": 0.0,
            "max_tokens": max_tokens,
            "messages": [
                {"role":"system","content":"你是严格的 OCR 数据抽取器。只返回 JSON；不清楚的数值必须返回 null，不能猜测。"},
                {"role":"user","content":content}
            ]
        }))
        .send()
        .await
        .context("请求美客多盯盘 AI 失败")?;
    let status = response.status();
    let body_text = response
        .text()
        .await
        .context("读取美客多盯盘 AI 响应失败")?;
    if !status.is_success() {
        bail!("美客多盯盘 AI HTTP {status}: {}", shorten(&body_text, 500));
    }
    let body: Value = serde_json::from_str(&body_text)
        .with_context(|| format!("解析美客多盯盘 AI 响应失败：{}", shorten(&body_text, 500)))?;
    if body
        .pointer("/choices/0/finish_reason")
        .and_then(Value::as_str)
        == Some("length")
    {
        bail!("美客多盯盘 AI 输出达到长度上限，请减少输入或稍后重试");
    }
    let message = body
        .pointer("/choices/0/message")
        .context("美客多盯盘 AI 响应缺少消息")?;
    let content = message
        .get("content")
        .and_then(content_text)
        .filter(|text| !text.trim().is_empty())
        .or_else(|| message.get("reasoning_content").and_then(content_text))
        .filter(|text| !text.trim().is_empty())
        .context("美客多盯盘 AI 响应缺少结构化内容")?;
    parse_json_value(&content)
}

fn parse_snapshot(
    payload: Value,
    source: &str,
    sequence: usize,
    is_screenshot: bool,
) -> anyhow::Result<ExtractedSnapshot> {
    let candidate = payload
        .get("snapshot")
        .or_else(|| payload.get("data"))
        .unwrap_or(&payload);
    let draft: SnapshotDraft =
        serde_json::from_value(candidate.clone()).context("美客多盯盘 AI 返回字段格式错误")?;
    let mut ids = Vec::new();
    ids.extend(extract_mlm_ids(&value_text(&draft.mlm_id)));
    ids.extend(extract_mlm_ids_from_value(&draft.mlm_ids));
    ids = unique_ids(ids);
    if ids.is_empty() {
        bail!("未识别 MLM 编号");
    }
    let notes = value_text(&draft.notes);
    Ok(ExtractedSnapshot {
        mlm_ids: ids,
        plugin_version: first_nonempty(
            &value_text(&draft.plugin_version),
            &extract_version(source),
        ),
        source: shorten(source, 180),
        sequence,
        is_screenshot,
        sales_7d: parse_integer(&draft.seven_day_sales),
        sales_30d: parse_integer(&draft.thirty_day_sales),
        price_mxn: parse_decimal(&draft.discounted_price_mxn),
        identity: Identity {
            brand: value_text(&draft.brand),
            title: value_text(&draft.title),
            listing_time: value_text(&draft.listing_time),
            first_leg_fee: value_text(&draft.first_leg_fee),
        },
        notes: if notes.is_empty() {
            Vec::new()
        } else {
            vec![shorten(&notes, 300)]
        },
    })
}

fn extract_mlm_ids_from_value(value: &Value) -> Vec<String> {
    match value {
        Value::String(text) => extract_mlm_ids(text),
        Value::Array(values) => values.iter().flat_map(extract_mlm_ids_from_value).collect(),
        _ => Vec::new(),
    }
}

fn extract_mlm_ids(value: &str) -> Vec<String> {
    let upper = value.to_ascii_uppercase();
    let bytes = upper.as_bytes();
    let mut ids = Vec::new();
    let mut index = 0;
    while index + 3 <= bytes.len() {
        if &bytes[index..index + 3] != b"MLM" {
            index += 1;
            continue;
        }
        let mut digits_start = index + 3;
        while digits_start < bytes.len()
            && (bytes[digits_start] == b'-' || bytes[digits_start].is_ascii_whitespace())
        {
            digits_start += 1;
        }
        if digits_start >= bytes.len() || !bytes[digits_start].is_ascii_digit() {
            index += 3;
            continue;
        }
        let mut end = digits_start;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if end - digits_start >= 6 {
            ids.push(format!("MLM{}", &upper[digits_start..end]));
            index = end;
        } else {
            index = digits_start + 1;
        }
    }
    unique_ids(ids)
}

fn unique_ids(ids: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    ids.into_iter()
        .map(|id| id.trim().to_ascii_uppercase())
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

fn extract_version(value: &str) -> String {
    let upper = value.to_ascii_uppercase();
    let bytes = upper.as_bytes();
    for index in 0..bytes.len().saturating_sub(1) {
        if bytes[index] != b'V' || !bytes[index + 1].is_ascii_digit() {
            continue;
        }
        let mut end = index + 2;
        while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b'.') {
            end += 1;
        }
        return upper[index..end].to_string();
    }
    String::new()
}

fn pair_snapshots(mut snapshots: Vec<ExtractedSnapshot>) -> Vec<SnapshotGroup> {
    snapshots.sort_by_key(|snapshot| snapshot.sequence);
    let mut groups = Vec::new();
    let mut index = 0;
    while index < snapshots.len() {
        let left = snapshots[index].clone();
        if index + 1 < snapshots.len()
            && left.is_screenshot
            && snapshots[index + 1].is_screenshot
            && snapshots[index + 1].sequence == left.sequence + 1
            && let Some(pair_kind) = snapshot_pair_kind(&left, &snapshots[index + 1])
        {
            groups.push(SnapshotGroup {
                snapshots: vec![left, snapshots[index + 1].clone()],
                pair_kind,
            });
            index += 2;
        } else {
            groups.push(SnapshotGroup {
                snapshots: vec![left],
                pair_kind: PairKind::Single,
            });
            index += 1;
        }
    }
    groups
}

fn snapshot_pair_kind(left: &ExtractedSnapshot, right: &ExtractedSnapshot) -> Option<PairKind> {
    if left
        .mlm_ids
        .iter()
        .any(|id| right.mlm_ids.iter().any(|other| id == other))
    {
        return Some(PairKind::Exact);
    }
    let fuzzy = left.mlm_ids.iter().any(|left_id| {
        right
            .mlm_ids
            .iter()
            .any(|right_id| one_digit_difference(left_id, right_id))
    });
    fuzzy
        .then(|| {
            identity_matches(&left.identity, &right.identity).then_some(PairKind::OcrTolerated)
        })
        .flatten()
}

fn one_digit_difference(left: &str, right: &str) -> bool {
    let left = left.strip_prefix("MLM").unwrap_or(left);
    let right = right.strip_prefix("MLM").unwrap_or(right);
    if left.len() != right.len() || left.is_empty() {
        return false;
    }
    left.chars()
        .zip(right.chars())
        .filter(|(left, right)| left != right)
        .count()
        == 1
        && left.chars().all(|character| character.is_ascii_digit())
        && right.chars().all(|character| character.is_ascii_digit())
}

fn identity_matches(left: &Identity, right: &Identity) -> bool {
    let fields = [
        (&left.brand, &right.brand),
        (&left.title, &right.title),
        (&left.listing_time, &right.listing_time),
        (&left.first_leg_fee, &right.first_leg_fee),
    ];
    let mut compared = 0;
    for (left, right) in fields {
        if left.trim().is_empty() || right.trim().is_empty() {
            continue;
        }
        compared += 1;
        if comparable(left) != comparable(right) {
            return false;
        }
    }
    compared >= 2
}

fn comparable(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn build_link_result(number: usize, mut group: SnapshotGroup) -> MlmWatchLinkResult {
    group.snapshots.sort_by(compare_snapshots);
    let previous_snapshot = (group.snapshots.len() >= 2).then(|| group.snapshots[0].clone());
    let current_snapshot = group.snapshots.last().cloned();
    let display_id = display_mlm_id(previous_snapshot.as_ref(), current_snapshot.as_ref());
    let status = if previous_snapshot.is_some() {
        "paired"
    } else {
        "single"
    };
    let pair_note = match (previous_snapshot.is_some(), group.pair_kind) {
        (false, _) => "仅单期数据，无法做前后对比".into(),
        (true, PairKind::Exact) => "按相同 MLM 编号配对".into(),
        (true, PairKind::OcrTolerated) => "MLM 编号相差 1 位且身份属性一致，按 OCR 误差配对".into(),
        (true, PairKind::Single) => "按输入顺序配对".into(),
    };
    let previous = previous_snapshot.as_ref().map(period_view);
    let current = current_snapshot.as_ref().map(period_view);
    let mut warnings = Vec::new();
    if group.snapshots.len() > 2 {
        warnings.push("识别到超过两期数据，已使用最旧版本作为前期、最新版本作为现期".into());
    }
    if let Some(snapshot) = current_snapshot.as_ref() {
        warnings.extend(snapshot.notes.iter().cloned());
    }
    for (label, value) in [
        (
            "现期 7 天销量",
            current.as_ref().and_then(|item| item.sales_7d).is_some(),
        ),
        (
            "现期 30 天销量",
            current.as_ref().and_then(|item| item.sales_30d).is_some(),
        ),
        (
            "现期折后价",
            current.as_ref().and_then(|item| item.price_mxn).is_some(),
        ),
    ] {
        if !value {
            warnings.push(format!("{label}未识别，请补充清晰截图或链接"));
        }
    }
    if previous.is_some() {
        for (label, value) in [
            (
                "前期 7 天销量",
                previous.as_ref().and_then(|item| item.sales_7d).is_some(),
            ),
            (
                "前期 30 天销量",
                previous.as_ref().and_then(|item| item.sales_30d).is_some(),
            ),
            (
                "前期折后价",
                previous.as_ref().and_then(|item| item.price_mxn).is_some(),
            ),
        ] {
            if !value {
                warnings.push(format!("{label}未识别，无法完成完整前后对比"));
            }
        }
    }
    let data_complete = current.as_ref().is_some_and(|item| {
        item.sales_7d.is_some() && item.sales_30d.is_some() && item.price_mxn.is_some()
    }) && previous.as_ref().is_none_or(|item| {
        item.sales_7d.is_some() && item.sales_30d.is_some() && item.price_mxn.is_some()
    });
    MlmWatchLinkResult {
        link_number: number,
        mlm_id: display_id,
        status: status.into(),
        pair_note,
        trend: link_trend(previous.as_ref(), current.as_ref()),
        data_complete,
        previous,
        current,
        warnings,
    }
}

fn compare_snapshots(left: &ExtractedSnapshot, right: &ExtractedSnapshot) -> Ordering {
    match (
        version_key(&left.plugin_version),
        version_key(&right.plugin_version),
    ) {
        (Some(left_version), Some(right_version)) => left_version
            .cmp(&right_version)
            .then_with(|| left.sequence.cmp(&right.sequence)),
        _ => left.sequence.cmp(&right.sequence),
    }
}

fn version_key(value: &str) -> Option<(u32, u32, u32)> {
    let value = value
        .strip_prefix('V')
        .or_else(|| value.strip_prefix('v'))?;
    let mut parts = value.split('.').map(|part| part.parse::<u32>().ok());
    Some((
        parts.next()??,
        parts.next().unwrap_or(Some(0))?,
        parts.next().unwrap_or(Some(0))?,
    ))
}

fn period_view(snapshot: &ExtractedSnapshot) -> MlmWatchPeriod {
    MlmWatchPeriod {
        mlm_id: snapshot
            .mlm_ids
            .first()
            .cloned()
            .unwrap_or_else(|| "未识别".into()),
        plugin_version: snapshot.plugin_version.clone(),
        source: snapshot.source.clone(),
        sales_7d: snapshot.sales_7d,
        sales_30d: snapshot.sales_30d,
        price_mxn: snapshot.price_mxn,
    }
}

fn display_mlm_id(
    previous: Option<&ExtractedSnapshot>,
    current: Option<&ExtractedSnapshot>,
) -> String {
    if let (Some(previous), Some(current)) = (previous, current)
        && let Some(common) = previous
            .mlm_ids
            .iter()
            .find(|id| current.mlm_ids.iter().any(|other| other == *id))
    {
        return common.clone();
    }
    current
        .or(previous)
        .and_then(|snapshot| snapshot.mlm_ids.first().cloned())
        .unwrap_or_else(|| "未识别".into())
}

fn link_trend(previous: Option<&MlmWatchPeriod>, current: Option<&MlmWatchPeriod>) -> String {
    let Some(previous) = previous else {
        return "平稳".into();
    };
    let Some(current) = current else {
        return "平稳".into();
    };
    let changes = [
        ratio(previous.sales_7d, current.sales_7d),
        ratio(previous.sales_30d, current.sales_30d),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    if changes.iter().any(|change| *change < -0.05) {
        "下降".into()
    } else if changes.len() >= 2 && changes.iter().all(|change| *change > 0.05) {
        "上升".into()
    } else {
        "平稳".into()
    }
}

fn determine_overall_trend(results: &[MlmWatchLinkResult]) -> String {
    let changes = results
        .iter()
        .filter_map(|item| {
            let previous = item.previous.as_ref()?;
            let current = item.current.as_ref()?;
            Some([
                ratio(previous.sales_7d, current.sales_7d),
                ratio(previous.sales_30d, current.sales_30d),
            ])
        })
        .flatten()
        .flatten()
        .collect::<Vec<_>>();
    if changes.is_empty() {
        return "平稳".into();
    }
    if changes.iter().any(|change| *change < -0.05) {
        return "下降".into();
    }
    if changes.len() >= 2 && changes.iter().all(|change| *change > 0.05) {
        return "上升".into();
    }
    "平稳".into()
}

fn ratio(previous: Option<i64>, current: Option<i64>) -> Option<f64> {
    let previous = previous? as f64;
    let current = current? as f64;
    if previous == 0.0 {
        return (current > 0.0).then_some(1.0);
    }
    Some((current - previous) / previous)
}

fn choose_benchmark(results: &[MlmWatchLinkResult]) -> Option<usize> {
    results
        .iter()
        .filter(|item| {
            item.current
                .as_ref()
                .is_some_and(|current| current.sales_7d.is_some() || current.sales_30d.is_some())
        })
        .max_by(|left, right| {
            benchmark_scale(left)
                .cmp(&benchmark_scale(right))
                .then_with(|| {
                    benchmark_retention(left)
                        .partial_cmp(&benchmark_retention(right))
                        .unwrap_or(Ordering::Equal)
                })
                .then_with(|| benchmark_recent_sales(left).cmp(&benchmark_recent_sales(right)))
        })
        .map(|item| item.link_number)
}

fn benchmark_scale(item: &MlmWatchLinkResult) -> i64 {
    item.current
        .as_ref()
        .map(|current| current.sales_7d.unwrap_or(0) + current.sales_30d.unwrap_or(0))
        .unwrap_or_default()
}

fn benchmark_recent_sales(item: &MlmWatchLinkResult) -> i64 {
    item.current
        .as_ref()
        .and_then(|current| current.sales_7d)
        .unwrap_or_default()
}

fn benchmark_retention(item: &MlmWatchLinkResult) -> f64 {
    let Some(previous) = item.previous.as_ref() else {
        return 0.0;
    };
    let Some(current) = item.current.as_ref() else {
        return 0.0;
    };
    let ratios = [
        ratio(previous.sales_7d, current.sales_7d),
        ratio(previous.sales_30d, current.sales_30d),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    if ratios.is_empty() {
        0.0
    } else {
        ratios.iter().sum::<f64>() / ratios.len() as f64
    }
}

fn build_report(
    report_date: &str,
    benchmark: Option<usize>,
    overall_trend: &str,
    results: &[MlmWatchLinkResult],
) -> String {
    let benchmark_text = benchmark
        .map(|number| format!("对标第{number}条链接表现最佳"))
        .unwrap_or_else(|| "暂无法确立有效对标链接".into());
    let sales = results
        .iter()
        .map(format_sales_sentence)
        .collect::<Vec<_>>()
        .join("；");
    let prices = results
        .iter()
        .map(format_price_sentence)
        .collect::<Vec<_>>()
        .join("；");
    format!(
        "{report_date}更新-综合来看，{benchmark_text}。整体走势呈{overall_trend}态势。{sales}。\n\n价格方面，{prices}。"
    )
}

fn format_sales_sentence(item: &MlmWatchLinkResult) -> String {
    let Some(current) = item.current.as_ref() else {
        return format!("第{}条链接暂无现期销量数据", item.link_number);
    };
    let Some(previous) = item.previous.as_ref() else {
        return format!(
            "第{}条链接仅单期数据，当前7天销量为{}单、30天销量为{}单",
            item.link_number,
            format_sales(current.sales_7d),
            format_sales(current.sales_30d)
        );
    };
    format!(
        "第{}条链接{}，{}",
        item.link_number,
        format_sales_change("7天销量", previous.sales_7d, current.sales_7d),
        format_sales_change("30天销量", previous.sales_30d, current.sales_30d)
    )
}

fn format_sales_change(label: &str, previous: Option<i64>, current: Option<i64>) -> String {
    match (previous, current) {
        (Some(previous), Some(current)) if previous == current => {
            format!("{label}维持在{current}单")
        }
        (Some(previous), Some(current)) if current > previous => {
            format!("{label}由前期的{previous}单增至现期的{current}单")
        }
        (Some(previous), Some(current)) => {
            format!("{label}由前期的{previous}单降至现期的{current}单")
        }
        (None, Some(current)) => format!("{label}前期缺失、现期为{current}单"),
        (Some(previous), None) => format!("{label}前期为{previous}单、现期缺失"),
        (None, None) => format!("{label}数据缺失"),
    }
}

fn format_price_sentence(item: &MlmWatchLinkResult) -> String {
    let Some(current) = item.current.as_ref() else {
        return format!("第{}条链接暂无折后价格数据", item.link_number);
    };
    let Some(current_price) = current.price_mxn else {
        return format!("第{}条链接折后价格数据缺失", item.link_number);
    };
    let Some(previous) = item.previous.as_ref() else {
        return format!(
            "第{}条链接当前折后价格为{}比索（仅单期数据，无法做前后对比）",
            item.link_number,
            format_price(current_price)
        );
    };
    match previous.price_mxn {
        Some(previous_price) if (previous_price - current_price).abs() < 0.005 => {
            format!(
                "第{}条链接价格维持在{}比索",
                item.link_number,
                format_price(current_price)
            )
        }
        Some(previous_price) if current_price > previous_price => format!(
            "第{}条链接价格由前期{}比索涨至现价{}比索",
            item.link_number,
            format_price(previous_price),
            format_price(current_price)
        ),
        Some(previous_price) => format!(
            "第{}条链接价格由前期{}比索降至现价{}比索",
            item.link_number,
            format_price(previous_price),
            format_price(current_price)
        ),
        None => format!(
            "第{}条链接前期价格缺失，现价为{}比索",
            item.link_number,
            format_price(current_price)
        ),
    }
}

fn format_sales(value: Option<i64>) -> String {
    value
        .map(|value| value.to_string())
        .unwrap_or_else(|| "数据缺失".into())
}

fn format_price(value: f64) -> String {
    format!("{value:.2}")
}

fn beijing_date_label() -> String {
    let offset = FixedOffset::east_opt(8 * 60 * 60).expect("valid Beijing timezone");
    let now = Utc::now().with_timezone(&offset);
    format!("{}.{}", now.month(), now.day())
}

fn value_text(value: &Value) -> String {
    match value {
        Value::String(value) => value.trim().to_string(),
        Value::Number(value) => value.to_string(),
        Value::Array(values) => values
            .iter()
            .filter_map(|value| value_text(value).into())
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

fn parse_integer(value: &Value) -> Option<i64> {
    if let Some(integer) = value.as_i64() {
        return (integer >= 0).then_some(integer);
    }
    let normalized;
    let value = if let Some(text) = value.as_str() {
        // Plugin counts may include a parenthesized secondary metric, e.g. 24(3).
        let pattern = regex::Regex::new(
            r"(?i)^([0-9][0-9., \x{00a0}]*)(?:\([0-9]+\))?\s*(?:单|件|unidades|ventas)?$",
        )
        .ok()?;
        let captures = pattern.captures(text.trim())?;
        normalized = Value::String(captures.get(1)?.as_str().trim().to_string());
        &normalized
    } else {
        value
    };
    parse_decimal(value)
        .filter(|number| number.fract() == 0.0 && *number < i64::MAX as f64)
        .map(|number| number as i64)
}

fn parse_decimal(value: &Value) -> Option<f64> {
    if let Some(number) = value.as_f64() {
        return (number.is_finite() && number >= 0.0).then_some(number);
    }
    let raw = value.as_str()?.trim().to_uppercase();
    let text = raw
        .trim_start_matches("MXN")
        .trim_start_matches("MX$")
        .trim_start_matches('$')
        .trim()
        .trim_end_matches("MXN")
        .trim();
    let matches =
        |pattern: &str| regex::Regex::new(pattern).is_ok_and(|regex| regex.is_match(text));
    let normalized = if matches(r"^\d{1,3}(,\d{3})+(\.\d+)?$") {
        text.replace(',', "")
    } else if matches(r"^\d{1,3}(\.\d{3})+,\d+$") {
        text.replace('.', "").replace(',', ".")
    } else if matches(r"^\d{1,3}([ \x{00a0}]\d{3})+([.,]\d{1,2})?$") {
        text.replace([' ', '\u{00a0}'], "").replace(',', ".")
    } else if matches(r"^\d+(\.\d+)?$") {
        text.to_string()
    } else if matches(r"^\d+,\d{1,2}$") {
        text.replace(',', ".")
    } else {
        return None;
    };
    normalized
        .parse::<f64>()
        .ok()
        .filter(|number| number.is_finite() && *number >= 0.0)
}

fn first_nonempty(primary: &str, fallback: &str) -> String {
    if primary.trim().is_empty() {
        fallback.trim().to_string()
    } else {
        primary.trim().to_string()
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
        .unwrap_or(trimmed);
    let without_fence = without_fence
        .strip_suffix("```")
        .unwrap_or(without_fence)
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

fn chat_completions_endpoint(model_url: &str) -> String {
    let base = model_url.trim_end_matches('/');
    if base.ends_with("/chat/completions") {
        base.to_string()
    } else {
        format!("{base}/chat/completions")
    }
}

fn shorten(value: &str, max_chars: usize) -> String {
    let mut result = value.chars().take(max_chars).collect::<String>();
    if value.chars().count() > max_chars {
        result.push('…');
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(
        ids: &[&str],
        version: &str,
        sequence: usize,
        sales_7d: i64,
        sales_30d: i64,
        price: f64,
    ) -> ExtractedSnapshot {
        ExtractedSnapshot {
            mlm_ids: ids.iter().map(|id| (*id).into()).collect(),
            plugin_version: version.into(),
            source: format!("截图-{sequence}"),
            sequence,
            is_screenshot: true,
            sales_7d: Some(sales_7d),
            sales_30d: Some(sales_30d),
            price_mxn: Some(price),
            identity: Identity {
                brand: "Kemei".into(),
                title: "Cortadora De Cabello Negro".into(),
                listing_time: "2022-11-20".into(),
                first_leg_fee: "4.322".into(),
            },
            notes: Vec::new(),
        }
    }

    #[test]
    fn pairs_by_shared_mlm_id_and_uses_plugin_version_order() {
        let groups = pair_snapshots(vec![
            snapshot(&["MLM100000001"], "V2.5.8", 2, 20, 67, 338.0),
            snapshot(&["MLM100000001"], "V2.5.6", 1, 24, 122, 319.18),
        ]);
        assert_eq!(groups.len(), 1);
        let result = build_link_result(1, groups.into_iter().next().unwrap());
        assert_eq!(result.pair_note, "按相同 MLM 编号配对");
        assert_eq!(result.previous.unwrap().sales_7d, Some(24));
        assert_eq!(result.current.unwrap().sales_7d, Some(20));
    }

    #[test]
    fn tolerates_one_digit_mlm_ocr_error_when_identity_matches() {
        let groups = pair_snapshots(vec![
            snapshot(&["MLM100000001"], "V2.5.6", 1, 10, 20, 300.0),
            snapshot(&["MLM100000002"], "V2.5.8", 2, 12, 25, 305.0),
        ]);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].pair_kind, PairKind::OcrTolerated);
    }

    #[test]
    fn does_not_pair_different_ids_without_identity_match() {
        let mut right = snapshot(&["MLM100000002"], "V2.5.8", 2, 12, 25, 305.0);
        right.identity.title = "Different Product".into();
        let groups = pair_snapshots(vec![
            snapshot(&["MLM100000001"], "V2.5.6", 1, 10, 20, 300.0),
            right,
        ]);
        assert_eq!(groups.len(), 2);
    }

    #[test]
    fn report_has_required_two_paragraph_structure_and_single_period_note() {
        let result = MlmWatchLinkResult {
            link_number: 1,
            mlm_id: "MLM100000001".into(),
            status: "single".into(),
            pair_note: "仅单期数据，无法做前后对比".into(),
            trend: "平稳".into(),
            data_complete: true,
            previous: None,
            current: Some(MlmWatchPeriod {
                mlm_id: "MLM100000001".into(),
                plugin_version: "V2.5.8".into(),
                source: "截图".into(),
                sales_7d: Some(8),
                sales_30d: Some(30),
                price_mxn: Some(199.9),
            }),
            warnings: Vec::new(),
        };
        let report = build_report("9.3", Some(1), "平稳", &[result]);
        assert!(
            report.starts_with("9.3更新-综合来看，对标第1条链接表现最佳。整体走势呈平稳态势。")
        );
        assert!(report.contains("仅单期数据，当前7天销量为8单、30天销量为30单"));
        assert!(report.contains("199.90比索（仅单期数据，无法做前后对比）"));
        assert_eq!(report.matches("\n\n").count(), 1);
    }

    #[test]
    fn overall_downtrend_and_benchmark_prefer_current_sales_scale() {
        let links = vec![
            MlmWatchLinkResult {
                link_number: 1,
                mlm_id: "MLM100000001".into(),
                status: "paired".into(),
                pair_note: "按相同 MLM 编号配对".into(),
                trend: "下降".into(),
                data_complete: true,
                previous: Some(MlmWatchPeriod {
                    mlm_id: "MLM100000001".into(),
                    plugin_version: "V2.5.6".into(),
                    source: "前期".into(),
                    sales_7d: Some(50),
                    sales_30d: Some(100),
                    price_mxn: Some(300.0),
                }),
                current: Some(MlmWatchPeriod {
                    mlm_id: "MLM100000001".into(),
                    plugin_version: "V2.5.8".into(),
                    source: "现期".into(),
                    sales_7d: Some(40),
                    sales_30d: Some(90),
                    price_mxn: Some(300.0),
                }),
                warnings: Vec::new(),
            },
            MlmWatchLinkResult {
                link_number: 2,
                mlm_id: "MLM100000002".into(),
                status: "paired".into(),
                pair_note: "按相同 MLM 编号配对".into(),
                trend: "下降".into(),
                data_complete: true,
                previous: Some(MlmWatchPeriod {
                    mlm_id: "MLM100000002".into(),
                    plugin_version: "V2.5.6".into(),
                    source: "前期".into(),
                    sales_7d: Some(20),
                    sales_30d: Some(40),
                    price_mxn: Some(200.0),
                }),
                current: Some(MlmWatchPeriod {
                    mlm_id: "MLM100000002".into(),
                    plugin_version: "V2.5.8".into(),
                    source: "现期".into(),
                    sales_7d: Some(10),
                    sales_30d: Some(20),
                    price_mxn: Some(190.0),
                }),
                warnings: Vec::new(),
            },
        ];
        assert_eq!(determine_overall_trend(&links), "下降");
        assert_eq!(choose_benchmark(&links), Some(1));
    }

    #[test]
    fn parses_plugin_version_and_mlm_ids_from_text() {
        assert_eq!(extract_version("套餐：尊享版 版本 V2.5.8"), "V2.5.8");
        assert_eq!(
            extract_mlm_ids("MLM1000000001(MLM1000000002)"),
            vec!["MLM1000000001", "MLM1000000002"]
        );
        assert_eq!(
            extract_mlm_ids("https://articulo.mercadolibre.com.mx/MLM-1000000003-_JM"),
            vec!["MLM1000000003"]
        );
    }

    #[test]
    fn only_adjacent_screenshot_records_are_paired() {
        let mut middle = snapshot(&["MLM200000001"], "V2.5.7", 2, 8, 16, 100.0);
        middle.is_screenshot = false;
        let groups = pair_snapshots(vec![
            snapshot(&["MLM100000001"], "V2.5.6", 1, 10, 20, 100.0),
            middle,
            snapshot(&["MLM100000001"], "V2.5.8", 3, 12, 24, 105.0),
        ]);
        assert_eq!(groups.len(), 3);
        assert!(groups.iter().all(|group| group.snapshots.len() == 1));
    }

    #[test]
    fn parses_grouped_numbers_without_silently_changing_values() {
        for (raw, expected) in [
            ("MX$ 1,234.56", 1234.56),
            ("1.234,56 MXN", 1234.56),
            ("1,234", 1234.0),
            ("12,50", 12.5),
            ("1 234.50", 1234.5),
        ] {
            assert_eq!(parse_decimal(&json!(raw)), Some(expected), "{raw}");
        }
        for raw in ["-12", "1,2,3", "12-20", "100+", "20%", "unknown", "1 2"] {
            assert_eq!(parse_decimal(&json!(raw)), None, "{raw}");
        }
        assert_eq!(parse_integer(&json!("1.5")), None);
        assert_eq!(parse_integer(&json!("1,234")), Some(1234));
        assert_eq!(parse_integer(&json!(1e25)), None);
    }

    #[test]
    fn parses_structured_snapshot_metrics_and_normalizes_price() {
        let parsed = parse_snapshot(
            json!({
                "snapshot": {
                    "mlm_id": "MLM-1000000004",
                    "seven_day_sales": "24(3)",
                    "thirty_day_sales": "122 单",
                    "discounted_price_mxn": "$338.00 MXN",
                    "plugin_version": "V2.5.8"
                }
            }),
            "image.png",
            2,
            true,
        )
        .expect("structured snapshot should parse");
        assert_eq!(parsed.mlm_ids, vec!["MLM1000000004"]);
        assert_eq!(parsed.sales_7d, Some(24));
        assert_eq!(parsed.sales_30d, Some(122));
        assert_eq!(parsed.price_mxn, Some(338.0));
        assert_eq!(parsed.plugin_version, "V2.5.8");
    }

    #[tokio::test]
    async fn expired_tasks_are_unavailable_without_new_submissions() {
        let manager = MlmWatchTaskManager::new(1);
        manager.inner.tasks.write().await.insert(
            "expired".into(),
            retention_record("expired", "completed", "2020-01-01T00:00:00Z"),
        );
        assert!(manager.get("alice", "expired").await.is_none());
        assert!(manager.list("alice").await.is_empty());
        assert!(manager.inner.tasks.read().await.is_empty());
    }

    fn retention_record(id: &str, status: &str, finished: &str) -> MlmWatchTaskRecord {
        MlmWatchTaskRecord {
            account: "alice".into(),
            id: id.into(),
            status: status.into(),
            screenshot_count: 1,
            created_at: "2020-01-01T00:00:00Z".into(),
            started_at: None,
            finished_at: Some(finished.into()),
            error: None,
            result: None,
        }
    }

    #[test]
    fn retention_uses_completion_time_and_exact_24_hour_boundary() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-09-10T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let mut tasks = HashMap::new();
        for (id, status, finished) in [
            ("before", "completed", "2026-09-09T00:00:00.001Z"),
            ("boundary", "completed", "2026-09-09T08:00:00+08:00"),
            ("old-failure", "failed", "2026-09-08T00:00:00Z"),
            ("recent", "completed", "2026-09-09T23:00:00Z"),
            ("queued", "queued", "2020-01-01T00:00:00Z"),
            ("running", "running", "2020-01-01T00:00:00Z"),
        ] {
            tasks.insert(id.into(), retention_record(id, status, finished));
        }
        prune_expired_tasks(&mut tasks, now);
        assert_eq!(tasks.len(), 4);
        for id in ["before", "recent", "queued", "running"] {
            assert!(tasks.contains_key(id));
        }
        assert!(!tasks.contains_key("boundary"));
        assert!(!tasks.contains_key("old-failure"));
    }

    #[tokio::test]
    async fn task_manager_keeps_task_results_isolated_by_account() {
        let manager = MlmWatchTaskManager::new(1);
        let result = MlmWatchResult {
            analyzed_at: "2026-09-03T00:00:00Z".into(),
            report_date: "9.3".into(),
            benchmark_link_number: None,
            overall_trend: "平稳".into(),
            links: Vec::new(),
            report: "报告".into(),
            warnings: Vec::new(),
            source_issues: Vec::new(),
            queue: MlmWatchQueueSummary {
                max_tasks: MAX_LINKS,
                concurrency: 1,
                queued_tasks: 0,
            },
        };
        let mut tasks = manager.inner.tasks.write().await;
        tasks.insert(
            "alice-task".into(),
            MlmWatchTaskRecord {
                account: "alice".into(),
                id: "alice-task".into(),
                status: "completed".into(),
                screenshot_count: 2,
                created_at: "2026-09-03T00:00:00Z".into(),
                started_at: Some("2026-09-03T00:00:01Z".into()),
                finished_at: Some(Utc::now().to_rfc3339()),
                error: None,
                result: Some(result),
            },
        );
        drop(tasks);

        assert_eq!(manager.list("alice").await.len(), 1);
        assert!(manager.list("bob").await.is_empty());
        assert!(manager.get("bob", "alice-task").await.is_none());
        assert!(
            manager
                .get("alice", "alice-task")
                .await
                .unwrap()
                .result
                .is_some()
        );
    }
}
