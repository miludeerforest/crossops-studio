use super::*;
use axum::extract::Request;

pub async fn routes(app: App) -> anyhow::Result<Router> {
    let online = env::var("CROSSOPS_OPERATIONS_ONLINE").as_deref() == Ok("1");
    let business = operations::router(app.db.clone(), online).await?;
    let local = Router::new()
        .route("/api/shipments", get(list).delete(hide))
        .route("/api/restore", get(removed).post(restore))
        .route("/api/update/jobs", get(jobs))
        .route("/api/update/archive/{job}", get(archived_items))
        .route("/api/import/text", post(intake::preview_text))
        .route("/api/export", post(shipments::export_selected))
        .layer(DefaultBodyLimit::max(512 * 1024))
        .with_state(app.clone());
    Ok(business
        .merge(local)
        .layer(middleware::from_fn_with_state(app, authorize))
        .layer(middleware::from_fn(protect)))
}
async fn authorize(
    State(app): State<App>,
    mut request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let user = current(&app, request.headers()).await?;
    let path = request.uri().path();
    let read = matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD
    );
    if user.role != "admin"
        && !(user.logistics_read
            && ((read && matches!(path, "/api/dashboard" | "/api/shipments"))
                || path == "/api/export"))
    {
        return Err(StatusCode::FORBIDDEN);
    }
    request.extensions_mut().insert(user.id.to_string());
    Ok(next.run(request).await)
}
async fn list(State(app): State<App>) -> Result<Json<Value>, StatusCode> {
    let rows:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('id',s.id,'carrier_code',s.carrier_code,'carrier_name',s.carrier_name,'waybill',s.waybill,'inbound_number',s.inbound_number,'route_time',s.route_time,'route_info',s.route_info,'product_name',s.product_name,'product_sku',s.product_sku,'status',s.status,'updated_at',s.updated_at,'order_time',coalesce(d.order_time,''),'measurements',coalesce(d.measurements,''),'box_count',coalesce(d.box_count,''),'quantity_per_box',coalesce(d.quantity_per_box,''),'product_image_url',coalesce(d.product_image_url,''),'last_error',coalesce(d.last_error,'')) FROM logistics.shipments s LEFT JOIN logistics.details d USING(id) WHERE NOT EXISTS(SELECT FROM logistics.hidden_shipments h WHERE h.shipment_id=s.id) ORDER BY s.id DESC").fetch_all(&app.db).await.map_err(|_|UNAVAILABLE)?;
    Ok(Json(json!({"rows":rows})))
}
#[derive(Deserialize)]
struct Ids {
    ids: Vec<i64>,
}
async fn hide(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<Ids>,
) -> Result<Json<Value>, StatusCode> {
    let owner = intake::admin(&app, &headers).await?;
    if !(1..=5000).contains(&input.ids.len()) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let mut tx = app.db.begin().await.map_err(|_| UNAVAILABLE)?;
    sqlx::query("SELECT pg_advisory_xact_lock(71203309)")
        .execute(&mut *tx)
        .await
        .map_err(|_| UNAVAILABLE)?;
    let ids:Vec<i64>=sqlx::query_scalar("SELECT id FROM logistics.shipments WHERE id=ANY($1) AND NOT EXISTS(SELECT FROM logistics.update_items WHERE shipment_id=shipments.id AND state='paused') ORDER BY id").bind(&input.ids).fetch_all(&mut *tx).await.map_err(|_|UNAVAILABLE)?;
    if ids.len() != input.ids.len() {
        return Err(StatusCode::CONFLICT);
    }
    let n=sqlx::query("INSERT INTO logistics.hidden_shipments(shipment_id,hidden_by) SELECT unnest($1::bigint[]),$2 ON CONFLICT DO NOTHING").bind(&ids).bind(owner).execute(&mut *tx).await.map_err(|_|UNAVAILABLE)?.rows_affected();
    tx.commit().await.map_err(|_| UNAVAILABLE)?;
    Ok(Json(json!({"deleted":n})))
}
async fn removed(State(app): State<App>) -> Result<Json<Vec<Value>>, StatusCode> {
    Ok(Json(sqlx::query_scalar("SELECT jsonb_build_object('id',s.id,'waybill',s.waybill) FROM logistics.hidden_shipments h JOIN logistics.shipments s ON s.id=h.shipment_id ORDER BY h.hidden_at DESC").fetch_all(&app.db).await.map_err(|_|UNAVAILABLE)?))
}
async fn restore(
    State(app): State<App>,
    Json(input): Json<Ids>,
) -> Result<Json<Value>, StatusCode> {
    let n = sqlx::query("DELETE FROM logistics.hidden_shipments WHERE shipment_id=ANY($1)")
        .bind(input.ids)
        .execute(&app.db)
        .await
        .map_err(|_| UNAVAILABLE)?
        .rows_affected();
    Ok(Json(json!({"restored":n})))
}
async fn archived_items(
    State(app): State<App>,
    axum::extract::Path(job): axum::extract::Path<String>,
) -> Result<Json<Vec<Value>>, StatusCode> {
    // Historical rows have no owner in CrossOps and are admin-only, like the batch list.
    let rows=sqlx::query_scalar("SELECT jsonb_build_object('shipment',i.shipment_id::text,'waybill',s.waybill,'status',i.status) FROM logistics.item_archive i LEFT JOIN logistics.shipments s ON s.id=i.shipment_id WHERE i.job_id=$1 ORDER BY i.shipment_id")
        .bind(job).fetch_all(&app.db).await.map_err(|_|UNAVAILABLE)?;
    Ok(Json(rows))
}
async fn jobs(State(app): State<App>) -> Result<Json<Value>, StatusCode> {
    let jobs:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('id',job_id::text,'status',CASE WHEN bool_or(state='paused') THEN 'paused' ELSE 'completed' END,'total',count(*),'failed',0,'succeeded',count(*) FILTER(WHERE state='completed')) FROM logistics.update_items GROUP BY job_id ORDER BY job_id DESC LIMIT 40").fetch_all(&app.db).await.map_err(|_|UNAVAILABLE)?;
    let archive:Vec<Value>=sqlx::query_scalar("SELECT to_jsonb(a) FROM (SELECT id,status,created_at,finished_at FROM logistics.job_archive ORDER BY created_at DESC) a").fetch_all(&app.db).await.map_err(|_|UNAVAILABLE)?;
    Ok(Json(json!({"jobs":jobs,"archive":archive})))
}

#[derive(Deserialize)]
pub struct Confirm {
    current_password: String,
}
pub async fn reveal(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<Confirm>,
) -> Result<Json<Value>, StatusCode> {
    let id = intake::admin(&app, &headers).await?;
    let slot = app
        .login_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM core.users WHERE id=$1")
        .bind(id)
        .fetch_one(&app.db)
        .await
        .map_err(|_| UNAVAILABLE)?;
    let (hash, valid) = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        let valid = matches!(
            verify(&input.current_password, &hash),
            Ok(Check::Valid | Check::Upgrade(_))
        );
        (hash, valid)
    })
    .await
    .map_err(|_| UNAVAILABLE)?;
    if !valid || intake::admin(&app, &headers).await? != id {
        return Err(StatusCode::FORBIDDEN);
    }
    let same:bool=sqlx::query_scalar("SELECT EXISTS (SELECT FROM core.users WHERE id=$1 AND password_hash=$2 AND enabled AND role='admin')").bind(id).bind(hash).fetch_one(&app.db).await.map_err(|_|UNAVAILABLE)?;
    if !same {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(Json(
        json!({"token":env::var("CROSSOPS_MCP_TOKEN").map_err(|_|UNAVAILABLE)?}),
    ))
}
