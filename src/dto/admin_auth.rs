use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::admin_auth::{AdminRole, IssuedTokens};

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdminLoginRequest {
    pub login_id: String,
    pub password: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdminRefreshRequest {
    pub refresh_token: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdminChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdminTokenResponse {
    pub access_token: String,
    pub access_token_expires_at: DateTime<Utc>,
    /// 새 RT. 동시 refresh grace 구간에서는 null이며, 이때 클라이언트는 가진 RT를 그대로 쓴다.
    pub refresh_token: Option<String>,
    /// RT 만료 시각(idle·절대 만료 중 이른 쪽). 쿠키 Max-Age 계산용.
    pub refresh_token_expires_at: DateTime<Utc>,
    pub must_change_password: bool,
}

impl From<IssuedTokens> for AdminTokenResponse {
    fn from(tokens: IssuedTokens) -> Self {
        Self {
            access_token: tokens.access_token,
            access_token_expires_at: tokens.access_token_expires_at,
            refresh_token: tokens.refresh_token,
            refresh_token_expires_at: tokens.refresh_token_expires_at,
            must_change_password: tokens.must_change_password,
        }
    }
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdminMeResponse {
    pub id: Uuid,
    pub login_id: String,
    pub name: String,
    pub email: Option<String>,
    pub role: AdminRole,
    pub must_change_password: bool,
    /// 현재 세션의 로그인 시각
    pub session_started_at: DateTime<Utc>,
    pub last_login_at: Option<DateTime<Utc>>,
}
