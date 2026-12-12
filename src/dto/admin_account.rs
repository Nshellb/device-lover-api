use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::admin_auth::AdminRole;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum AdminAccountStatus {
    Active,
    Disabled,
}

impl AdminAccountStatus {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "active" => Some(Self::Active),
            "disabled" => Some(Self::Disabled),
            _ => None,
        }
    }
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdminAccountResponse {
    pub id: Uuid,
    pub login_id: String,
    pub name: String,
    pub email: Option<String>,
    pub role: AdminRole,
    pub status: AdminAccountStatus,
    pub must_change_password: bool,
    /// 지금 잠겨 있을 때만 값이 있다.
    pub locked_until: Option<DateTime<Utc>>,
    pub last_login_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub created_by_login_id: Option<String>,
    /// 비활성 계정일 때만 값이 있다.
    pub disabled_at: Option<DateTime<Utc>>,
    pub disabled_by_login_id: Option<String>,
    /// 2단계 인증(OTP) 등록 여부
    pub otp_enabled: bool,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateAdminAccountRequest {
    /// 영소문자·숫자 4~32자(대문자는 소문자로 바뀐다)
    pub login_id: String,
    pub name: String,
    pub email: Option<String>,
    pub role: AdminRole,
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreatedAdminAccountResponse {
    pub account: AdminAccountResponse,
    /// 저장하지 않으므로 이 응답에서만 볼 수 있다. 첫 로그인 때 변경이 강제된다.
    pub temporary_password: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateAdminAccountRequest {
    /// 생략하면 그대로
    pub name: Option<String>,
    /// 생략하면 그대로, 빈 문자열이면 지운다
    pub email: Option<String>,
    /// 바뀌면 대상 계정의 세션이 모두 폐기된다. 본인 권한은 바꿀 수 없다.
    pub role: Option<AdminRole>,
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResetAdminPasswordResponse {
    /// 저장하지 않으므로 이 응답에서만 볼 수 있다.
    pub temporary_password: String,
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdminAuditEventResponse {
    pub id: i64,
    /// account_created | account_updated | password_reset | account_unlocked |
    /// account_disabled | account_enabled | account_recovered
    pub action: String,
    /// 없으면 서버 콘솔(admin-recover)
    pub actor_id: Option<Uuid>,
    pub actor_login_id: Option<String>,
    pub target_id: Uuid,
    pub target_login_id: String,
    /// account_updated: `{"changes": {"name"|"email"|"role": {"from", "to"}}}`,
    /// account_created: `{"name", "email", "role"}`, account_unlocked: `{"wasLocked"}`,
    /// account_recovered: `{"madeOwner", "roleBefore"}`
    #[schema(value_type = Object)]
    pub detail: serde_json::Value,
    pub ip: Option<String>,
    pub created_at: DateTime<Utc>,
}
