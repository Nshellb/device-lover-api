use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};

use crate::admin_auth::{self, AdminSession, ClientMeta};
use crate::dto::{
    AdminChangePasswordRequest, AdminLoginRequest, AdminMeResponse, AdminRefreshRequest,
    AdminTokenResponse,
};
use crate::error::ApiResult;
use crate::extract::AppJson;
use crate::state::AppState;

#[utoipa::path(
    post,
    path = "/api/v1/admin/auth/login",
    tag = "admin-auth",
    request_body = AdminLoginRequest,
    responses(
        (status = 200, description = "Login succeeded", body = AdminTokenResponse),
        (status = 401, description = "Invalid credentials or disabled account", body = crate::error::ErrorEnvelope),
        (status = 423, description = "Locked after repeated failures", body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn login(
    State(state): State<AppState>,
    meta: ClientMeta,
    AppJson(request): AppJson<AdminLoginRequest>,
) -> ApiResult<Json<AdminTokenResponse>> {
    let tokens = admin_auth::login(&state, &request.login_id, &request.password, &meta).await?;
    Ok(Json(tokens.into()))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/auth/refresh",
    tag = "admin-auth",
    request_body = AdminRefreshRequest,
    responses(
        (status = 200, description = "Tokens refreshed. refreshToken is null during the concurrent-refresh grace window", body = AdminTokenResponse),
        (status = 401, description = "Refresh token invalid, expired, revoked, or reused", body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn refresh(
    State(state): State<AppState>,
    meta: ClientMeta,
    AppJson(request): AppJson<AdminRefreshRequest>,
) -> ApiResult<Json<AdminTokenResponse>> {
    let tokens = admin_auth::refresh(&state, &request.refresh_token, &meta).await?;
    Ok(Json(tokens.into()))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/auth/logout",
    tag = "admin-auth",
    request_body = AdminRefreshRequest,
    responses((status = 204, description = "Session revoked (idempotent)"))
)]
pub(crate) async fn logout(
    State(state): State<AppState>,
    meta: ClientMeta,
    AppJson(request): AppJson<AdminRefreshRequest>,
) -> ApiResult<StatusCode> {
    admin_auth::logout(&state, &request.refresh_token, &meta).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/me",
    tag = "admin-auth",
    security(("admin_bearer" = [])),
    responses(
        (status = 200, description = "Current admin", body = AdminMeResponse),
        (status = 401, description = "Missing, invalid, or revoked session", body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn me(
    State(state): State<AppState>,
    session: AdminSession,
) -> ApiResult<Json<AdminMeResponse>> {
    Ok(Json(admin_auth::me(&state, &session).await?))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/me/password",
    tag = "admin-auth",
    security(("admin_bearer" = [])),
    request_body = AdminChangePasswordRequest,
    responses(
        (status = 204, description = "Password changed; other sessions revoked. Refresh to get a token without the password-change flag"),
        (status = 400, description = "Current password wrong or new password violates policy", body = crate::error::ErrorEnvelope),
        (status = 401, description = "Missing or invalid token", body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn change_password(
    State(state): State<AppState>,
    session: AdminSession,
    meta: ClientMeta,
    AppJson(request): AppJson<AdminChangePasswordRequest>,
) -> ApiResult<StatusCode> {
    admin_auth::change_password(
        &state,
        &session,
        &request.current_password,
        &request.new_password,
        &meta,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/admin/auth/login", post(login))
        .route("/api/v1/admin/auth/refresh", post(refresh))
        .route("/api/v1/admin/auth/logout", post(logout))
        .route("/api/v1/admin/me", get(me))
        .route("/api/v1/admin/me/password", post(change_password))
}
