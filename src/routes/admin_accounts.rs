use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, patch, post};
use axum::{Json, Router};

use crate::admin_auth::{self, OwnerAuth};
use crate::dto::{
    AdminAccountResponse, CreateAdminAccountRequest, CreatedAdminAccountResponse,
    ResetAdminPasswordResponse, UpdateAdminAccountRequest,
};
use crate::error::ApiResult;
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
    State(state): State<AppState>,
    AppJson(request): AppJson<CreateAdminAccountRequest>,
) -> ApiResult<(StatusCode, Json<CreatedAdminAccountResponse>)> {
    let (account, temporary_password) =
        admin_auth::create_account(&state, owner.admin_id, &request).await?;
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
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    AppJson(request): AppJson<UpdateAdminAccountRequest>,
) -> ApiResult<Json<AdminAccountResponse>> {
    Ok(Json(
        admin_auth::update_account(&state, owner.admin_id, id, &request).await?,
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
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<ResetAdminPasswordResponse>> {
    let temporary_password = admin_auth::reset_password(&state, owner.admin_id, id).await?;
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
    OwnerAuth(_owner): OwnerAuth,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<AdminAccountResponse>> {
    Ok(Json(admin_auth::unlock_account(&state, id).await?))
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
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<AdminAccountResponse>> {
    Ok(Json(
        admin_auth::disable_account(&state, owner.admin_id, id).await?,
    ))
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
    OwnerAuth(_owner): OwnerAuth,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<AdminAccountResponse>> {
    Ok(Json(admin_auth::enable_account(&state, id).await?))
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
        .route("/api/v1/admin/accounts/{id}/disable", post(disable_account))
        .route("/api/v1/admin/accounts/{id}/enable", post(enable_account))
}
