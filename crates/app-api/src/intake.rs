use super::{current, App, UNAVAILABLE};
use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use calamine::{DataType, Reader, Xlsx};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashSet},
    io::{self, Cursor, Read},
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, Semaphore};

const BAD: StatusCode = StatusCode::UNPROCESSABLE_ENTITY;
static SLOT: Semaphore = Semaphore::const_new(1);
// Bounded, short-lived and tied to the exact authenticated session. Never save uploads on disk.
static PREVIEWS: Mutex<Vec<Preview>> = Mutex::const_new(Vec::new());
struct Preview {
    session: Vec<u8>,
    token: String,
    created: Instant,
    rows: Vec<Row>,
}

#[derive(Serialize)]
struct Row {
    carrier_code: &'static str,
    carrier_name: &'static str,
    waybill: String,
    inbound_number: String,
    product_name: String,
    product_sku: String,
    route_info: String,
    route_time: String,
}

type Sheet = BTreeMap<u32, BTreeMap<u32, String>>;
fn sheet(bytes: &[u8]) -> anyhow::Result<Sheet> {
    // Count actual decompressed bytes, not just the central directory's declarations.
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes))?;
    anyhow::ensure!(zip.len() <= 256);
    let mut budget = 16 * 1024 * 1024_u64;
    for i in 0..zip.len() {
        let file = zip.by_index(i)?;
        let size = file.size();
        anyhow::ensure!(
            size <= budget && io::copy(&mut file.take(budget + 1), &mut io::sink())? == size
        );
        budget -= size;
    }
    let mut book = Xlsx::new(Cursor::new(bytes))?;
    let name = book
        .sheet_names()
        .into_iter()
        .next()
        .ok_or_else(|| anyhow::anyhow!("missing sheet"))?;
    // A sparse worksheet must not allocate a rectangle based on its last cell.
    let mut reader = book.worksheet_cells_reader(&name)?;
    let mut sheet = Sheet::new();
    let mut total = 0;
    while let Some(cell) = reader.next_cell()? {
        let (r, c) = cell.get_position();
        anyhow::ensure!(r <= 5000 && c < 64);
        let value = cell.get_value().as_string().unwrap_or_default();
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        total += value.len();
        anyhow::ensure!(value.len() <= 4096 && total <= 4 * 1024 * 1024 && !value.contains('\0'));
        anyhow::ensure!(sheet
            .entry(r)
            .or_default()
            .insert(c, value.to_owned())
            .is_none());
    }
    Ok(sheet)
}

