use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, patch, post};
use axum::{Json, Router};

use crate::admin_auth::{self, AuditActor, ClientMeta, OwnerAuth};
use crate::dto::{
    AdminAccountResponse, AdminAuditEventResponse, CreateAdminAccountRequest,
    CreatedAdminAccountResponse, ResetAdminPasswordResponse, UpdateAdminAccountRequest,
};
use crate::error::{ApiResult, AppError};
use crate::extract::AppJson;
use crate::state::AppState;
use uuid::Uuid;

#[utoipa::path(
    get,
    path = "/api/v1/admin/accounts",
    tag = "admin-accounts",
    security(("admin_bearer" = [])),
    responses(
        (status = 200, description = "All admin accounts, active first", body = [AdminAccountResponse]),
        (status = 401, body = crate::error::ErrorEnvelope),
        (status = 403, description = "Owner only", body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn list_accounts(
    OwnerAuth(_owner): OwnerAuth,
    State(state): State<AppState>,
) -> ApiResult<Json<Vec<AdminAccountResponse>>> {
    Ok(Json(admin_auth::list_accounts(&state).await?))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/accounts",
    tag = "admin-accounts",
    security(("admin_bearer" = [])),
    request_body = CreateAdminAccountRequest,
    responses(
        (status = 201, description = "Account created with a one-time temporary password", body = CreatedAdminAccountResponse),
        (status = 400, body = crate::error::ErrorEnvelope),
        (status = 401, body = crate::error::ErrorEnvelope),
        (status = 403, description = "Owner only", body = crate::error::ErrorEnvelope),
        (status = 409, description = "loginId already exists", body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn create_account(
    OwnerAuth(owner): OwnerAuth,
    meta: ClientMeta,
    State(state): State<AppState>,
    AppJson(request): AppJson<CreateAdminAccountRequest>,
) -> ApiResult<(StatusCode, Json<CreatedAdminAccountResponse>)> {
    let actor = AuditActor::admin(owner.admin_id, &meta);
    let (account, temporary_password) =
        admin_auth::create_account(&state, &actor, &request).await?;
    Ok((
        StatusCode::CREATED,
        Json(CreatedAdminAccountResponse {
            account,
            temporary_password,
        }),
    ))
}

#[utoipa::path(
    patch,
    path = "/api/v1/admin/accounts/{id}",
    tag = "admin-accounts",
    security(("admin_bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = UpdateAdminAccountRequest,
    responses(
        (status = 200, description = "Updated. A role change revokes the account's sessions", body = AdminAccountResponse),
        (status = 400, description = "Invalid input or own role change", body = crate::error::ErrorEnvelope),
        (status = 401, body = crate::error::ErrorEnvelope),
        (status = 403, description = "Owner only", body = crate::error::ErrorEnvelope),
        (status = 404, body = crate::error::ErrorEnvelope),
        (status = 409, description = "Would leave no active owner", body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn update_account(
    OwnerAuth(owner): OwnerAuth,
    meta: ClientMeta,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    AppJson(request): AppJson<UpdateAdminAccountRequest>,
) -> ApiResult<Json<AdminAccountResponse>> {
    let actor = AuditActor::admin(owner.admin_id, &meta);
    Ok(Json(
        admin_auth::update_account(&state, &actor, id, &request).await?,
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/accounts/{id}/reset-password",
    tag = "admin-accounts",
    security(("admin_bearer" = [])),
    params(("id" = Uuid, Path)),
    responses(
        (status = 200, description = "New one-time temporary password; lock cleared, sessions revoked", body = ResetAdminPasswordResponse),
        (status = 400, description = "Own account (use /me/password)", body = crate::error::ErrorEnvelope),
        (status = 401, body = crate::error::ErrorEnvelope),
        (status = 403, description = "Owner only", body = crate::error::ErrorEnvelope),
        (status = 404, body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn reset_password(
    OwnerAuth(owner): OwnerAuth,
    meta: ClientMeta,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<ResetAdminPasswordResponse>> {
    let actor = AuditActor::admin(owner.admin_id, &meta);
    let temporary_password = admin_auth::reset_password(&state, &actor, id).await?;
    Ok(Json(ResetAdminPasswordResponse { temporary_password }))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/accounts/{id}/unlock",
    tag = "admin-accounts",
    security(("admin_bearer" = [])),
    params(("id" = Uuid, Path)),
    responses(
        (status = 200, description = "Login lock cleared", body = AdminAccountResponse),
        (status = 401, body = crate::error::ErrorEnvelope),
        (status = 403, description = "Owner only", body = crate::error::ErrorEnvelope),
        (status = 404, body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn unlock_account(
    OwnerAuth(owner): OwnerAuth,
    meta: ClientMeta,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<AdminAccountResponse>> {
    let actor = AuditActor::admin(owner.admin_id, &meta);
    Ok(Json(admin_auth::unlock_account(&state, &actor, id).await?))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/accounts/{id}/otp/reset",
    tag = "admin-accounts",
    security(("admin_bearer" = [])),
    params(("id" = Uuid, Path)),
    responses(
        (status = 200, description = "Two-factor authentication removed; sessions revoked. Owners must set it up again on next login", body = AdminAccountResponse),
        (status = 400, description = "Own account", body = crate::error::ErrorEnvelope),
        (status = 401, body = crate::error::ErrorEnvelope),
        (status = 403, description = "Owner only", body = crate::error::ErrorEnvelope),
        (status = 404, body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn reset_otp(
    OwnerAuth(owner): OwnerAuth,
    meta: ClientMeta,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<AdminAccountResponse>> {
    let actor = AuditActor::admin(owner.admin_id, &meta);
    Ok(Json(admin_auth::reset_otp(&state, &actor, id).await?))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/accounts/{id}/disable",
    tag = "admin-accounts",
    security(("admin_bearer" = [])),
    params(("id" = Uuid, Path)),
    responses(
        (status = 200, description = "Disabled (BO \"delete\"). Sessions revoked; login refused. Idempotent", body = AdminAccountResponse),
        (status = 400, description = "Own account", body = crate::error::ErrorEnvelope),
        (status = 401, body = crate::error::ErrorEnvelope),
        (status = 403, description = "Owner only", body = crate::error::ErrorEnvelope),
        (status = 404, body = crate::error::ErrorEnvelope),
        (status = 409, description = "Would leave no active owner", body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn disable_account(
    OwnerAuth(owner): OwnerAuth,
    meta: ClientMeta,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<AdminAccountResponse>> {
    let actor = AuditActor::admin(owner.admin_id, &meta);
    Ok(Json(admin_auth::disable_account(&state, &actor, id).await?))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/accounts/{id}/enable",
    tag = "admin-accounts",
    security(("admin_bearer" = [])),
    params(("id" = Uuid, Path)),
    responses(
        (status = 200, description = "Active again (password kept, lock cleared). Idempotent", body = AdminAccountResponse),
        (status = 401, body = crate::error::ErrorEnvelope),
        (status = 403, description = "Owner only", body = crate::error::ErrorEnvelope),
        (status = 404, body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn enable_account(
    OwnerAuth(owner): OwnerAuth,
    meta: ClientMeta,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<AdminAccountResponse>> {
    let actor = AuditActor::admin(owner.admin_id, &meta);
    Ok(Json(admin_auth::enable_account(&state, &actor, id).await?))
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/audit-events",
    tag = "admin-accounts",
    security(("admin_bearer" = [])),
    params(
        ("targetId" = Option<Uuid>, Query, description = "Only events for this account"),
        ("before" = Option<i64>, Query, description = "Events older than this id (last id of the previous page)"),
        ("limit" = Option<i64>, Query, description = "1–200; defaults to 50")
    ),
    responses(
        (status = 200, description = "Account management audit events, newest first", body = [AdminAuditEventResponse]),
        (status = 400, body = crate::error::ErrorEnvelope),
        (status = 401, body = crate::error::ErrorEnvelope),
        (status = 403, description = "Owner only", body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn list_audit_events(
    OwnerAuth(_owner): OwnerAuth,
    State(state): State<AppState>,
    RawQuery(raw_query): RawQuery,
) -> ApiResult<Json<Vec<AdminAuditEventResponse>>> {
    let mut target_id = None;
    let mut before = None;
    let mut limit = None;
    for (key, value) in url::form_urlencoded::parse(raw_query.unwrap_or_default().as_bytes()) {
        let duplicate = match key.as_ref() {
            "targetId" => target_id
                .replace(
                    value
                        .parse::<Uuid>()
                        .map_err(|_| AppError::Validation("targetId must be a UUID".into()))?,
                )
                .is_some(),
            "before" => before
                .replace(
                    value
                        .parse::<i64>()
                        .map_err(|_| AppError::Validation("before must be an integer".into()))?,
                )
                .is_some(),
            "limit" => limit
                .replace(
                    value
                        .parse::<i64>()
                        .map_err(|_| AppError::Validation("limit must be an integer".into()))?,
                )
                .is_some(),
            _ => {
                return Err(AppError::Validation(format!(
                    "unsupported query parameter: {key}"
                )));
            }
        };
        if duplicate {
            return Err(AppError::Validation(format!(
                "query parameter may only appear once: {key}"
            )));
        }
    }

    Ok(Json(
        admin_auth::list_audit_events(&state, target_id, before, limit).await?,
    ))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/admin/accounts",
            get(list_accounts).post(create_account),
        )
        .route("/api/v1/admin/accounts/{id}", patch(update_account))
        .route(
            "/api/v1/admin/accounts/{id}/reset-password",
            post(reset_password),
        )
        .route("/api/v1/admin/accounts/{id}/unlock", post(unlock_account))
        .route("/api/v1/admin/accounts/{id}/otp/reset", post(reset_otp))
        .route("/api/v1/admin/accounts/{id}/disable", post(disable_account))
        .route("/api/v1/admin/accounts/{id}/enable", post(enable_account))
        .route("/api/v1/admin/audit-events", get(list_audit_events))
}
