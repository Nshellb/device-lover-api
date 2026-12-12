use axum::{Json, Router, extract::State, routing::get};
use serde::Serialize;

use crate::error::ApiResult;
use crate::state::AppState;

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct HealthResponse {
    status: &'static str,
    database: &'static str,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct LivenessResponse {
    status: &'static str,
}

#[utoipa::path(
    get,
    path = "/health",
    tag = "health",
    responses(
        (status = 200, description = "Service and database are healthy", body = HealthResponse),
        (status = 503, description = "Database unavailable", body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn health(State(state): State<AppState>) -> ApiResult<Json<HealthResponse>> {
    let _: i32 = sqlx::query_scalar("SELECT 1").fetch_one(&state.db).await?;

    Ok(Json(HealthResponse {
        status: "ok",
        database: "ok",
    }))
}

/// 프로세스가 요청을 받을 수 있는지만 본다(DB는 보지 않는다). 플랫폼의 liveness(재시작 판단) 검사용.
/// `/health`를 liveness로 쓰면 DB가 잠깐 끊길 때 모든 인스턴스가 재시작을 반복한다.
#[utoipa::path(
    get,
    path = "/livez",
    tag = "health",
    responses(
        (status = 200, description = "Process is up (database not checked)", body = LivenessResponse)
    )
)]
pub(crate) async fn livez() -> Json<LivenessResponse> {
    Json(LivenessResponse { status: "ok" })
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/health", get(health))
        .route("/livez", get(livez))
}