#[derive(Default)]
struct Batch {
    rows: Vec<Row>,
    invalid: Vec<u32>,
    duplicates: usize,
}
fn parse(mut sheet: Sheet) -> Result<Batch, StatusCode> {
    let (_, header) = sheet.pop_first().ok_or(BAD)?;
    let column = |names: &[&str]| {
        header
            .iter()
            .find(|(_, s)| {
                names
                    .iter()
                    .any(|name| s.to_ascii_lowercase().contains(name))
            })
            .map(|(i, _)| *i)
    };
    let bill = column(&["运单号"]).ok_or(BAD)?;
    let inbound = column(&["入仓单号", "入仓号"]);
    let route = column(&["最新路由", "最后路由", "到货时间"]);
    let time = column(&["路由时间"]);
    let product = column(&["品名"]);
    let sku = column(&["sku", "商品编码"]);
    let mut seen = HashSet::new();
    let mut batch = Batch::default();
    for (index, cells) in sheet {
        let get = |key: Option<u32>| key.and_then(|k| cells.get(&k)).cloned().unwrap_or_default();
        let raw = get(Some(bill)).to_ascii_uppercase();
        let parts = || {
            raw.split(['\r', '\n'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
        };
        let mut numbers = parts().filter_map(|s| app_api::parcelos::carrier(s).map(|c| (s, c)));
        let Some((number, (code, name))) = numbers.next() else {
            batch.invalid.push(index + 1);
            continue;
        };
        if number.len() > 64 || numbers.next().is_some() {
            batch.invalid.push(index + 1);
            continue;
        }
        if !seen.insert(number.to_owned()) {
            batch.duplicates += 1;
            continue;
        }
        let mut inbound_number = get(inbound.filter(|i| *i != bill));
        if inbound_number.is_empty() {
            inbound_number = parts()
                .find(|s| s.bytes().all(|b| b.is_ascii_digit()))
                .unwrap_or_default()
                .to_owned();
        }
        batch.rows.push(Row {
            carrier_code: code,
            carrier_name: name,
            waybill: number.to_owned(),
            inbound_number,
            product_name: get(product),
            product_sku: get(sku),
            route_info: get(route),
            route_time: get(time),
        });
    }
    Ok(batch)
}

pub(super) async fn admin(app: &App, headers: &HeaderMap) -> Result<i64, StatusCode> {
    let user = current(app, headers).await?;
    if user.role != "admin" {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(user.id)
}

pub async fn preview(
    State(app): State<App>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, StatusCode> {
    admin(&app, &headers).await?;
    let session = super::session(&headers)?;
    let permit = SLOT
        .try_acquire()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    let batch = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        parse(sheet(&body).map_err(|_| BAD)?)
    })
    .await
    .map_err(|_| BAD)??;
    stage(app, session, batch).await
}

#[derive(Deserialize)]
pub struct Paste {
    text: String,
}
pub async fn preview_text(
    State(app): State<App>,
    headers: HeaderMap,
    Json(body): Json<Paste>,
) -> Result<Json<Value>, StatusCode> {
    admin(&app, &headers).await?;
    let mut sheet = Sheet::from([(0, BTreeMap::from([(0, "运单号".to_owned())]))]);
    for (i, token) in body
        .text
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '，' | ';' | '；'))
        .filter(|s| !s.is_empty())
        .enumerate()
    {
        if i >= 5000 || token.len() > 4096 {
            return Err(BAD);
        }
        sheet.insert(i as u32 + 1, BTreeMap::from([(0, token.to_owned())]));
    }
    stage(app, super::session(&headers)?, parse(sheet)?).await
}
async fn stage(app: App, session: Vec<u8>, mut batch: Batch) -> Result<Json<Value>, StatusCode> {
    let numbers: Vec<_> = batch.rows.iter().map(|r| r.waybill.as_str()).collect();
    let existing: HashSet<String> = sqlx::query_scalar(
        "SELECT upper(btrim(waybill)) FROM logistics.shipments WHERE upper(btrim(waybill))=ANY($1)",
    )
    .bind(numbers)
    .fetch_all(&app.db)
    .await
    .map_err(|_| UNAVAILABLE)?
    .into_iter()
    .collect();
    batch.rows.retain(|r| !existing.contains(&r.waybill));
    let token = platform_auth::issue_token();
    let result = json!({"token":token,"ready":batch.rows.len(),"existing":existing.len(),"duplicates":batch.duplicates,
        "invalid":batch.invalid.len(),"invalidLines":batch.invalid.iter().take(10).collect::<Vec<_>>(),
        "sample":batch.rows.iter().take(3).collect::<Vec<_>>()});
    let mut cache = PREVIEWS.lock().await;
    cache.retain(|p| p.session != session && p.created.elapsed() < Duration::from_secs(600));
    if !batch.rows.is_empty() {
        if cache.len() >= 4 {
            cache.remove(0);
        }
        cache.push(Preview {
            session,
            token,
            created: Instant::now(),
            rows: batch.rows,
        });
    }
    Ok(Json(result))
}

