//! BO(백오피스) 관리자 인증.
//!
//! - AT: JWT HS256, `aud = "bo"`, `ADMIN_JWT_SECRET`으로 서명. stateless라 폐기 불가 → 수명을 짧게(기본 15분).
//! - RT: 불투명 랜덤값. DB에는 SHA-256 해시만 저장하고, refresh마다 회전한다.
//!   직전 RT가 grace(10초) 안에 다시 오면 동시 요청으로 보고 AT만 재발급,
//!   grace 밖이면 탈취로 보고 세션 전체를 폐기한다.

mod accounts;
mod audit;
mod bootstrap;
mod cookie;
mod extract;
mod otp;
mod password;
mod service;
mod token;

use serde::{Deserialize, Serialize};

pub use accounts::{
    RecoveredAccount, create_account, disable_account, enable_account, get_account, list_accounts,
    recover_account, reset_otp, reset_password, unlock_account, update_account,
};
pub use audit::{AUDIT_PAGE_MAX, AuditAction, AuditActor, list_audit_events};
pub use bootstrap::bootstrap_admin;
pub use cookie::{
    ACCESS_TOKEN_COOKIE, REFRESH_TOKEN_COOKIE, cleared_cookies, read_cookie,
    require_allowed_origin, session_cookies,
};
pub use extract::{AdminAuth, AdminSession, ClientMeta, OwnerAuth};
pub use otp::{OTP_ISSUER, PENDING_SETUP_MINUTES, RECOVERY_CODE_COUNT};
pub use password::{
    MAX_PASSWORD_CHARS, MIN_CHARACTER_KINDS, MIN_PASSWORD_CHARS, normalize_login_id,
    validate_login_id, validate_password,
};
pub use service::{
    ACCOUNT_FAILURE_WINDOW_MINUTES, IP_THROTTLE_WINDOW_MINUTES, IssuedTokens,
    LOCK_DURATION_MINUTES, MAX_ACTIVE_SESSIONS, MAX_FAILURES_PER_ACCOUNT, MAX_FAILURES_PER_IP,
    MAX_FAILURES_PER_IP_AND_ACCOUNT, REFRESH_GRACE_SECONDS, begin_otp_setup, change_password,
    dev_login, disable_otp, enable_otp, login, logout, me, refresh,
};
pub use token::{
    ADMIN_AUDIENCE, AdminClaims, decode_access_token, encode_access_token, generate_refresh_token,
    hash_refresh_token,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum AdminRole {
    /// 계정 관리 + 카탈로그 편집
    Owner,
    /// 카탈로그 편집
    Editor,
}

impl AdminRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Editor => "editor",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "owner" => Some(Self::Owner),
            "editor" => Some(Self::Editor),
            _ => None,
        }
    }
}
