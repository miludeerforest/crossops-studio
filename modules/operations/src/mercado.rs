use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use anyhow::{Context, bail};
use regex::Regex;
use reqwest::Client as HttpClient;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    ai::AiConcurrency,
    config::{AiConfig, AppConfig},
    hsciq,
};

const MAX_INPUTS: usize = 30;
const MAX_INPUT_LENGTH: usize = 600;
const MAX_URL_INPUT_LENGTH: usize = 4096;
const MAX_TITLE_LENGTH: usize = 60;
const TARGET_TITLE_MIN: usize = 55;

const SPANISH_STOPWORDS: &[&str] = &[
    "a", "al", "con", "como", "de", "del", "el", "en", "la", "las", "los", "para", "por", "sin",
    "un", "una", "y",
];

const REMOVED_TERMS: &[&str] = &[
    "yetone",
    "vgr",
    "v-660",
    "oster",
    "beaowink",
    "momovida",
    "spiderman",
    "marvel",
];

const FLAGGED_TERMS: &[(&str, &str)] = &[
    ("spiderman", "疑似侵权品牌/角色"),
    ("marvel", "疑似侵权品牌/角色"),
    ("pistola", "武器相关词"),
    ("arma", "武器相关词"),
    ("gun", "武器相关词"),
    ("weapon", "武器相关词"),
    ("medical", "医疗相关词"),
    ("medico", "医疗相关词"),
    ("medicina", "医疗相关词"),
    ("jeringa", "医疗器械相关词"),
    ("laser", "激光相关词，需人工复核"),
    ("láser", "激光相关词，需人工复核"),
];

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct MercadoCustomSpecs {
    #[serde(default)]
    pub capacity: String,
    #[serde(default)]
    pub material: String,
    #[serde(default)]
    pub color: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MercadoAnalyzeInput {
    pub inputs: Vec<String>,
    #[serde(default)]
    pub custom_specs: MercadoCustomSpecs,
}

#[derive(Debug, Clone, Serialize)]
pub struct NormalizedInput {
    pub source: String,
    pub input_type: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct MercadoKeyword {
    pub term: String,
    pub term_cn: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct MercadoTitle {
    pub plan: String,
    pub title_es: String,
    pub title_cn: String,
    pub char_count: usize,
    pub target_met: bool,
    pub valid: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TechnicalAttribute {
    pub key_es: String,
    pub key_cn: String,
    pub value_es: String,
    pub value_cn: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct MercadoCustoms {
    pub hs_code: String,
    pub name_cn: String,
    pub name_en: String,
    pub material: String,
    pub material_cn: String,
    pub purpose: String,
    pub regulatory: String,
    pub inspection: String,
    pub verified: bool,
    pub qualified_for_common_goods: bool,
    pub source: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ComplianceSummary {
    pub risk_level: String,
    pub removed_terms: Vec<String>,
    pub flagged_terms: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MercadoAnalyzeResult {
    pub normalized_inputs: Vec<NormalizedInput>,
    pub extracted_keywords: Vec<MercadoKeyword>,
    pub titles: Vec<MercadoTitle>,
    pub ean13: String,
    pub ficha_tecnica: Vec<TechnicalAttribute>,
    pub description_es: String,
    pub description_cn: String,
    pub customs: MercadoCustoms,
    pub compliance: ComplianceSummary,
    pub warnings: Vec<String>,
    pub copy_text: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct AiDraft {
    #[serde(default)]
    extracted_keywords: Vec<AiKeyword>,
    #[serde(default)]
    titles: Vec<AiTitle>,
    #[serde(default, alias = "technical_sheet")]
    ficha_tecnica: Vec<TechnicalAttribute>,
    #[serde(default)]
    description_es: String,
    #[serde(default)]
    description_cn: String,
    #[serde(default)]
    customs: AiCustoms,
    #[serde(default)]
    warnings: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct AiKeyword {
    #[serde(default)]
    term: String,
    #[serde(default)]
    term_cn: String,
    #[serde(default, alias = "category")]
    kind: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct AiTitle {
    #[serde(default)]
    plan: String,
    #[serde(default)]
    title_es: String,
    #[serde(default)]
    title_cn: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct AiCustoms {
    #[serde(default, alias = "hs_code_candidate")]
    hs_code: String,
    #[serde(default)]
    name_cn: String,
    #[serde(default)]
    name_en: String,
    #[serde(default)]
    material: String,
    #[serde(default)]
    material_cn: String,
    #[serde(default)]
    purpose: String,
}

#[derive(Debug, Clone)]
struct KeywordStat {
    term: String,
    count: usize,
    first_position: usize,
    token_count: usize,
}

pub async fn analyze(
    config: &AppConfig,
    ai_config: &AiConfig,
    concurrency: &AiConcurrency,
    account: &str,
    input: MercadoAnalyzeInput,
) -> anyhow::Result<MercadoAnalyzeResult> {
    let normalized_inputs = normalize_inputs(&input.inputs)?;
    let compliance = analyze_compliance(&normalized_inputs);
    let extracted_keywords = extract_keywords(&normalized_inputs);
    let mut result = fallback_result(&normalized_inputs, &extracted_keywords, &input.custom_specs);

    match infer_assets(
        ai_config,
        concurrency,
        account,
        &normalized_inputs,
        &extracted_keywords,
        &input.custom_specs,
    )
    .await
    {
        Ok(draft) => apply_ai_draft(&mut result, draft, &input.custom_specs),
        Err(error) if crate::ai::is_concurrency_error(&error) => return Err(error),
        Err(error) => result.warnings.push(format!(
            "AI 资产生成暂不可用，已保留规则解析结果：{}",
            truncate(&error.to_string(), 180)
        )),
    }

    result.compliance = compliance;
    if config.hsciq_rpc_url.is_empty() {
        result
            .warnings
            .push("未连接 HSCIQ，报关编码仅为候选。".into());
    } else {
        verify_customs(config, &mut result.customs, &mut result.warnings).await;
    }
    result.ean13 = generate_mx_ean13();
    result.copy_text = build_copy_text(&result);
    Ok(result)
}

fn normalize_inputs(inputs: &[String]) -> anyhow::Result<Vec<NormalizedInput>> {
    let values = merge_wrapped_url_inputs(inputs);
    if values.is_empty() {
        bail!("至少输入一个美客多链接或竞品标题");
    }
    if values.len() > MAX_INPUTS {
        bail!("单次最多处理 {MAX_INPUTS} 条链接或标题");
    }

    values
        .into_iter()
        .map(|source| {
            let source_length = source.chars().count();
            if (is_http_url(&source) && source_length > MAX_URL_INPUT_LENGTH)
                || (!is_http_url(&source) && source_length > MAX_INPUT_LENGTH)
            {
                let limit = if is_http_url(&source) { MAX_URL_INPUT_LENGTH } else { MAX_INPUT_LENGTH };
                bail!("单条输入不能超过 {limit} 个字符");
            }
            let extracted = extract_title_from_url_or_text(&source);
            if is_http_url(&source) && extracted == source {
                bail!("该链接无法提取商品标题，请复制商品完整标题，或提供带商品名称的完整链接；不会将网址当作商品标题分析");
            }
            let title = clean_title(&extracted);
            Ok(NormalizedInput {
                source: source.clone(),
                input_type: if is_http_url(&source) { "URL".into() } else { "标题".into() },
                title: if title.is_empty() { truncate(&source, MAX_INPUT_LENGTH) } else { title },
            })
        })
        .collect()
}

fn merge_wrapped_url_inputs(inputs: &[String]) -> Vec<String> {
    let mut values = Vec::new();
    let mut current_url: Option<String> = None;
    for raw in inputs {
        let value = raw.trim();
        if value.is_empty() {
            continue;
        }
        let compact = value
            .chars()
            .filter(|character| !character.is_whitespace())
            .collect::<String>();
        if is_http_url(&compact) {
            if let Some(url) = current_url.take() {
                values.push(url);
            }
            current_url = Some(compact);
        } else if let Some(url) = current_url.as_mut() {
            let is_fragment = compact.starts_with(['?', '&', '#', '='])
                || compact.contains(['&', '=', '%'])
                || (url.contains('?')
                    && url.rfind('=').unwrap_or(0) > url.rfind('&').unwrap_or(0)
                    && compact
                        .chars()
                        .all(|character| character.is_ascii_alphanumeric()));
            if is_fragment {
                url.push_str(&compact);
            } else {
                values.push(current_url.take().expect("current URL exists"));
                values.push(value.to_string());
            }
        } else {
            values.push(value.to_string());
        }
    }
    if let Some(url) = current_url {
        values.push(url);
    }
    values
}

fn extract_title_from_url_or_text(value: &str) -> String {
    let value = value.trim();
    let mlm_pattern = Regex::new(r"(?i)MLM-?\d+-(.+?)(?:-?_JM(?:[/?#].*)?|/p/|[?#]|$)").ok();
    if let Some(captures) = mlm_pattern
        .as_ref()
        .and_then(|pattern| pattern.captures(value))
        && let Some(slug) = captures.get(1)
    {
        return percent_decode(slug.as_str()).replace('-', " ");
    }
    let path_pattern = Regex::new(r"(?i)/([a-zA-Z0-9%\-]+?)/p/").ok();
    if let Some(captures) = path_pattern
        .as_ref()
        .and_then(|pattern| pattern.captures(value))
        && let Some(slug) = captures.get(1)
    {
        return percent_decode(slug.as_str()).replace('-', " ");
    }
    value.to_string()
}

fn clean_title(value: &str) -> String {
    let mut text = percent_decode(value)
        .replace(['-', '_'], " ")
        .replace("  ", " ");
    let suffix_pattern = Regex::new(r"(?i)\s+_?JM(?:\s|$).*").ok();
    if let Some(pattern) = suffix_pattern {
        text = pattern.replace(&text, "").into_owned();
    }
    let tokens = tokenize(&text)
        .into_iter()
        .filter(|token| !is_removed_token(token) && !is_flagged_token(token))
        .filter(|token| !is_model_token(token))
        .collect::<Vec<_>>();
    tokens.join(" ")
}

fn tokenize(value: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for character in value.chars() {
        if character.is_alphanumeric() || matches!(character, '%' | '.' | '×') {
            current.push(character);
        } else if !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = hex_value(bytes[index + 1]);
            let low = hex_value(bytes[index + 2]);
            if let (Some(high), Some(low)) = (high, low) {
                decoded.push(high * 16 + low);
                index += 3;
                continue;
            }
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn hex_value(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

fn is_http_url(value: &str) -> bool {
    value.starts_with("http://") || value.starts_with("https://")
}

fn analyze_compliance(inputs: &[NormalizedInput]) -> ComplianceSummary {
    let source = inputs
        .iter()
        .map(|input| format!("{} {}", input.source, input.title))
        .collect::<Vec<_>>()
        .join(" ");
    let comparable_source = comparable(&source);
    let removed_terms = REMOVED_TERMS
        .iter()
        .filter(|term| comparable_source.contains(&comparable(term)))
        .map(|term| (*term).to_string())
        .collect::<Vec<_>>();
    let flagged_terms = FLAGGED_TERMS
        .iter()
        .filter(|(term, _)| comparable_source.contains(&comparable(term)))
        .map(|(_, label)| (*label).to_string())
        .collect::<Vec<_>>();
    let mut warnings = Vec::new();
    if !removed_terms.is_empty() {
        warnings.push(format!(
            "已从标题候选中剔除竞品品牌或型号：{}。",
            removed_terms.join("、")
        ));
    }
    if !flagged_terms.is_empty() {
        warnings.push(
            "检测到侵权、高危或需许可证核实的词汇，不能通过改写标题规避真实合规义务。".into(),
        );
    } else {
        warnings.push("未命中预设高危词；发布前仍需核对商标、类目和平台政策。".into());
    }
    ComplianceSummary {
        risk_level: if flagged_terms.is_empty() {
            "clear".into()
        } else {
            "review".into()
        },
        removed_terms,
        flagged_terms,
        warnings,
    }
}

fn extract_keywords(inputs: &[NormalizedInput]) -> Vec<MercadoKeyword> {
    let mut stats: HashMap<String, KeywordStat> = HashMap::new();
    for (document_index, input) in inputs.iter().enumerate() {
        let tokens = tokenize(&input.title)
            .into_iter()
            .filter(|token| !is_stopword(token))
            .filter(|token| !is_removed_token(token) && !is_flagged_token(token))
            .collect::<Vec<_>>();
        let mut seen = HashSet::new();
        for size in (1..=3).rev() {
            if tokens.len() < size {
                continue;
            }
            for start in 0..=tokens.len() - size {
                let phrase = tokens[start..start + size].join(" ");
                let key = comparable(&phrase);
                if key.is_empty() || !seen.insert(key.clone()) {
                    continue;
                }
                let entry = stats.entry(key).or_insert_with(|| KeywordStat {
                    term: phrase.clone(),
                    count: 0,
                    first_position: start + document_index * 1000,
                    token_count: size,
                });
                entry.count += 1;
                entry.first_position = entry.first_position.min(start + document_index * 1000);
            }
        }
    }

    let required_count = if inputs.len() > 1 { 2 } else { 1 };
    let mut candidates = stats
        .into_values()
        .filter(|stat| stat.count >= required_count)
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        candidates = extract_single_document_fallback(inputs);
    }
    candidates.sort_by(|left, right| {
        right
            .count
            .cmp(&left.count)
            .then_with(|| right.token_count.cmp(&left.token_count))
            .then_with(|| left.first_position.cmp(&right.first_position))
    });

    let mut result = Vec::new();
    for stat in candidates.into_iter().take(24) {
        result.push(MercadoKeyword {
            term_cn: translate_term(&stat.term),
            kind: classify_keyword(&stat.term).into(),
            term: title_case_es(&stat.term),
            count: stat.count,
        });
    }
    result.sort_by(|left, right| {
        keyword_priority(&left.kind)
            .cmp(&keyword_priority(&right.kind))
            .then_with(|| right.count.cmp(&left.count))
    });
    result
}

fn extract_single_document_fallback(inputs: &[NormalizedInput]) -> Vec<KeywordStat> {
    let Some(input) = inputs.first() else {
        return Vec::new();
    };
    tokenize(&input.title)
        .into_iter()
        .enumerate()
        .filter(|(_, token)| !is_stopword(token))
        .map(|(index, token)| KeywordStat {
            term: token,
            count: 1,
            first_position: index,
            token_count: 1,
        })
        .collect()
}

fn is_stopword(value: &str) -> bool {
    SPANISH_STOPWORDS.contains(&comparable(value).as_str())
}

fn is_removed_token(value: &str) -> bool {
    let candidate = comparable(value);
    REMOVED_TERMS
        .iter()
        .any(|term| candidate == comparable(term) || candidate.contains(&comparable(term)))
}

fn is_flagged_token(value: &str) -> bool {
    let candidate = comparable(value);
    FLAGGED_TERMS
        .iter()
        .any(|(term, _)| candidate == comparable(term) || candidate.contains(&comparable(term)))
}

fn is_model_token(value: &str) -> bool {
    let has_digit = value.chars().any(|character| character.is_ascii_digit());
    let has_letter = value
        .chars()
        .any(|character| character.is_ascii_alphabetic());
    has_digit && has_letter && !is_spec_token(value) && value.chars().count() <= 14
}

fn is_spec_token(value: &str) -> bool {
    let lower = comparable(value);
    value.chars().any(|character| character.is_ascii_digit())
        && (lower.ends_with('w')
            || lower.ends_with('v')
            || lower.ends_with('l')
            || lower.ends_with("ml")
            || lower.ends_with("cm")
            || lower.ends_with('m')
            || lower.contains('x')
            || lower.contains('%'))
}

fn comparable(value: &str) -> String {
    value
        .to_lowercase()
        .replace(['á', 'à', 'ä', 'â'], "a")
        .replace(['é', 'è', 'ë', 'ê'], "e")
        .replace(['í', 'ì', 'ï', 'î'], "i")
        .replace(['ó', 'ò', 'ö', 'ô'], "o")
        .replace(['ú', 'ù', 'ü', 'û'], "u")
}

fn classify_keyword(value: &str) -> &'static str {
    let key = comparable(value);
    if value.chars().any(|character| character.is_ascii_digit()) {
        return "SPEC";
    }
    if contains_any(&key, &["perro", "mascota", "nino", "bebe", "cliente"]) {
        return "TARGET";
    }
    if contains_any(
        &key,
        &[
            "estetica", "canina", "hogar", "mesa", "playa", "cocina", "oficina",
        ],
    ) {
        return "SCENE";
    }
    if contains_any(
        &key,
        &[
            "acero",
            "inoxidable",
            "plastico",
            "metal",
            "madera",
            "vidrio",
            "algodon",
            "silicona",
        ],
    ) {
        return "ATTRIBUTE";
    }
    if contains_any(
        &key,
        &[
            "profesional",
            "electrico",
            "plegable",
            "doble",
            "portable",
            "industrial",
            "manual",
            "grande",
            "compacto",
        ],
    ) {
        return "MODIFIER";
    }
    "CORE_NOUN"
}

fn keyword_priority(kind: &str) -> usize {
    match kind {
        "CORE_NOUN" => 0,
        "MODIFIER" => 1,
        "ATTRIBUTE" => 2,
        "TARGET" => 3,
        "SCENE" => 4,
        "SPEC" => 5,
        _ => 6,
    }
}

fn contains_any(value: &str, patterns: &[&str]) -> bool {
    patterns.iter().any(|pattern| value.contains(pattern))
}

fn translate_term(value: &str) -> String {
    let key = comparable(value);
    let translations = [
        ("secadora", "吹风机"),
        ("perros mascotas", "宠物狗"),
        ("estetica canina", "宠物美容"),
        ("profesional", "专业级"),
        ("acero inoxidable", "不锈钢"),
        ("doble capa", "双层"),
        ("electrico", "电动"),
        ("plegable", "可折叠"),
        ("sombrilla", "遮阳伞"),
        ("playa", "海滩"),
        ("batidora", "搅拌机"),
        ("mano", "手持"),
        ("dispensador", "分配器"),
        ("agua", "饮水"),
    ];
    translations
        .iter()
        .find(|(term, _)| key.contains(term))
        .map(|(_, translated)| (*translated).into())
        .unwrap_or_default()
}

fn fallback_result(
    inputs: &[NormalizedInput],
    keywords: &[MercadoKeyword],
    specs: &MercadoCustomSpecs,
) -> MercadoAnalyzeResult {
    let titles = fallback_titles(keywords, specs);
    let core = keywords
        .iter()
        .find(|keyword| keyword.kind == "CORE_NOUN")
        .or_else(|| keywords.first());
    let core_es = core
        .map(|keyword| keyword.term.clone())
        .unwrap_or_else(|| "Producto".into());
    let core_cn = core
        .and_then(|keyword| (!keyword.term_cn.is_empty()).then_some(keyword.term_cn.clone()))
        .unwrap_or_else(|| "商品".into());
    let (material, material_cn) = material_pair(&specs.material);
    let purpose = purpose_from_keywords(keywords);
    let ficha_tecnica =
        fallback_technical_sheet(&core_es, &core_cn, &purpose, &material, &material_cn, specs);
    let customs = MercadoCustoms {
        hs_code: String::new(),
        name_cn: core_cn.clone(),
        name_en: core_es.clone(),
        material,
        material_cn,
        purpose: purpose.clone(),
        regulatory: "待核验".into(),
        inspection: "待核验".into(),
        verified: false,
        qualified_for_common_goods: false,
        source: "AI 候选，待 HSCIQ 核验".into(),
    };
    let titles_title = titles
        .first()
        .map(|title| title.title_es.clone())
        .unwrap_or_else(|| core_es.clone());
    MercadoAnalyzeResult {
        normalized_inputs: inputs.to_vec(),
        extracted_keywords: keywords.to_vec(),
        titles,
        ean13: String::new(),
        ficha_tecnica,
        description_es: format!(
            "{titles_title}. Solución práctica para uso diario. Verifica las especificaciones reales antes de publicar."
        ),
        description_cn: format!(
            "围绕“{core_cn}”生成的商品资料草案，请根据实物和实际规格复核后再发布。"
        ),
        customs,
        compliance: ComplianceSummary {
            risk_level: "clear".into(),
            removed_terms: Vec::new(),
            flagged_terms: Vec::new(),
            warnings: Vec::new(),
        },
        warnings: vec!["报关编码需要通过 HSCIQ 详情或人工资料进一步核验。".into()],
        copy_text: String::new(),
    }
}

fn fallback_titles(keywords: &[MercadoKeyword], specs: &MercadoCustomSpecs) -> Vec<MercadoTitle> {
    let ordered = [
        "CORE_NOUN",
        "MODIFIER",
        "ATTRIBUTE",
        "TARGET",
        "SCENE",
        "SPEC",
    ];
    let mut parts_a = Vec::new();
    let mut parts_b = Vec::new();
    for kind in ordered {
        parts_a.extend(
            keywords
                .iter()
                .filter(|keyword| keyword.kind == kind)
                .take(3)
                .map(|keyword| keyword.term.clone()),
        );
    }
    let alternative = [
        "CORE_NOUN",
        "TARGET",
        "ATTRIBUTE",
        "SPEC",
        "SCENE",
        "MODIFIER",
    ];
    for kind in alternative {
        parts_b.extend(
            keywords
                .iter()
                .filter(|keyword| keyword.kind == kind)
                .take(3)
                .map(|keyword| keyword.term.clone()),
        );
    }
    append_specs(&mut parts_a, specs);
    append_specs(&mut parts_b, specs);
    let title_a = build_title(&parts_a);
    let title_b = build_title(&parts_b);
    vec![
        title_option("A", &title_a, &translate_title(&title_a)),
        title_option("B", &title_b, &translate_title(&title_b)),
    ]
}

fn append_specs(parts: &mut Vec<String>, specs: &MercadoCustomSpecs) {
    for value in [&specs.capacity, &specs.material, &specs.color] {
        let value = value.trim();
        if !value.is_empty()
            && !parts
                .iter()
                .any(|part| comparable(part) == comparable(value))
        {
            parts.push(value.to_string());
        }
    }
}

fn build_title(parts: &[String]) -> String {
    let mut selected = Vec::new();
    let mut length = 0;
    for part in parts {
        let part = title_case_es(part);
        if part.is_empty()
            || selected
                .iter()
                .any(|item: &String| comparable(item) == comparable(&part))
        {
            continue;
        }
        let additional = part.chars().count() + usize::from(!selected.is_empty());
        if length + additional > MAX_TITLE_LENGTH {
            break;
        }
        selected.push(part);
        length += additional;
    }
    selected.join(" ")
}

fn title_option(plan: &str, title_es: &str, title_cn: &str) -> MercadoTitle {
    let char_count = title_es.chars().count();
    MercadoTitle {
        plan: plan.into(),
        title_es: title_es.into(),
        title_cn: title_cn.into(),
        char_count,
        target_met: (TARGET_TITLE_MIN..=MAX_TITLE_LENGTH).contains(&char_count),
        valid: char_count > 0 && char_count <= MAX_TITLE_LENGTH,
    }
}

fn title_case_es(value: &str) -> String {
    value
        .split_whitespace()
        .map(|word| {
            if word.chars().any(|character| character.is_ascii_digit()) {
                word.to_ascii_uppercase()
            } else {
                let mut chars = word.chars();
                let first = chars
                    .next()
                    .map(|character| character.to_uppercase().collect::<String>())
                    .unwrap_or_default();
                format!("{first}{}", chars.collect::<String>().to_lowercase())
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn translate_title(value: &str) -> String {
    let translated = value
        .split_whitespace()
        .filter_map(|word| {
            let translation = translate_term(word);
            (!translation.is_empty()).then_some(translation)
        })
        .collect::<Vec<_>>();
    if translated.is_empty() {
        "商品标题草案".into()
    } else {
        translated.join("")
    }
}

fn fallback_technical_sheet(
    core_es: &str,
    core_cn: &str,
    purpose: &str,
    material: &str,
    material_cn: &str,
    specs: &MercadoCustomSpecs,
) -> Vec<TechnicalAttribute> {
    let mut result = vec![TechnicalAttribute {
        key_es: "Producto principal".into(),
        key_cn: "核心产品".into(),
        value_es: core_es.into(),
        value_cn: core_cn.into(),
    }];
    if !specs.capacity.trim().is_empty() {
        result.push(TechnicalAttribute {
            key_es: "Capacidad".into(),
            key_cn: "容量".into(),
            value_es: specs.capacity.trim().into(),
            value_cn: specs.capacity.trim().into(),
        });
    }
    result.push(TechnicalAttribute {
        key_es: "Material".into(),
        key_cn: "材质".into(),
        value_es: material.into(),
        value_cn: material_cn.into(),
    });
    if !specs.color.trim().is_empty() {
        result.push(TechnicalAttribute {
            key_es: "Color".into(),
            key_cn: "颜色".into(),
            value_es: specs.color.trim().into(),
            value_cn: specs.color.trim().into(),
        });
    }
    result.push(TechnicalAttribute {
        key_es: "Uso".into(),
        key_cn: "用途".into(),
        value_es: purpose.into(),
        value_cn: purpose_cn(purpose),
    });
    result
}

fn purpose_from_keywords(keywords: &[MercadoKeyword]) -> String {
    let text = comparable(
        &keywords
            .iter()
            .map(|keyword| keyword.term.as_str())
            .collect::<Vec<_>>()
            .join(" "),
    );
    if contains_any(&text, &["perro", "mascota", "canina"]) {
        "Pet".into()
    } else if contains_any(&text, &["cocina", "batidora", "agua"]) {
        "Kitchen".into()
    } else if contains_any(&text, &["playa", "sombrilla"]) {
        "Outdoor".into()
    } else {
        "General".into()
    }
}

fn purpose_cn(value: &str) -> String {
    match value {
        "Pet" => "宠物使用".into(),
        "Kitchen" => "厨房使用".into(),
        "Outdoor" => "户外使用".into(),
        _ => "通用用途".into(),
    }
}

fn material_pair(value: &str) -> (String, String) {
    let key = comparable(value);
    if contains_any(
        &key,
        &["acero", "inoxidable", "steel", "metal", "aluminio", "iron"],
    ) {
        return ("Metal".into(), "金属".into());
    }
    if contains_any(&key, &["plastico", "plastic", "resina"]) {
        return ("Plastic".into(), "塑料".into());
    }
    if contains_any(&key, &["poliester", "polyester"]) {
        return ("Polyester".into(), "聚酯纤维".into());
    }
    if contains_any(&key, &["madera", "wood"]) {
        return ("Wood".into(), "木材".into());
    }
    if contains_any(&key, &["vidrio", "glass"]) {
        return ("Glass".into(), "玻璃".into());
    }
    if contains_any(&key, &["silicona", "silicone"]) {
        return ("Silicone".into(), "硅胶".into());
    }
    ("Unknown".into(), "未知".into())
}

async fn infer_assets(
    config: &AiConfig,
    concurrency: &AiConcurrency,
    account: &str,
    inputs: &[NormalizedInput],
    keywords: &[MercadoKeyword],
    specs: &MercadoCustomSpecs,
) -> anyhow::Result<AiDraft> {
    if config.model_url.trim().is_empty() || config.api_key.trim().is_empty() {
        bail!("未配置 OpenAI-compatible 大模型地址或 API Key");
    }
    let context = json!({
        "inputs": inputs.iter().map(|input| &input.title).collect::<Vec<_>>(),
        "custom_specs": specs,
        "extracted_keywords": keywords,
    });
    let prompt = format!(
        "你是精通墨西哥 Mercado Libre 的电商上架专家。请基于以下已清洗的竞品标题和规格，输出可直接供后台使用的 JSON。不要编造商品事实，不要保留竞品品牌、型号、侵权词或高危词，也不能通过改名规避监管。共同关键词应优先使用多个输入共同出现的核心词。西语标题必须使用墨西哥常见表达，语序为核心品类 + 功能/材质/属性 + 规格 + 使用场景；严格不超过 60 个字符，尽量达到 55-60 个字符。请生成 A、B 两套不同标题并准确翻译为中文，char_count 由字符数而非字节数计算。材质同时返回英文单词 material 和中文 material_cn；无法判断时使用 Unknown / 未知。报关 HS Code 只能作为候选，不能声称已核验。\n\n输入 JSON：{}\n\n只输出 JSON 对象，格式：{{\"extracted_keywords\":[{{\"term\":\"\",\"term_cn\":\"\",\"type\":\"CORE_NOUN|MODIFIER|ATTRIBUTE|TARGET|SCENE|SPEC\",\"count\":0}}],\"titles\":[{{\"plan\":\"A\",\"title_es\":\"\",\"title_cn\":\"\"}},{{\"plan\":\"B\",\"title_es\":\"\",\"title_cn\":\"\"}}],\"ficha_tecnica\":[{{\"key_es\":\"\",\"key_cn\":\"\",\"value_es\":\"\",\"value_cn\":\"\"}}],\"description_es\":\"\",\"description_cn\":\"\",\"customs\":{{\"hs_code\":\"\",\"name_cn\":\"\",\"name_en\":\"\",\"material\":\"\",\"material_cn\":\"\",\"purpose\":\"\"}},\"warnings\":[]}}",
        serde_json::to_string(&context)?
    );
    let endpoint = chat_completions_endpoint(&config.model_url);
    let _permit = concurrency.acquire(account).await?;
    let response = HttpClient::builder()
        .timeout(Duration::from_secs(90))
        .build()?
        .post(endpoint)
        .bearer_auth(config.api_key.trim())
        .json(&json!({
            "model": config.model_name,
            "temperature": 0.15,
            "max_tokens": 5000,
            "messages": [
                {"role": "system", "content": "你是 Mercado Libre Mexico 标题与合规资料助手，只返回合法 JSON。"},
                {"role": "user", "content": prompt}
            ]
        }))
        .send()
        .await
        .context("请求 Mercado Libre 标题 AI 失败")?;
    let status = response.status();
    let body = response
        .text()
        .await
        .context("读取 Mercado Libre AI 响应失败")?;
    if !status.is_success() {
        bail!("Mercado Libre AI HTTP {status}: {}", truncate(&body, 500));
    }
    let body: Value = serde_json::from_str(&body).with_context(|| {
        format!(
            "解析 Mercado Libre AI 响应失败：{}",
            truncate(&body.to_string(), 500)
        )
    })?;
    if body
        .pointer("/choices/0/finish_reason")
        .and_then(Value::as_str)
        == Some("length")
    {
        bail!("Mercado Libre AI 输出达到长度上限");
    }
    let message = body
        .pointer("/choices/0/message")
        .context("Mercado Libre AI 响应缺少消息")?;
    let content = message
        .get("content")
        .and_then(content_text)
        .filter(|value| !value.trim().is_empty())
        .or_else(|| message.get("reasoning_content").and_then(content_text))
        .filter(|value| !value.trim().is_empty())
        .context("Mercado Libre AI 响应缺少内容")?;
    let payload = parse_json_value(&content)?;
    serde_json::from_value(payload).context("Mercado Libre AI 返回结构不符合约定")
}

fn apply_ai_draft(result: &mut MercadoAnalyzeResult, draft: AiDraft, specs: &MercadoCustomSpecs) {
    merge_keyword_translations(&mut result.extracted_keywords, &draft.extracted_keywords);
    let fallback_titles = result.titles.clone();
    let mut titles = draft
        .titles
        .iter()
        .enumerate()
        .map(|(index, title)| {
            let plan = if title.plan.trim().is_empty() {
                if index == 0 { "A" } else { "B" }
            } else {
                title.plan.trim()
            };
            let fallback = fallback_titles
                .get(index)
                .or_else(|| fallback_titles.first());
            normalize_ai_title(plan, title, fallback)
        })
        .collect::<Vec<_>>();
    if titles.len() < 2 {
        titles.extend(fallback_titles.into_iter().skip(titles.len()));
    }
    if !titles.is_empty() {
        result.titles = titles.into_iter().take(2).collect();
    }
    if !draft.ficha_tecnica.is_empty() {
        result.ficha_tecnica = draft
            .ficha_tecnica
            .into_iter()
            .filter(|item| !item.key_es.trim().is_empty() || !item.key_cn.trim().is_empty())
            .map(normalize_attribute)
            .collect();
    }
    if !draft.description_es.trim().is_empty() {
        result.description_es = truncate(&draft.description_es, 3000);
    }
    if !draft.description_cn.trim().is_empty() {
        result.description_cn = truncate(&draft.description_cn, 2000);
    }
    merge_customs(&mut result.customs, draft.customs, specs);
    result.warnings.extend(
        draft
            .warnings
            .into_iter()
            .filter(|warning| !warning.trim().is_empty())
            .map(|warning| truncate(&warning, 300)),
    );
}

fn merge_keyword_translations(base: &mut [MercadoKeyword], ai_keywords: &[AiKeyword]) {
    for keyword in base {
        if let Some(ai_keyword) = ai_keywords.iter().find(|candidate| {
            comparable(&candidate.term) == comparable(&keyword.term)
                || comparable(&candidate.term).contains(&comparable(&keyword.term))
        }) {
            if !ai_keyword.term_cn.trim().is_empty() {
                keyword.term_cn = truncate(&ai_keyword.term_cn, 60);
            }
            if !ai_keyword.kind.trim().is_empty() {
                keyword.kind = normalize_keyword_kind(&ai_keyword.kind);
            }
        }
    }
}

fn normalize_keyword_kind(value: &str) -> String {
    let key = comparable(value);
    if key.contains("core") || key.contains("noun") || key.contains("品类") {
        "CORE_NOUN".into()
    } else if key.contains("modifier") || key.contains("修饰") {
        "MODIFIER".into()
    } else if key.contains("attribute") || key.contains("材质") || key.contains("属性") {
        "ATTRIBUTE".into()
    } else if key.contains("target") || key.contains("人群") {
        "TARGET".into()
    } else if key.contains("scene") || key.contains("场景") {
        "SCENE".into()
    } else if key.contains("spec") || key.contains("规格") {
        "SPEC".into()
    } else {
        value.trim().to_ascii_uppercase()
    }
}

fn normalize_ai_title(
    plan: &str,
    title: &AiTitle,
    fallback: Option<&MercadoTitle>,
) -> MercadoTitle {
    let title_es = trim_title(&title_case_es(&title.title_es));
    if let Some(fallback) = fallback
        && (title_es.is_empty()
            || (title_es.chars().count() < TARGET_TITLE_MIN
                && fallback.title_es.chars().count() > title_es.chars().count()))
    {
        return title_option(plan, &fallback.title_es, &fallback.title_cn);
    }
    let title_cn = if title.title_cn.trim().is_empty() {
        translate_title(&title_es)
    } else {
        truncate(title.title_cn.trim(), 240)
    };
    title_option(plan, &title_es, &title_cn)
}

fn normalize_attribute(item: TechnicalAttribute) -> TechnicalAttribute {
    TechnicalAttribute {
        key_es: truncate(item.key_es.trim(), 80),
        key_cn: truncate(item.key_cn.trim(), 80),
        value_es: truncate(item.value_es.trim(), 240),
        value_cn: truncate(item.value_cn.trim(), 240),
    }
}

fn merge_customs(customs: &mut MercadoCustoms, ai: AiCustoms, specs: &MercadoCustomSpecs) {
    if is_valid_hs_code(&ai.hs_code) {
        customs.hs_code = ai.hs_code.trim().into();
    }
    if !ai.name_cn.trim().is_empty() {
        customs.name_cn = truncate(ai.name_cn.trim(), 120);
    }
    if !ai.name_en.trim().is_empty() {
        customs.name_en = truncate(ai.name_en.trim(), 120);
    }
    let material_input = if ai.material.trim().is_empty() {
        specs.material.as_str()
    } else {
        ai.material.trim()
    };
    let (material, material_cn) = material_pair(material_input);
    customs.material = material;
    customs.material_cn =
        if !ai.material_cn.trim().is_empty() && ai.material_cn.chars().any(is_chinese) {
            truncate(ai.material_cn.trim(), 60)
        } else {
            material_cn
        };
    if !ai.purpose.trim().is_empty() {
        customs.purpose = truncate(ai.purpose.trim(), 80);
    }
    customs.source = if customs.hs_code.is_empty() {
        "AI 候选，待 HSCIQ 核验".into()
    } else {
        "AI 候选，待 HSCIQ 详情核验".into()
    };
}

async fn verify_customs(
    config: &AppConfig,
    customs: &mut MercadoCustoms,
    warnings: &mut Vec<String>,
) {
    let Ok(client) = hsciq::HsciqClient::new(&config.hsciq_rpc_url, &config.hsciq_api_key) else {
        warnings.push("HSCIQ 客户端初始化失败，报关编码仍为未核验候选。".into());
        return;
    };
    let mut code = if is_valid_hs_code(&customs.hs_code) {
        customs.hs_code.clone()
    } else {
        String::new()
    };
    if code.is_empty() && !customs.name_cn.trim().is_empty() {
        match client.search_code(&customs.name_cn).await {
            Ok(value) => {
                code = hsciq::normalize_codes(&value)
                    .first()
                    .map(|candidate| candidate.code.clone())
                    .unwrap_or_default();
            }
            Err(error) => warnings.push(format!(
                "HSCIQ 搜索报关候选失败，仍需人工核验：{}",
                truncate(&error.to_string(), 160)
            )),
        }
    }
    if code.is_empty() {
        warnings.push("未获得可核验的 10 位 HS Code 候选。".into());
        return;
    }
    match client.get_code_detail(&code).await {
        Ok(value) => {
            let detail = hsciq::normalize_detail(&value, &code);
            customs.hs_code = detail.code;
            if !detail.name.trim().is_empty() {
                customs.name_cn = detail.name;
            }
            customs.regulatory = detail.regulatory_status;
            customs.inspection = detail.inspection_status;
            customs.qualified_for_common_goods = detail.qualified_for_common_goods;
            customs.verified = true;
            customs.source = "HSCIQ 详情核验".into();
        }
        Err(error) => warnings.push(format!(
            "HS Code {} 尚未完成 HSCIQ 详情核验：{}",
            code,
            truncate(&error.to_string(), 160)
        )),
    }
}

fn is_valid_hs_code(value: &str) -> bool {
    value.trim().len() == 10
        && value
            .trim()
            .chars()
            .all(|character| character.is_ascii_digit())
}

/// Calculate an EAN-13 value using the same 12-digit base + Modulo-10
/// check-digit flow as Hermes' `scripts/generate_ean.py`.
fn generate_ean13(prefix: &str, suffix: u32) -> String {
    let base = format!("{prefix}{suffix:09}");
    let digits_12 = &base[..12];
    let odd_sum = digits_12
        .chars()
        .step_by(2)
        .map(|character| character.to_digit(10).unwrap_or_default())
        .sum::<u32>();
    let even_sum = digits_12
        .chars()
        .skip(1)
        .step_by(2)
        .map(|character| character.to_digit(10).unwrap_or_default())
        .sum::<u32>();
    let check_digit = (10 - (odd_sum + even_sum * 3) % 10) % 10;
    format!("{digits_12}{check_digit}")
}

fn generate_mx_ean13() -> String {
    let suffix = rand::random_range(0..1_000_000_000u32);
    generate_ean13("750", suffix)
}

fn build_copy_text(result: &MercadoAnalyzeResult) -> String {
    let keywords = result
        .extracted_keywords
        .iter()
        .map(|keyword| {
            format!(
                "{} / {} / {} / {}",
                keyword.term, keyword.term_cn, keyword.kind, keyword.count
            )
        })
        .collect::<Vec<_>>()
        .join("；");
    let titles = result
        .titles
        .iter()
        .map(|title| {
            format!(
                "方案{} | {} | {} | {}字符 | {}",
                title.plan,
                title.title_es,
                title.title_cn,
                title.char_count,
                if title.valid { "有效" } else { "需调整" }
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let ficha = result
        .ficha_tecnica
        .iter()
        .map(|item| {
            format!(
                "{} / {}: {} / {}",
                item.key_es, item.key_cn, item.value_es, item.value_cn
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "共有关键词\n{keywords}\n\n推荐标题\n{titles}\n\nEAN-13（750 前缀 · Modulo-10 生成参考码）\n{}\n\nFicha Técnica\n{ficha}\n\nDescripción ES\n{}\n\n中文说明\n{}\n\n报关资料\nHS Code: {}\n中文品名: {}\nEnglish Name: {}\nMaterial / 材质: {} / {}\nPurpose / 用途: {}\n监管条件: {}\n检验检疫: {}\n核验状态: {}",
        result.ean13,
        result.description_es,
        result.description_cn,
        result.customs.hs_code_or_placeholder(),
        result.customs.name_cn,
        result.customs.name_en,
        result.customs.material,
        result.customs.material_cn,
        result.customs.purpose,
        result.customs.regulatory,
        result.customs.inspection,
        result.customs.source,
    )
}

impl MercadoCustoms {
    fn hs_code_or_placeholder(&self) -> &str {
        if self.hs_code.is_empty() {
            "待核验"
        } else {
            &self.hs_code
        }
    }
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
    let start = without_fence.find('{').unwrap_or(0);
    let end = without_fence
        .rfind('}')
        .ok_or_else(|| anyhow::anyhow!("Mercado Libre AI 输出中未找到完整 JSON"))?;
    serde_json::from_str(&without_fence[start..=end]).context("Mercado Libre AI JSON 无法解析")
}

fn is_chinese(character: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&character)
}

fn truncate(value: &str, max_chars: usize) -> String {
    let mut result = value.chars().take(max_chars).collect::<String>();
    if value.chars().count() > max_chars {
        result.push('…');
    }
    result
}

fn trim_title(value: &str) -> String {
    let value = value.trim();
    if value.chars().count() <= MAX_TITLE_LENGTH {
        return value.to_string();
    }
    let truncated = value.chars().take(MAX_TITLE_LENGTH).collect::<String>();
    truncated
        .rsplit_once(' ')
        .map(|(prefix, _)| prefix.to_string())
        .unwrap_or(truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_titles_keep_their_own_translation() {
        let fallback = title_option(
            "A",
            "Secadora Profesional Para Perros Mascotas Uso Domestico",
            "宠物吹风机",
        );
        let ai = AiTitle {
            title_es: "Vaso".into(),
            title_cn: "杯子".into(),
            ..Default::default()
        };
        let normalized = normalize_ai_title("A", &ai, Some(&fallback));
        assert_eq!(normalized.title_es, fallback.title_es);
        assert_eq!(normalized.title_cn, fallback.title_cn);
        assert!(normalized.char_count <= 60);
    }

    #[test]
    fn rejects_links_without_a_product_title() {
        assert!(normalize_inputs(&["https://www.mercadolibre.com.mx/p/MLM123456".into()]).is_err());
        assert!(normalize_inputs(&["https://example.com/".into()]).is_err());
        assert!(normalize_inputs(&["Secadora Profesional Para Perros".into()]).is_ok());
    }

    #[test]
    fn extracts_and_decodes_mercado_slug() {
        let title = extract_title_from_url_or_text(
            "https://articulo.mercadolibre.com.mx/MLM-1000000001-secadora-profesional-perros-mascotas-2800w-_JM",
        );
        assert_eq!(title, "secadora profesional perros mascotas 2800w");
        assert_eq!(
            clean_title(&title),
            "secadora profesional perros mascotas 2800w"
        );
    }

    #[test]
    fn extracts_www_product_page_slug_and_decodes_query_safe() {
        let title = extract_title_from_url_or_text(
            "https://www.mercadolibre.com.mx/bomba-para-refrigerador-dispensador-de-agua-automatico-para-2-garrafons-bowoshen/p/MLM10000001?pdp_filters=item_id:MLM10000002#is_advertising=true&searchVariation=MLM10000001",
        );
        assert_eq!(
            clean_title(&title),
            "bomba para refrigerador dispensador de agua automatico para 2 garrafons bowoshen"
        );
    }

    #[test]
    fn joins_wrapped_mercado_url_before_normalizing_inputs() {
        let inputs = normalize_inputs(&[
            "https://www.mercadolibre.com.mx/bomba-para-refrigerador-dispensador-de-agua-automatico-para-2-garrafons-bowoshen/p/MLM10000001?pdp_filters=item_id:MLM10000002#is_advertising=".into(),
            "true&searchVariation=MLM10000001&backend_model=search-backend;EQ:DISPENSADOR%20AGUA".into(),
            "AUTOMATICO%20REFRIGERADOR&be_origin=backend&position=".into(),
            "13&search_layout=grid&type=pad&tracking_id=abc".into(),
        ]).unwrap();
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].input_type, "URL");
        assert_eq!(
            inputs[0].title,
            "bomba para refrigerador dispensador de agua automatico para 2 garrafons bowoshen"
        );
    }

    #[test]
    fn extracts_common_keywords_and_removes_brand() {
        let inputs = normalize_inputs(&[
            "Yetone Secadora Profesional Para Perros 2800W".into(),
            "Secadora Profesional Perros Mascotas 2800W".into(),
        ])
        .unwrap();
        let keywords = extract_keywords(&inputs);
        assert!(keywords.iter().any(|keyword| keyword.term == "Secadora"));
        assert!(keywords.iter().any(|keyword| keyword.term == "2800W"));
        let compliance = analyze_compliance(&inputs);
        assert!(compliance.removed_terms.iter().any(|term| term == "yetone"));
    }

    #[test]
    fn generates_valid_mexico_ean13() {
        let value = generate_mx_ean13();
        assert_eq!(value.len(), 13);
        assert!(value.starts_with("750"));
        assert!(value.chars().all(|character| character.is_ascii_digit()));
        let sum = value
            .chars()
            .take(12)
            .enumerate()
            .map(|(index, character)| {
                let digit = character.to_digit(10).unwrap();
                if index % 2 == 1 { digit * 3 } else { digit }
            })
            .sum::<u32>();
        assert_eq!(
            (10 - sum % 10) % 10,
            value.chars().last().unwrap().to_digit(10).unwrap()
        );
    }

    #[test]
    fn matches_hermes_ean13_examples() {
        assert_eq!(generate_ean13("750", 123_456), "7500001234563");
        assert_eq!(generate_ean13("750", 123_457), "7500001234570");
        assert_eq!(generate_ean13("750", 123_458), "7500001234587");
    }

    #[test]
    fn title_packing_stays_within_mercado_limit() {
        let titles = fallback_titles(
            &[
                MercadoKeyword {
                    term: "Secadora".into(),
                    term_cn: "吹风机".into(),
                    kind: "CORE_NOUN".into(),
                    count: 3,
                },
                MercadoKeyword {
                    term: "Profesional".into(),
                    term_cn: "专业级".into(),
                    kind: "MODIFIER".into(),
                    count: 3,
                },
                MercadoKeyword {
                    term: "Perros Mascotas".into(),
                    term_cn: "宠物狗".into(),
                    kind: "TARGET".into(),
                    count: 3,
                },
                MercadoKeyword {
                    term: "Estética Canina".into(),
                    term_cn: "宠物美容".into(),
                    kind: "SCENE".into(),
                    count: 3,
                },
                MercadoKeyword {
                    term: "2800W".into(),
                    term_cn: "2800瓦".into(),
                    kind: "SPEC".into(),
                    count: 3,
                },
            ],
            &MercadoCustomSpecs::default(),
        );
        assert_eq!(titles.len(), 2);
        assert!(
            titles
                .iter()
                .all(|title| title.valid && title.char_count <= 60)
        );
    }

    #[test]
    fn maps_material_to_bilingual_pair() {
        assert_eq!(
            material_pair("Acero Inoxidable"),
            ("Metal".into(), "金属".into())
        );
        assert_eq!(material_pair("Plastic"), ("Plastic".into(), "塑料".into()));
    }
}
