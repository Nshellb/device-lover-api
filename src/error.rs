use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;

pub type ApiResult<T> = Result<T, AppError>;

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("resource not found")]
    NotFound,
    #[error("validation error: {0}")]
    Validation(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("authentication required or invalid credentials")]
    Unauthorized,
    #[error("permission denied")]
    Forbidden,
    #[error("password change required")]
    PasswordChangeRequired,
    /// owner가 OTP를 아직 등록하지 않았다(등록 API만 열림).
    #[error("otp setup required")]
    OtpSetupRequired,
    /// 비밀번호는 맞았고 OTP 코드가 필요하다(로그인).
    #[error("otp required")]
    OtpRequired,
    /// OTP·복구 코드가 틀렸다(로그인).
    #[error("invalid otp")]
    InvalidOtp,
    #[error("account locked")]
    AccountLocked,
    #[error("too many login attempts")]
    TooManyAttempts,
    /// 요청 수 제한(rate_limit). Retry-After는 미들웨어가 붙인다.
    #[error("too many requests")]
    RateLimited,
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("internal error")]
    Internal,
}

#[derive(Serialize, utoipa::ToSchema)]
struct ErrorBody {
    code: &'static str,
    message: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct ErrorEnvelope {
    error: ErrorBody,
}

impl ErrorEnvelope {
    fn new(code: &'static str, message: String) -> Self {
        Self {
            error: ErrorBody { code, message },
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, code, message) = match &self {
            AppError::NotFound => (
                StatusCode::NOT_FOUND,
                "not_found",
                "resource not found".to_string(),
            ),
            AppError::Validation(message) => {
                (StatusCode::BAD_REQUEST, "validation_error", message.clone())
            }
            AppError::Conflict(message) => (StatusCode::CONFLICT, "conflict", message.clone()),
            AppError::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "authentication required or invalid credentials".to_string(),
            ),
            AppError::Forbidden => (
                StatusCode::FORBIDDEN,
                "forbidden",
                "permission denied".to_string(),
            ),
            AppError::PasswordChangeRequired => (
                StatusCode::FORBIDDEN,
                "password_change_required",
                "password change required".to_string(),
            ),
            AppError::OtpSetupRequired => (
                StatusCode::FORBIDDEN,
                "otp_setup_required",
                "two-factor authentication setup required".to_string(),
            ),
            AppError::OtpRequired => (
                StatusCode::UNAUTHORIZED,
                "otp_required",
                "one-time code required".to_string(),
            ),
            AppError::InvalidOtp => (
                StatusCode::UNAUTHORIZED,
                "invalid_otp",
                "one-time code is incorrect".to_string(),
            ),
            AppError::AccountLocked => (
                StatusCode::LOCKED,
                "account_locked",
                "account is temporarily locked after repeated login failures".to_string(),
            ),
            AppError::TooManyAttempts => (
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_attempts",
                "too many login attempts; try again later".to_string(),
            ),
            AppError::RateLimited => (
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "too many requests; try again later".to_string(),
            ),
            AppError::Database(error) => {
                tracing::error!(error = ?error, "database request failed");
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "database_unavailable",
                    "database unavailable".to_string(),
                )
            }
            AppError::Internal => {
                tracing::error!(error = ?self, "request failed");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal_error",
                    "internal server error".to_string(),
                )
            }
        };

        (status, Json(ErrorEnvelope::new(code, message))).into_response()
    }
}

pub async fn fallback() -> AppError {
    AppError::NotFound
}
