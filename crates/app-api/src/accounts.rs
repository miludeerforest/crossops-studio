use super::{current, App, UNAVAILABLE};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

async fn admin(app: &App, headers: &HeaderMap) -> Result<(), StatusCode> {
    if current(app, headers).await?.role != "admin" {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(())
}

pub async fn list(State(app): State<App>, headers: HeaderMap) -> Result<Json<Value>, StatusCode> {
    admin(&app, &headers).await?;
    let users = sqlx::query_as::<_, (i64, String, String, String, bool, bool)>(
        "SELECT id,username,role,source,enabled,logistics_read FROM core.users ORDER BY id",
    )
    .fetch_all(&app.db)
    .await
    .map_err(|_| UNAVAILABLE)?;
    Ok(Json(Value::Array(users.into_iter().map(|(id,username,role,source,enabled,logistics_read)|{
        json!({"id":id.to_string(),"username":username,"role":role,"source":source,"enabled":enabled,"logistics_read":logistics_read})
    }).collect())))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewAccount {
    username: String,
    password: String,
}

pub async fn create(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<NewAccount>,
) -> Result<StatusCode, StatusCode> {
    admin(&app, &headers).await?;
    let username = input.username.trim();
    if username.is_empty()
        || username.chars().count() > 64
        || username.chars().any(char::is_control)
        || !(12..=256).contains(&input.password.chars().count())
        || input.password.trim().is_empty()
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let slot = app
        .login_slots
        .try_acquire_owned()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    let hashed = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        platform_auth::hash(&input.password)
    })
    .await
    .map_err(|_| UNAVAILABLE)?
    .map_err(|_| UNAVAILABLE)?;
    let result=sqlx::query("INSERT INTO core.users (username,password_hash,source) VALUES ($1,$2,'local') ON CONFLICT (username) DO NOTHING")
        .bind(username).bind(hashed).execute(&app.db).await.map_err(|_|UNAVAILABLE)?;
    if result.rows_affected() == 0 {
        return Err(StatusCode::CONFLICT);
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct ChangePassword {
    current_password: String,
    new_password: String,
}

pub async fn change_password(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<ChangePassword>,
) -> Result<StatusCode, StatusCode> {
    let user = current(&app, &headers).await?;
    if !(12..=256).contains(&input.new_password.chars().count())
        || input.new_password.trim().is_empty()
        || input.new_password == input.current_password
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let old: String = sqlx::query_scalar("SELECT password_hash FROM core.users WHERE id=$1")
        .bind(user.id)
        .fetch_one(&app.db)
        .await
        .map_err(|_| UNAVAILABLE)?;
    let slot = app
        .login_slots
        .try_acquire_owned()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    let (old, new) = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        let verified =
            platform_auth::verify(&input.current_password, &old).map_err(|_| UNAVAILABLE)?;
        if matches!(verified, platform_auth::Check::Invalid) {
            return Err(StatusCode::FORBIDDEN);
        }
        Ok((
            old,
            platform_auth::hash(&input.new_password).map_err(|_| UNAVAILABLE)?,
        ))
    })
    .await
    .map_err(|_| UNAVAILABLE)??;
    let mut tx = app.db.begin().await.map_err(|_| UNAVAILABLE)?;
    let result=sqlx::query("UPDATE core.users SET password_hash=$1 WHERE id=$2 AND enabled AND password_hash=$3 AND EXISTS (SELECT FROM core.sessions WHERE user_id=$2 AND token_digest=$4 AND expires_at>now())").bind(new).bind(user.id).bind(old).bind(super::session(&headers)?).execute(&mut *tx).await.map_err(|_|UNAVAILABLE)?;
    if result.rows_affected() != 1 {
        return Err(StatusCode::CONFLICT);
    }
    sqlx::query("DELETE FROM core.sessions WHERE user_id=$1")
        .bind(user.id)
        .execute(&mut *tx)
        .await
        .map_err(|_| UNAVAILABLE)?;
    tx.commit().await.map_err(|_| UNAVAILABLE)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Access {
    enabled: Option<bool>,
    logistics_read: Option<bool>,
}

pub async fn access(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(input): Json<Access>,
) -> Result<StatusCode, StatusCode> {
    admin(&app, &headers).await?;
    if input.enabled.is_none() && input.logistics_read.is_none() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let mut tx = app.db.begin().await.map_err(|_| UNAVAILABLE)?;
    // Only ordinary accounts are editable. Do not allow role changes through this endpoint.
    let result=sqlx::query("UPDATE core.users SET enabled=coalesce($2,enabled),logistics_read=coalesce($3,logistics_read) WHERE id=$1 AND role='user'")
        .bind(id).bind(input.enabled).bind(input.logistics_read).execute(&mut *tx).await.map_err(|_|UNAVAILABLE)?;
    if result.rows_affected() == 0 {
        return Err(StatusCode::NOT_FOUND);
    }
    sqlx::query("DELETE FROM core.sessions WHERE user_id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(|_| UNAVAILABLE)?;
    tx.commit().await.map_err(|_| UNAVAILABLE)?;
    Ok(StatusCode::NO_CONTENT)
}
