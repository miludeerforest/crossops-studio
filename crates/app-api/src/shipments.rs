use super::{current, App, UNAVAILABLE};
use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use rust_xlsxwriter::{Workbook, XlsxError};
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::{postgres::PgRow, Row};
use tokio::sync::Semaphore;

static EXPORT_SLOT: Semaphore = Semaphore::const_new(1);

async fn authorize(app: &App, headers: &HeaderMap) -> Result<(), StatusCode> {
    let user = current(app, headers).await?;
    if user.role != "admin" && !user.logistics_read {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(())
}

#[derive(Serialize)]
struct Shipment {
    id: String,
    carrier_code: String,
    carrier_name: String,
    waybill: String,
    inbound_number: String,
    product_name: String,
    product_sku: String,
    route_time: String,
    route_info: String,
    status: String,
    updated_at: String,
    imported_at: i64,
}

async fn rows(app: &App) -> Result<Vec<Shipment>, StatusCode> {
    // Match SOP's client-side filters. Keep the larger history payload out of the list.
    sqlx::query("SELECT id::text,carrier_code,carrier_name,waybill,inbound_number,product_name,product_sku,
        route_time,route_info,status,updated_at,(extract(epoch FROM imported_at)*1000)::bigint AS imported_at
        FROM logistics.shipments WHERE NOT EXISTS(SELECT FROM logistics.hidden_shipments h WHERE h.shipment_id=shipments.id) ORDER BY shipments.id DESC")
        .try_map(|row: PgRow| Ok(Shipment {
            id:row.try_get("id")?,carrier_code:row.try_get("carrier_code")?,carrier_name:row.try_get("carrier_name")?,
            waybill:row.try_get("waybill")?,inbound_number:row.try_get("inbound_number")?,product_name:row.try_get("product_name")?,
            product_sku:row.try_get("product_sku")?,route_time:row.try_get("route_time")?,route_info:row.try_get("route_info")?,
            status:row.try_get("status")?,updated_at:row.try_get("updated_at")?,imported_at:row.try_get("imported_at")?,
        })).fetch_all(&app.db).await.map_err(|_|UNAVAILABLE)
}

pub async fn list(State(app): State<App>, headers: HeaderMap) -> Result<Response, StatusCode> {
    authorize(&app, &headers).await?;
    Ok(Json(rows(&app).await?).into_response())
}

pub async fn history(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, StatusCode> {
    authorize(&app, &headers).await?;
    let raw = sqlx::query_scalar::<_, String>(
        "SELECT route_history::text FROM logistics.shipments WHERE id=$1 AND NOT EXISTS(SELECT FROM logistics.hidden_shipments WHERE shipment_id=$1)",
    )
    .bind(id)
    .fetch_optional(&app.db)
    .await
    .map_err(|_| UNAVAILABLE)?
    .ok_or(StatusCode::NOT_FOUND)?;
    let events: Vec<Value> = serde_json::from_str(&raw).map_err(|_| UNAVAILABLE)?;
    Ok(Json(json!({"route_history":events})))
}

fn workbook(rows: Vec<Shipment>) -> Result<Vec<u8>, XlsxError> {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    sheet.set_name("头程物流快照")?.set_freeze_panes(1, 0)?;
    for (i, (title, width)) in [
        ("物流商", 18),
        ("运单号", 26),
        ("入仓单号", 24),
        ("主品名", 34),
        ("SKU", 22),
        ("路由时间", 24),
        ("最新路由", 55),
        ("抓取状态", 15),
        ("更新时间", 30),
    ]
    .into_iter()
    .enumerate()
    {
        sheet
            .set_column_width(i as u16, width)?
            .write_string(0, i as u16, title)?;
    }
    for (i, r) in rows.into_iter().enumerate() {
        for (j, value) in [
            r.carrier_name,
            r.waybill,
            r.inbound_number,
            r.product_name,
            r.product_sku,
            r.route_time,
            r.route_info,
            r.status,
            r.updated_at,
        ]
        .into_iter()
        .enumerate()
        {
            // Text preserves leading zeros and prevents formula evaluation of imported values.
            sheet.write_string(i as u32 + 1, j as u16, value)?;
        }
    }
    book.save_to_buffer()
}

pub async fn export(State(app): State<App>, headers: HeaderMap) -> Result<Response, StatusCode> {
    authorize(&app, &headers).await?;
    make_export(&app, None).await
}
#[derive(serde::Deserialize)]
pub struct ExportIds {
    ids: Vec<i64>,
}
pub async fn export_selected(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<ExportIds>,
) -> Result<Response, StatusCode> {
    authorize(&app, &headers).await?;
    if input.ids.is_empty() || input.ids.len() > 50000 {
        return Err(StatusCode::BAD_REQUEST);
    }
    make_export(&app, Some(input.ids)).await
}
async fn make_export(app: &App, selection: Option<Vec<i64>>) -> Result<Response, StatusCode> {
    let slot = EXPORT_SLOT
        .try_acquire()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    let mut shipments = rows(app).await?;
    if let Some(ids) = selection {
        let order: std::collections::HashMap<_, _> = ids
            .into_iter()
            .enumerate()
            .map(|(index, id)| (id.to_string(), index))
            .collect();
        shipments.retain(|r| order.contains_key(&r.id));
        shipments.sort_by_key(|r| order[&r.id]);
    }
    let bytes = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        workbook(shipments)
    })
    .await
    .map_err(|_| UNAVAILABLE)?
    .map_err(|_| UNAVAILABLE)?;
    Ok((
        [
            (
                header::CONTENT_TYPE,
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            ),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=crossops-shipments.xlsx",
            ),
        ],
        bytes,
    )
        .into_response())
}
