//! Explicit read-only projection: no credentials, internal errors, or product data.
use serde::Serialize;
use sqlx::{FromRow, PgPool};

#[derive(FromRow, Serialize)]
pub(super) struct RouteRecord {
    pub waybill: String,
    pub carrier_code: String,
    pub carrier_name: String,
    pub route_time: String,
    pub route_info: String,
    pub fetch_status: String,
    pub updated_at: String,
    #[serde(skip)]
    pub route_history: String,
}

pub(super) async fn find_routes(
    pool: &PgPool,
    waybill: &str,
    carrier: &str,
    include_history: bool,
) -> Result<Vec<RouteRecord>, sqlx::Error> {
    // The history expression is selected by code, never by client input.
    let history = if include_history {
        "route_history::text"
    } else {
        "''"
    };
    let sql = format!(
        "SELECT waybill,carrier_code,carrier_name,route_time,route_info,status AS fetch_status,updated_at,{history} AS route_history FROM logistics.shipments WHERE NOT EXISTS(SELECT FROM logistics.hidden_shipments WHERE shipment_id=shipments.id) AND UPPER(waybill)=$1 AND ($2='' OR carrier_code=$2) ORDER BY carrier_code,id LIMIT 11"
    );
    sqlx::query_as(&sql)
        .bind(waybill)
        .bind(carrier)
        .fetch_all(pool)
        .await
}

pub(super) fn normalize_text(value: &str) -> String {
    plain(value)
}

use regex::Regex;
use std::sync::LazyLock;

static MARKUP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)<script\b[^>]*>.*?</script\s*>|<style\b[^>]*>.*?</style\s*>|</?([a-z][a-z0-9]*)\b[^>]*>").unwrap()
});
pub fn html_text(value: &str) -> String {
    // Two passes handle encoded markup and common double-encoded carrier strings.
    let once = html_escape::decode_html_entities(value);
    let decoded = html_escape::decode_html_entities(&once);
    MARKUP
        .replace_all(&decoded, |caps: &regex::Captures<'_>| {
            let tag = caps.get(1).map(|tag| tag.as_str().to_ascii_lowercase());
            match tag.as_deref() {
                Some(
                    "br" | "p" | "div" | "li" | "tr" | "td" | "ul" | "ol" | "h1" | "h2" | "h3"
                    | "h4" | "h5" | "h6",
                ) => " ",
                _ => "",
            }
        })
        .replace('\u{00a0}', " ")
        .replace(['\u{200b}', '\u{feff}'], "")
}

pub fn plain(value: &str) -> String {
    html_text(value)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
