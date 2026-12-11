use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};

use crate::admin_auth::{self, OwnerAuth};
use crate::dto::{AdminAccountResponse, CreateAdminAccountRequest, CreatedAdminAccountResponse};
use crate::error::ApiResult;
use crate::extract::AppJson;
use crate::state::AppState;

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

pub fn router() -> Router<AppState> {
    Router::new().route(
        "/api/v1/admin/accounts",
        get(list_accounts).post(create_account),
    )
}
