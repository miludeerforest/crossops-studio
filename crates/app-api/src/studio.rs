use super::*;
use abp_api::{extract::CurrentUser, AppState, Db, ProviderClient, Settings};
use axum::{
    extract::{Path, Request},
    http::Method,
};
use tower::ServiceExt;
use tower_http::services::ServeFile;

const MEDIA: &str = "/var/lib/crossops-media";

#[derive(Clone)]
struct Bridge {
    app: App,
    studio: AppState,
    online: bool,
}

pub async fn routes(app: App) -> anyhow::Result<Router> {
    let pool = PgPoolOptions::new()
        .max_connections(6)
        .after_connect(|conn, _| {
            Box::pin(async move {
                sqlx::query("SET search_path=studio,pg_catalog")
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect(&env::var("CROSSOPS_DATABASE_URL")?)
        .await?;
    sqlx::query("SELECT core_id FROM studio.users LIMIT 0")
        .execute(&pool)
        .await?;
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    // No legacy login, JWT issuance, Redis consumption, bootstrap or background recovery.
    let settings = Settings {
        uploads_dir: MEDIA.into(),
        secret_key: issue_token(),
        database_url: String::new(),
        access_token_expire_minutes: 0,
        admin_user: String::new(),
        admin_password: String::new(),
        force_reset_admin_password: false,
        redis_host: String::new(),
        redis_port: 0,
        redis_password: None,
        redis_db: 0,
        host: String::new(),
        port: 0,
        cors_origins: String::new(),
    };
    let studio = AppState {
        db: Db::new(pool),
        settings: Arc::new(settings),
        ws: abp_api::ws::WsManager::new(),
        ai: Arc::new(ProviderClient::new(http.clone())),
        http,
        redis: None,
    };
    let bridge = Bridge {
        app,
        studio: studio.clone(),
        online: env::var("CROSSOPS_CREATIVE_ONLINE").as_deref() == Ok("1"),
    };
    Ok(abp_api::routes::router(studio)
        .merge(
            Router::new()
                .route("/uploads/{folder}/{name}", get(media))
                .with_state(bridge.clone()),
        )
        .layer(DefaultBodyLimit::max(86 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(bridge, authorize))
        .layer(middleware::from_fn(protect)))
}

async fn authorize(
    State(b): State<Bridge>,
    mut request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let user = current(&b.app, request.headers()).await?;
    let path = request.uri().path();
    let read = matches!(*request.method(), Method::GET | Method::HEAD);
    if path == "/api/v1/login"
        || (path.starts_with("/api/v1/users") && (!read || user.role != "admin"))
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if path.starts_with("/ws/")
        && (path != "/ws/session"
            || !request
                .headers()
                .get(header::ORIGIN)
                .and_then(|value| value.to_str().ok())
                .is_some_and(origin_allowed))
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if !read {
        let action = path.strip_prefix("/api/v1/").ok_or(StatusCode::FORBIDDEN)?;
        let local = matches!(
            action,
            "user/profile"
                | "user/avatar"
                | "config"
                | "keywords/export-excel"
                | "merge-videos"
                | "admin/activities"
        ) || action.starts_with("keywords/history")
            || action == "queue"
            || (action.starts_with("queue/") && request.method() == Method::DELETE)
            || (action.starts_with("gallery/") && !action.ends_with("/review"));
        if !local && !b.online {
            return Ok((
                UNAVAILABLE,
                Json(json!({"detail":"外部生成、审核及同步尚未启用，未提交任务。"})),
            )
                .into_response());
        }
    }
    // Bind only by explicit core_id. An unrelated account with the same name never inherits an archive.
    let pool = &b.studio.db.pool;
    let mut id: Option<i32> = sqlx::query_scalar("SELECT id FROM users WHERE core_id=$1")
        .bind(user.id)
        .fetch_optional(pool)
        .await
        .map_err(|_| UNAVAILABLE)?;
    if id.is_none() {
        id=sqlx::query_scalar("INSERT INTO users(core_id,username,role,hashed_password,default_share) VALUES($1,$2,$3,'!',false) ON CONFLICT(core_id) DO UPDATE SET role=EXCLUDED.role RETURNING id").bind(user.id).bind(format!("crossops:{}",user.id)).bind(&user.role).fetch_optional(pool).await.map_err(|_|UNAVAILABLE)?;
    }
    let mut profile = b
        .studio
        .db
        .user_by_id(id.ok_or(UNAVAILABLE)?)
        .await
        .map_err(|_| UNAVAILABLE)?
        .ok_or(UNAVAILABLE)?;
    profile.username = user.username;
    profile.role = user.role;
    request.extensions_mut().insert(CurrentUser(profile));
    Ok(next.run(request).await)
}

/// Allowed browsers come from `CROSSOPS_PUBLIC_ORIGIN` (comma separated). Loopback is
/// always accepted so local builds keep working without a configured domain.
fn origin_allowed(origin: &str) -> bool {
    let value = origin.trim().trim_end_matches('/').to_ascii_lowercase();
    let configured = std::env::var("CROSSOPS_PUBLIC_ORIGIN").unwrap_or_default();
    configured
        .split(',')
        .map(|item| item.trim().trim_end_matches('/').to_ascii_lowercase())
        .chain(
            [
                "http://localhost",
                "https://localhost",
                "http://127.0.0.1",
                "https://127.0.0.1",
            ]
            .into_iter()
            .map(str::to_string),
        )
        .filter(|item| !item.is_empty())
        .any(|item| value == item || value.starts_with(&format!("{item}:")))
}

async fn media(
    State(b): State<Bridge>,
    axum::Extension(CurrentUser(u)): axum::Extension<CurrentUser>,
    Path((folder, name)): Path<(String, String)>,
    request: Request,
) -> Result<Response, StatusCode> {
    if !matches!(folder.as_str(), "gallery" | "queue" | "avatars")
        || name.contains(['/', '\\'])
        || !matches!(
            name.rsplit('.')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "mp4" | "webm" | "mov" | "mp3" | "wav"
        )
    {
        return Err(StatusCode::NOT_FOUND);
    }
    let url = format!("/uploads/{folder}/{name}");
    let visible:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM saved_images WHERE url=$1 AND(user_id=$2 OR is_shared OR $3)) OR EXISTS(SELECT 1 FROM video_queue WHERE (result_url=$1 OR preview_url=$1) AND (user_id=$2 OR is_shared OR $3)) OR EXISTS(SELECT 1 FROM users WHERE avatar=$1)").bind(&url).bind(u.id).bind(u.role=="admin").fetch_one(&b.studio.db.pool).await.map_err(|_|UNAVAILABLE)?;
    if !visible {
        return Err(StatusCode::NOT_FOUND);
    }
    let file = abp_api::services::media::uploads_path(&b.studio, &url);
    let mut res = ServeFile::new(file)
        .oneshot(request)
        .await
        .unwrap()
        .into_response();
    res.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        axum::http::HeaderValue::from_static("nosniff"),
    );
    Ok(res)
}
