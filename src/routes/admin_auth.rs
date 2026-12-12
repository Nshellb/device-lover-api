//! BO 관리자 인증. 세션은 API가 심는 httpOnly 쿠키(bo_at·bo_rt)로 유지한다.
//! 브라우저가 직접 부르므로 쿠키를 쓰는 변경 요청은 허용된 출처(Origin)만 받는다.

use axum::extract::{Query, State};
use axum::http::header::{AUTHORIZATION, LOCATION, ORIGIN, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::admin_auth::{
    self, AdminSession, ClientMeta, IssuedTokens, REFRESH_TOKEN_COOKIE, cleared_cookies,
    read_cookie, require_allowed_origin, session_cookies,
};
use crate::dto::{
    AdminChangePasswordRequest, AdminLoginRequest, AdminMeResponse, AdminOtpDisableRequest,
    AdminOtpEnableRequest, AdminOtpEnabledResponse, AdminOtpSetupResponse, AdminSessionResponse,
};
use crate::error::{ApiResult, AppError};
use crate::extract::AppJson;
use crate::state::AppState;

#[utoipa::path(
    post,
    path = "/api/v1/admin/auth/login",
    tag = "admin-auth",
    request_body = AdminLoginRequest,
    responses(
        (status = 200, description = "Login succeeded. Sets the bo_at and bo_rt httpOnly cookies", body = AdminSessionResponse),
        (status = 401, description = "Invalid credentials or disabled account (`unauthorized`); password correct but OTP needed (`otp_required`); OTP or recovery code wrong (`invalid_otp`)", body = crate::error::ErrorEnvelope),
        (status = 403, description = "Origin not allowed", body = crate::error::ErrorEnvelope),
        (status = 423, description = "Locked after repeated failures", body = crate::error::ErrorEnvelope),
        (status = 429, description = "Too many login attempts", body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    meta: ClientMeta,
    AppJson(request): AppJson<AdminLoginRequest>,
) -> ApiResult<Response> {
    // 쿠키가 없는 요청이라 CSRF 대상은 아니지만, 다른 사이트가 남의 계정으로 로그인시키는 걸 막는다.
    if headers.contains_key(ORIGIN) {
        require_allowed_origin(&state.settings.admin_origins, &Method::POST, &headers)?;
    }
    let tokens = admin_auth::login(
        &state,
        &request.login_id,
        &request.password,
        request.otp.as_deref(),
        &meta,
    )
    .await?;
    session_response(&state, &tokens)
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/auth/refresh",
    tag = "admin-auth",
    responses(
        (status = 200, description = "Tokens rotated from the bo_rt cookie. During the concurrent-refresh grace window only bo_at is reset", body = AdminSessionResponse),
        (status = 401, description = "Refresh token missing, invalid, expired, revoked, or reused. Session cookies are cleared", body = crate::error::ErrorEnvelope),
        (status = 403, description = "Origin not allowed", body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn refresh(
    State(state): State<AppState>,
    headers: HeaderMap,
    meta: ClientMeta,
) -> ApiResult<Response> {
    require_allowed_origin(&state.settings.admin_origins, &Method::POST, &headers)?;
    match rotate(&state, &headers, &meta).await {
        Ok(tokens) => session_response(&state, &tokens),
        Err(AppError::Unauthorized) => Ok(with_cookies(
            AppError::Unauthorized.into_response(),
            cleared_cookies(&state.settings.admin)?,
        )),
        Err(error) => Err(error),
    }
}

#[derive(Deserialize, utoipa::IntoParams)]
pub(crate) struct RefreshRedirectQuery {
    /// refresh 뒤 돌아갈 절대 URL. 출처가 `CORS_ALLOWED_ORIGINS`에 있어야 한다.
    return_to: String,
}

/// 화면 이동 중 AT가 만료되면 BO가 브라우저를 여기로 보낸다. 쿠키를 회전하고 `return_to`로 되돌린다.
/// 세션이 죽었으면 쿠키를 지우고, DB 장애 등이면 쿠키를 그대로 둔 채 되돌린다(BO가 로그인 화면으로 보낸다).
#[utoipa::path(
    get,
    path = "/api/v1/admin/auth/refresh",
    tag = "admin-auth",
    params(RefreshRedirectQuery),
    responses(
        (status = 303, description = "Cookies rotated (or cleared when the session is gone); redirects to return_to"),
        (status = 400, description = "return_to is not under an allowed origin", body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn refresh_redirect(
    State(state): State<AppState>,
    headers: HeaderMap,
    meta: ClientMeta,
    Query(query): Query<RefreshRedirectQuery>,
) -> ApiResult<Response> {
    let return_to = allowed_return_to(&state.settings.admin_origins, &query.return_to)?;
    let cookies = match rotate(&state, &headers, &meta).await {
        Ok(tokens) => session_cookies(&state.settings.admin, &tokens)?,
        Err(AppError::Unauthorized) => cleared_cookies(&state.settings.admin)?,
        Err(error) => {
            tracing::warn!(%error, "refresh redirect failed; returning without new cookies");
            Vec::new()
        }
    };
    let location = HeaderValue::from_str(&return_to).map_err(|_| AppError::Internal)?;
    Ok(with_cookies(
        (StatusCode::SEE_OTHER, [(LOCATION, location)]).into_response(),
        cookies,
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/auth/logout",
    tag = "admin-auth",
    responses(
        (status = 204, description = "Session from the bo_rt cookie revoked (idempotent); session cookies cleared"),
        (status = 403, description = "Origin not allowed", body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
    meta: ClientMeta,
) -> ApiResult<Response> {
    require_allowed_origin(&state.settings.admin_origins, &Method::POST, &headers)?;
    if let Some(refresh_token) = read_cookie(&headers, REFRESH_TOKEN_COOKIE) {
        admin_auth::logout(&state, refresh_token, &meta).await?;
    }
    Ok(with_cookies(
        StatusCode::NO_CONTENT.into_response(),
        cleared_cookies(&state.settings.admin)?,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DevLoginRequest {
    login_id: String,
}

/// 개발 전용 로그인: `Authorization: Bearer <ADMIN_DEV_TOKEN>`이면 비밀번호 없이 세션 쿠키를 준다.
/// 토큰이 설정되지 않았으면(릴리스 빌드는 항상) 없는 경로처럼 404.
pub(crate) async fn dev_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    meta: ClientMeta,
    AppJson(request): AppJson<DevLoginRequest>,
) -> ApiResult<Response> {
    let expected = state
        .settings
        .admin
        .dev_token
        .as_deref()
        .ok_or(AppError::NotFound)?;
    let given = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    // 비교 시간으로 토큰이 드러나지 않게 해시끼리 비교한다.
    if !given.is_some_and(|given| Sha256::digest(given) == Sha256::digest(expected)) {
        return Err(AppError::Unauthorized);
    }
    if headers.contains_key(ORIGIN) {
        require_allowed_origin(&state.settings.admin_origins, &Method::POST, &headers)?;
    }
    let tokens = admin_auth::dev_login(&state, &request.login_id, &meta).await?;
    session_response(&state, &tokens)
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/me",
    tag = "admin-auth",
    security(("admin_bearer" = []), ("admin_cookie" = [])),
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
    security(("admin_bearer" = []), ("admin_cookie" = [])),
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

#[utoipa::path(
    post,
    path = "/api/v1/admin/me/otp/setup",
    tag = "admin-auth",
    security(("admin_bearer" = []), ("admin_cookie" = [])),
    responses(
        (status = 200, description = "New secret pending confirmation. Show the QR, then confirm with /otp/enable", body = AdminOtpSetupResponse),
        (status = 401, body = crate::error::ErrorEnvelope),
        (status = 403, description = "Password change required first", body = crate::error::ErrorEnvelope),
        (status = 409, description = "Already enabled; disable first", body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn begin_otp_setup(
    State(state): State<AppState>,
    session: AdminSession,
) -> ApiResult<Json<AdminOtpSetupResponse>> {
    Ok(Json(admin_auth::begin_otp_setup(&state, &session).await?))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/me/otp/enable",
    tag = "admin-auth",
    security(("admin_bearer" = []), ("admin_cookie" = [])),
    request_body = AdminOtpEnableRequest,
    responses(
        (status = 200, description = "Enabled. Recovery codes are shown only here. Other sessions revoked; refresh to clear the setup flag", body = AdminOtpEnabledResponse),
        (status = 400, description = "Code wrong or setup expired", body = crate::error::ErrorEnvelope),
        (status = 401, body = crate::error::ErrorEnvelope),
        (status = 409, description = "Already enabled or setup restarted elsewhere", body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn enable_otp(
    State(state): State<AppState>,
    session: AdminSession,
    meta: ClientMeta,
    AppJson(request): AppJson<AdminOtpEnableRequest>,
) -> ApiResult<Json<AdminOtpEnabledResponse>> {
    Ok(Json(
        admin_auth::enable_otp(&state, &session, &request.code, &meta).await?,
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/me/otp/disable",
    tag = "admin-auth",
    security(("admin_bearer" = []), ("admin_cookie" = [])),
    request_body = AdminOtpDisableRequest,
    responses(
        (status = 204, description = "Disabled (owners must set it up again before other APIs)"),
        (status = 400, description = "Password or code wrong", body = crate::error::ErrorEnvelope),
        (status = 401, body = crate::error::ErrorEnvelope),
        (status = 429, description = "Too many failed attempts", body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn disable_otp(
    State(state): State<AppState>,
    session: AdminSession,
    meta: ClientMeta,
    AppJson(request): AppJson<AdminOtpDisableRequest>,
) -> ApiResult<StatusCode> {
    admin_auth::disable_otp(
        &state,
        &session,
        &request.current_password,
        &request.code,
        &meta,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/admin/auth/login", post(login))
        .route(
            "/api/v1/admin/auth/refresh",
            post(refresh).get(refresh_redirect),
        )
        .route("/api/v1/admin/auth/logout", post(logout))
        .route("/api/v1/admin/auth/dev-login", post(dev_login))
        .route("/api/v1/admin/me", get(me))
        .route("/api/v1/admin/me/password", post(change_password))
        .route("/api/v1/admin/me/otp/setup", post(begin_otp_setup))
        .route("/api/v1/admin/me/otp/enable", post(enable_otp))
        .route("/api/v1/admin/me/otp/disable", post(disable_otp))
}

async fn rotate(
    state: &AppState,
    headers: &HeaderMap,
    meta: &ClientMeta,
) -> Result<IssuedTokens, AppError> {
    let refresh_token = read_cookie(headers, REFRESH_TOKEN_COOKIE).ok_or(AppError::Unauthorized)?;
    admin_auth::refresh(state, refresh_token, meta).await
}

fn session_response(state: &AppState, tokens: &IssuedTokens) -> ApiResult<Response> {
    Ok(with_cookies(
        Json(AdminSessionResponse::from(tokens)).into_response(),
        session_cookies(&state.settings.admin, tokens)?,
    ))
}

fn with_cookies(mut response: Response, cookies: Vec<HeaderValue>) -> Response {
    for cookie in cookies {
        response.headers_mut().append(SET_COOKIE, cookie);
    }
    response
}

fn allowed_return_to(admin_origins: &[String], value: &str) -> Result<String, AppError> {
    let url = url::Url::parse(value)
        .map_err(|_| AppError::Validation("return_to must be an absolute URL".into()))?;
    let origin = url.origin().ascii_serialization();
    if !admin_origins.iter().any(|allowed| *allowed == origin) {
        return Err(AppError::Validation(
            "return_to is not under an allowed origin".into(),
        ));
    }
    Ok(url.to_string())
}
