use axum::{
    extract::{DefaultBodyLimit, State},
    http::{header, HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use platform_ai::Gateway;
use platform_auth::{digest, issue_token, verify, Check};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{postgres::PgPoolOptions, PgPool};
use std::{env, sync::Arc};
use tokio::sync::Semaphore;

mod accounts;
mod carrier_http;
mod carriers;
mod intake;
mod operations_api;
mod route_merge;
mod shipments;
mod studio;
mod tracking;

#[derive(Clone)]
struct App {
    db: PgPool,
    login_slots: Arc<Semaphore>,
    carrier_key: Option<Arc<carriers::Key>>,
    gateway: Option<Arc<Gateway>>,
}

#[derive(Serialize)]
struct User {
    id: i64,
    username: String,
    role: String,
    logistics_read: bool,
}

#[derive(Deserialize)]
struct Login {
    username: String,
    password: String,
}

const UNAUTHORIZED: StatusCode = StatusCode::UNAUTHORIZED;
const UNAVAILABLE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
const COOKIE: &str = "__Host-crossops";
const FLAGS: &str = "Path=/; HttpOnly; Secure; SameSite=Strict";

fn session(headers: &HeaderMap) -> Result<Vec<u8>, StatusCode> {
    let token = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|line| line.to_str().ok())
        .flat_map(|line| line.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE)
        .map(|(_, token)| token)
        .filter(|token| token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(UNAUTHORIZED)?;
    Ok(digest(token))
}

async fn current(app: &App, headers: &HeaderMap) -> Result<User, StatusCode> {
    let (id, username, role, logistics_read) = sqlx::query_as::<_, (i64, String, String, bool)>(
        "SELECT u.id, u.username, u.role, u.logistics_read FROM core.sessions s JOIN core.users u ON u.id=s.user_id
         WHERE s.token_digest=$1 AND s.expires_at>now() AND u.enabled",
    )
    .bind(session(headers)?)
    .fetch_optional(&app.db)
    .await
    .map_err(|_| UNAVAILABLE)?
    .ok_or(UNAUTHORIZED)?;
    Ok(User {
        id,
        username,
        role,
        logistics_read,
    })
}

async fn login(State(app): State<App>, Json(input): Json<Login>) -> Result<Response, StatusCode> {
    let permit = app
        .login_slots
        .try_acquire_owned()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    let (id, username, role, hash) = sqlx::query_as::<_, (i64, String, String, String)>(
        "SELECT id, username, role, password_hash FROM core.users WHERE username=$1 AND enabled",
    )
    .bind(input.username.trim())
    .fetch_optional(&app.db)
    .await
    .map_err(|_| UNAVAILABLE)?
    .ok_or(UNAUTHORIZED)?;
    let (old, result) = tokio::task::spawn_blocking(move || {
        let _slot = permit;
        let result = verify(&input.password, &hash);
        (hash, result)
    })
    .await
    .map_err(|_| UNAVAILABLE)?;
    let replacement = match result.map_err(|_| UNAVAILABLE)? {
        Check::Invalid => return Err(UNAUTHORIZED),
        Check::Upgrade(new) => Some(new),
        Check::Valid => None,
    };
    // Serialize rehash with session creation and reject a concurrent reset or disable.
    let mut tx = app.db.begin().await.map_err(|_| UNAVAILABLE)?;
    let logistics_read = sqlx::query_scalar::<_, bool>("SELECT logistics_read FROM core.users WHERE id=$1 AND password_hash=$2 AND enabled AND role=$3 AND username=$4 FOR UPDATE")
        .bind(id).bind(old).bind(&role).bind(&username).fetch_optional(&mut *tx).await.map_err(|_| UNAVAILABLE)?.ok_or(UNAUTHORIZED)?;
    if let Some(hash) = replacement {
        sqlx::query("UPDATE core.users SET password_hash=$1 WHERE id=$2")
            .bind(hash)
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(|_| UNAVAILABLE)?;
    }
    let token = issue_token();
    sqlx::query("DELETE FROM core.sessions WHERE user_id=$1 AND expires_at<=now()")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(|_| UNAVAILABLE)?;
    sqlx::query("INSERT INTO core.sessions(token_digest,user_id,expires_at) VALUES ($1,$2,now()+interval '12 hours')")
        .bind(digest(&token)).bind(id).execute(&mut *tx).await.map_err(|_| UNAVAILABLE)?;
    tx.commit().await.map_err(|_| UNAVAILABLE)?;
    let cookie = format!("{COOKIE}={token}; {FLAGS}; Max-Age=43200");
    Ok((
        [(header::SET_COOKIE, cookie)],
        Json(User {
            id,
            username,
            role,
            logistics_read,
        }),
    )
        .into_response())
}

async fn me(State(app): State<App>, headers: HeaderMap) -> Result<Json<User>, StatusCode> {
    current(&app, &headers).await.map(Json)
}

async fn logout(State(app): State<App>, headers: HeaderMap) -> Result<Response, StatusCode> {
    if let Ok(key) = session(&headers) {
        sqlx::query("DELETE FROM core.sessions WHERE token_digest=$1")
            .bind(key)
            .execute(&app.db)
            .await
            .map_err(|_| UNAVAILABLE)?;
    }
    Ok((
        StatusCode::NO_CONTENT,
        [(header::SET_COOKIE, format!("{COOKIE}=; {FLAGS}; Max-Age=0"))],
    )
        .into_response())
}

async fn jobs(State(app): State<App>, headers: HeaderMap) -> Result<Json<Value>, StatusCode> {
    let owner = current(&app, &headers).await?;
    let rows = sqlx::query_as::<_, (String, String, String, String, i64)>(
        "WITH own AS (SELECT id FROM studio.users WHERE core_id=$1)
         SELECT id, domain, title, status, (extract(epoch FROM changed)*1000)::bigint FROM (
            SELECT id::text, domain, title, status, updated_at AS changed FROM core.unified_jobs WHERE owner_id=$1
            UNION ALL SELECT 'IMG-'||id, 'studio', '图片 · '||coalesce(nullif(category,''),'未分类'), 'completed', created_at AT TIME ZONE 'UTC'
                FROM studio.saved_images WHERE user_id IN (SELECT id FROM own)
            UNION ALL SELECT 'VID-'||id, 'studio', '视频 · '||coalesce(nullif(category,''),'未分类'),
                CASE WHEN status IN ('done','archived') THEN 'completed' WHEN status='processing' THEN 'running' WHEN status='pending' THEN 'queued' ELSE 'failed' END, created_at AT TIME ZONE 'UTC'
                FROM studio.video_queue WHERE user_id IN (SELECT id FROM own)
            UNION ALL SELECT 'RUN-'||id, 'studio', kind,
                CASE WHEN status IN ('done','completed','succeeded') THEN 'completed' WHEN status IN ('pending','queued') THEN 'queued' WHEN status IN ('running','processing') THEN 'running' ELSE 'failed' END, updated_at AT TIME ZONE 'UTC'
                FROM studio.task_runs WHERE user_id IN (SELECT id FROM own)
         ) AS timeline ORDER BY changed DESC NULLS LAST,id DESC LIMIT 50",
    )
    .bind(owner.id)
    .fetch_all(&app.db)
    .await
    .map_err(|_| UNAVAILABLE)?;
    Ok(Json(Value::Array(rows.into_iter().map(|(id,domain,title,status,updated)| {
        json!({"id":id.to_string(),"domain":domain,"title":title,"status":status,"updated":updated})
    }).collect())))
}

async fn system(State(app): State<App>, headers: HeaderMap) -> Result<Json<Value>, StatusCode> {
    if current(&app, &headers).await?.role != "admin" {
        return Err(StatusCode::FORBIDDEN);
    }
    let carriers = carriers::summary(&app).await?;
    let status = json!({
        "aiConfigured": app.gateway.is_some(),
        "carriers": carriers,
        "vaultReady": app.carrier_key.is_some(),
        "trackingEnabled": false,
    });
    Ok(Json(status))
}

async fn protect(req: axum::extract::Request, next: Next) -> Response {
    // Require a non-simple header on writes. No cross-origin CORS grants.
    if !matches!(
        *req.method(),
        axum::http::Method::GET | axum::http::Method::HEAD
    ) && req.headers().get("x-crossops").is_none_or(|v| v != "1")
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut res = next.run(req).await;
    res.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    res
}

fn router(app: App) -> Router {
    Router::new()
        .route("/api/v2/auth/login", post(login))
        .route("/api/v2/auth/me", get(me))
        .route("/api/v2/auth/logout", post(logout))
        .route("/api/v2/auth/password", post(accounts::change_password))
        .route("/api/v2/dashboard/jobs", get(jobs))
        .route("/api/v2/system/status", get(system))
        .route("/api/v2/admin/mcp/reveal", post(operations_api::reveal))
        .route("/api/v2/admin/carriers/{code}", post(carriers::save))
        .route(
            "/api/v2/logistics/updates/{job}/check",
            post(carriers::check_batch),
        )
        .route(
            "/api/v2/admin/users",
            get(accounts::list).post(accounts::create),
        )
        .route("/api/v2/admin/users/{id}/access", post(accounts::access))
        .route("/api/v2/logistics/shipments", get(shipments::list))
        .route(
            "/api/v2/logistics/shipments/{id}/route-history",
            get(shipments::history),
        )
        .route("/api/v2/logistics/export", get(shipments::export))
        .route(
            "/api/v2/logistics/updates",
            get(intake::queue).post(intake::enqueue),
        )
        .route("/api/v2/logistics/import", post(intake::confirm))
        .layer(DefaultBodyLimit::max(8192))
        .route(
            "/api/v2/logistics/preview",
            post(intake::preview).layer(DefaultBodyLimit::max(4 * 1024 * 1024)),
        )
        .layer(middleware::from_fn(protect))
        .with_state(app)
}

fn gateway() -> anyhow::Result<Option<Arc<Gateway>>> {
    let base = match env::var("CROSSOPS_AI_URL") {
        Err(env::VarError::NotPresent) => return Ok(None),
        value => value?,
    };
    Ok(Some(Arc::new(Gateway::new(
        &base,
        env::var("CROSSOPS_AI_CONCURRENCY")?.parse()?,
        env::var("CROSSOPS_AI_PER_ACCOUNT")?.parse()?,
    )?)))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    if env::args_os().len() > 1 {
        return tracking::command(env::args().skip(1)).await;
    }
    let db = PgPoolOptions::new()
        .max_connections(8)
        .connect(&env::var("CROSSOPS_DATABASE_URL")?)
        .await?;
    let ready: bool = sqlx::query_scalar(
        "SELECT current_database()='crossops_db'
            AND to_regclass('core.sessions') IS NOT NULL
            AND to_regclass('core.unified_jobs') IS NOT NULL
            AND to_regclass('logistics.shipments') IS NOT NULL
            AND to_regclass('logistics.update_items') IS NOT NULL
            AND EXISTS (SELECT FROM information_schema.columns WHERE table_schema='logistics'
                AND table_name='carrier_accounts' AND column_name='login_guard')
            AND EXISTS (SELECT FROM information_schema.columns WHERE table_schema='core'
                AND table_name='users' AND column_name='logistics_read')",
    )
    .fetch_one(&db)
    .await?;
    anyhow::ensure!(
        ready,
        "Expected crossops_db with core and logistics migrations"
    );
    let app = App {
        db,
        gateway: gateway()?,
        carrier_key: carriers::load_key()?,
        login_slots: Arc::new(Semaphore::new(4)),
    };
    let studio = studio::routes(app.clone()).await?;
    let port = env::var("CROSSOPS_HTTP_PORT")
        .unwrap_or_else(|_| "18766".into())
        .parse::<u16>()?;
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    let ops = operations_api::routes(app.clone()).await?;
    let mcp = operations::mcp::router(
        app.db.clone(),
        env::var("CROSSOPS_MCP_TOKEN").ok().as_deref(),
    )?;
    axum::serve(
        listener,
        router(app)
            .nest("/api/v2/studio", studio)
            .nest("/api/v2/ops", ops)
            .nest("/api/v2/mcp", mcp),
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    #[tokio::test]
    async fn routes_reject_anonymous_reads_and_simple_posts_before_db_access() {
        let app = router(App {
            db: PgPoolOptions::new()
                .connect_lazy("postgres://localhost/crossops_db")
                .unwrap(),
            gateway: None,
            carrier_key: None,
            login_slots: Arc::new(Semaphore::new(1)),
        });
        for path in [
            "auth/me",
            "dashboard/jobs",
            "system/status",
            "admin/users",
            "logistics/shipments",
            "logistics/shipments/1/route-history",
            "logistics/export",
            "logistics/updates",
        ] {
            let req = Request::get(format!("/api/v2/{path}"))
                .body(Body::empty())
                .unwrap();
            let res = app.clone().oneshot(req).await.unwrap();
            assert_eq!(res.status(), UNAUTHORIZED);
            assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
        }
        for path in ["login", "logout"] {
            let req = Request::post(format!("/api/v2/auth/{path}"))
                .body(Body::empty())
                .unwrap();
            assert_eq!(
                app.clone().oneshot(req).await.unwrap().status(),
                StatusCode::FORBIDDEN
            );
        }
        let req = Request::post("/api/v2/auth/logout")
            .header("x-crossops", "1")
            .body(Body::empty())
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::NO_CONTENT);
        assert!(res.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("Max-Age=0"));
    }
}
