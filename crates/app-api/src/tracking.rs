//! Operator-only, one explicit batch, no scheduler or implicit selection of queued shipments.
use super::{
    carrier_http::{self, Session},
    carriers, route_merge,
};
use anyhow::{ensure, Context};
use app_api::parcelos;
use reqwest::Url;
use sqlx::{postgres::PgPoolOptions, PgPool};
use std::env;

pub async fn command(mut args: impl Iterator<Item = String>) -> anyhow::Result<()> {
    ensure!(
        args.next().as_deref() == Some("track-batch"),
        "unknown command"
    );
    ensure!(
        env::var("CROSSOPS_TRACKING_ENABLED").as_deref() == Ok("1"),
        "tracking disabled"
    );
    let code = args.next().context("missing carrier")?;
    ensure!(
        matches!(
            code.as_str(),
            "xinghan" | "xingzhong" | "yashang" | "fangxing"
        ),
        "invalid carrier"
    );
    let job = args.next().context("missing job")?.parse::<i64>()?;
    let ids = args
        .map(|id| id.parse::<i64>())
        .collect::<Result<Vec<_>, _>>()?;
    let base = carrier_http::origin(&env::var(format!(
        "CROSSOPS_{}_ORIGIN",
        code.to_ascii_uppercase()
    ))?)?;
    let key = carriers::load_key()?.context("vault unavailable")?;
    let db = PgPoolOptions::new()
        .max_connections(4)
        .connect(&env::var("CROSSOPS_TRACKING_DATABASE_URL")?)
        .await?;
    let ready: bool = sqlx::query_scalar(
        "SELECT current_database()='crossops_db'
        AND has_column_privilege('logistics.shipments','route_history','UPDATE')
        AND has_column_privilege('logistics.update_items','state','UPDATE')
        AND has_column_privilege('core.unified_jobs','status','UPDATE')",
    )
    .fetch_one(&db)
    .await?;
    ensure!(ready, "tracking database not authorized");
    let count = batch(&db, &key, &code, base, job, &ids).await?;
    println!("updated: {count}");
    Ok(())
}

pub(super) async fn batch(
    db: &PgPool,
    key: &carriers::Key,
    code: &str,
    base: Url,
    job: i64,
    ids: &[i64],
) -> anyhow::Result<usize> {
    ensure!(
        job > 0 && (1..=10).contains(&ids.len()),
        "select one to ten shipments"
    );
    // A detached connection releases its session lock on drop, never back to the pool.
    let mut lock = db.acquire().await?.detach();
    let acquired: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock(761005,hashtext($1))")
        .bind(code)
        .fetch_one(&mut lock)
        .await?;
    ensure!(acquired, "carrier busy");
    let selected: Vec<(i64, String)> = sqlx::query_as(
        "SELECT s.id,s.waybill FROM logistics.update_items i
        JOIN logistics.shipments s ON i.shipment_id=s.id JOIN core.unified_jobs j ON j.id=i.job_id
        WHERE i.job_id=$1 AND i.state='paused' AND s.id=ANY($2) AND s.carrier_code=$3
        AND j.domain='logistics' AND j.status='queued' ORDER BY s.id",
    )
    .bind(job)
    .bind(ids)
    .bind(code)
    .fetch_all(db)
    .await?;
    ensure!(
        selected.len() == ids.len()
            && selected
                .iter()
                .all(|(_, s)| parcelos::carrier(&s.trim().to_ascii_uppercase())
                    .is_some_and(|(c, _)| c == code)),
        "invalid selection"
    );
    let mut session = Session::login(db, key, code, base).await?;
    for (id, number) in selected {
        let incoming = session.track(db, &number).await?;
        let mut tx = db.begin().await?;
        // Serialize completion across different carriers belonging to the same job.
        sqlx::query("SELECT id FROM core.unified_jobs WHERE id=$1 AND status='queued' FOR UPDATE")
            .bind(job)
            .fetch_one(&mut *tx)
            .await?;
        let (raw,time,info):(String,String,String)=sqlx::query_as("SELECT s.route_history::text,s.route_time,s.route_info FROM logistics.shipments s
            JOIN logistics.update_items i ON i.shipment_id=s.id JOIN logistics.carrier_accounts a ON a.code=s.carrier_code
            WHERE i.job_id=$1 AND s.id=$2 AND i.state='paused' AND s.waybill=$3 AND a.code=$4 AND a.revision=$5
            FOR UPDATE OF s,i FOR SHARE OF a").bind(job).bind(id).bind(&number).bind(code).bind(session.revision()).fetch_one(&mut *tx).await?;
        let mut old: Vec<serde_json::Value> = serde_json::from_str(&raw)?;
        if !time.is_empty()
            && !info.is_empty()
            && !old.iter().any(|e| e["time"] == time && e["info"] == info)
        {
            old.push(serde_json::json!({"time":time,"info":info}));
        }
        let history = route_merge::merge(old, incoming)?;
        let latest = &history[0];
        sqlx::query("UPDATE logistics.shipments SET route_history=$2::jsonb,route_time=$3,route_info=$4,
            status='已更新',updated_at=to_char(now() AT TIME ZONE 'Asia/Shanghai','YYYY-MM-DD HH24:MI:SS') WHERE id=$1")
            .bind(id).bind(serde_json::to_string(&history)?).bind(latest["time"].as_str().context("missing time")?)
            .bind(latest["info"].as_str().context("missing info")?).execute(&mut *tx).await?;
        sqlx::query("UPDATE logistics.update_items SET state='completed' WHERE job_id=$1 AND shipment_id=$2")
            .bind(job).bind(id).execute(&mut *tx).await?;
        sqlx::query("UPDATE core.unified_jobs SET status='completed',title='手动更新运单',updated_at=now()
            WHERE id=$1 AND NOT EXISTS(SELECT 1 FROM logistics.update_items WHERE job_id=$1 AND state='paused')")
            .bind(job).execute(&mut *tx).await?;
        tx.commit().await?;
    }
    Ok(ids.len())
}
