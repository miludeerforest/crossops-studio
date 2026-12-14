//! 认证提取器：`CurrentUser` / `AdminUser`
//! （等价 Python 端 `get_current_user` / `get_current_admin` 依赖）。

use crate::error::ApiError;
use crate::state::AppState;
use abp_core::domain::User;
use axum::{extract::FromRequestParts, http::request::Parts};

/// Only the unified session middleware can attach this identity.
#[derive(Clone)]
pub struct CurrentUser(pub User);

impl FromRequestParts<AppState> for CurrentUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<Self>()
            .cloned()
            .ok_or_else(|| ApiError::unauthorized("CrossOps session required"))
    }
}

/// 当前用户必须是管理员。
pub struct AdminUser(pub User);

impl FromRequestParts<AppState> for AdminUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let CurrentUser(user) = CurrentUser::from_request_parts(parts, state).await?;
        abp_infra::auth::require_admin(&user)?;
        Ok(Self(user))
    }
}