#[derive(Deserialize)]
pub struct Confirmation {
    token: String,
}
pub async fn confirm(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<Confirmation>,
) -> Result<Json<Value>, StatusCode> {
    admin(&app, &headers).await?;
    let session = super::session(&headers)?;
    let preview = {
        let mut cache = PREVIEWS.lock().await;
        cache.retain(|p| p.created.elapsed() < Duration::from_secs(600));
        let i = cache
            .iter()
            .position(|p| p.session == session && p.token == input.token)
            .ok_or(StatusCode::CONFLICT)?;
        cache.remove(i)
    };
    let payload = serde_json::to_string(&preview.rows).map_err(|_| UNAVAILABLE)?;
    // One atomic insert; concurrent confirmations may only skip, never overwrite.
    let inserted=sqlx::query("INSERT INTO logistics.shipments
        (carrier_code,carrier_name,waybill,inbound_number,product_name,product_sku,route_time,route_info,status,updated_at,route_history)
        SELECT carrier_code,carrier_name,waybill,inbound_number,product_name,product_sku,route_time,route_info,'未抓取','','[]'::jsonb
        FROM jsonb_to_recordset($1::jsonb) AS r(carrier_code text,carrier_name text,waybill text,inbound_number text,
            product_name text,product_sku text,route_time text,route_info text)
        ORDER BY waybill ON CONFLICT DO NOTHING")
        .bind(payload).execute(&app.db).await.map_err(|_|UNAVAILABLE)?.rows_affected();
    Ok(Json(json!({"inserted":inserted})))
}

#[derive(Deserialize)]
pub struct Selection {
    ids: Vec<String>,
}
pub async fn enqueue(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<Selection>,
) -> Result<Json<Value>, StatusCode> {
    let owner = admin(&app, &headers).await?;
    if !(1..=200).contains(&input.ids.len()) {
        return Err(BAD);
    }
    let mut ids = input
        .ids
        .iter()
        .map(|s| s.parse::<i64>())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| BAD)?;
    ids.sort_unstable();
    ids.dedup();
    let mut tx = app.db.begin().await.map_err(|_| UNAVAILABLE)?;
    sqlx::query("SELECT pg_advisory_xact_lock(71203309)")
        .execute(&mut *tx)
        .await
        .map_err(|_| UNAVAILABLE)?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM logistics.shipments WHERE id=ANY($1) AND NOT EXISTS(SELECT FROM logistics.hidden_shipments WHERE shipment_id=shipments.id)")
            .bind(&ids)
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| UNAVAILABLE)?;
    if count != ids.len() as i64 {
        return Err(BAD);
    }
    let job: i64 = sqlx::query_scalar(
        "INSERT INTO core.unified_jobs(owner_id,domain,title,status)
        VALUES($1,'logistics','手动更新运单 · 执行已暂停','queued') RETURNING id",
    )
    .bind(owner)
    .fetch_one(&mut *tx)
    .await
    .map_err(|_| UNAVAILABLE)?;
    let added = sqlx::query(
        "INSERT INTO logistics.update_items(job_id,shipment_id)
        SELECT $1,id FROM unnest($2::bigint[]) AS t(id) ORDER BY id ON CONFLICT DO NOTHING",
    )
    .bind(job)
    .bind(&ids)
    .execute(&mut *tx)
    .await
    .map_err(|_| UNAVAILABLE)?
    .rows_affected();
    if added == 0 {
        tx.rollback().await.map_err(|_| UNAVAILABLE)?;
    } else {
        tx.commit().await.map_err(|_| UNAVAILABLE)?;
    }
    Ok(Json(
        json!({"added":added,"skipped":ids.len() as u64-added}),
    ))
}

pub async fn queue(State(app): State<App>, headers: HeaderMap) -> Result<Json<Value>, StatusCode> {
    admin(&app, &headers).await?;
    let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT shipment_id::text,job_id::text,check_result FROM logistics.update_items
         WHERE state='paused' ORDER BY logistics.update_items.job_id DESC, logistics.update_items.shipment_id",
    )
        .fetch_all(&app.db).await.map_err(|_|UNAVAILABLE)?;
    let paused: Vec<_> = rows.iter().map(|(id, job, _)| (id, job)).collect();
    let checks: Vec<_> = rows
        .iter()
        .filter_map(|(id, _, result)| result.as_ref().map(|outcome| (id, outcome)))
        .collect();
    Ok(Json(
        json!({"enabled":false,"paused":paused,"checks":checks}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_xlsxwriter::Workbook;
    #[test]
    fn import_handles_aliases_multiline_duplicates_and_ambiguous_rows() {
        let mut book = Workbook::new();
        let s = book.add_worksheet();
        for (i, v) in [
            "运单号",
            "00123\nfc007",
            "FC007",
            "S9",
            "A1",
            "YSQZ1",
            "XHNT99",
            "FC",
            "A1\nS9",
            "S1a",
        ]
        .iter()
        .enumerate()
        {
            s.write_string(i as u32, 0, *v).unwrap();
        }
        s.write_string(0, 1, "商品编码")
            .unwrap()
            .write_string(1, 1, "0001")
            .unwrap();
        let batch = parse(sheet(&book.save_to_buffer().unwrap()).unwrap()).unwrap();
        assert_eq!(batch.rows.len(), 5);
        assert_eq!(batch.duplicates, 1);
        assert_eq!(batch.invalid, [8, 9, 10]);
        assert_eq!(batch.rows[0].inbound_number, "00123");
        assert_eq!(batch.rows[0].product_sku, "0001");
        assert_eq!(batch.rows[0].waybill, "FC007");
    }
    #[test]
    fn rejects_bad_zip_missing_header_and_sparse_extremes() {
        assert!(sheet(b"broken").is_err());
        assert!(parse(Sheet::new()).is_err());
        let mut book = Workbook::new();
        book.add_worksheet().write_string(999999, 0, "S1").unwrap();
        assert!(sheet(&book.save_to_buffer().unwrap()).is_err());
    }
}
