use chrono::{DateTime, Utc};
use uuid::Uuid;

/// 쓰는 컬럼만 둔다. `SELECT *`의 나머지 컬럼은 sqlx가 무시한다.
#[derive(sqlx::FromRow, Debug, Clone)]
pub struct AdminUserRow {
    pub id: Uuid,
    pub login_id: String,
    pub name: String,
    pub email: Option<String>,
    pub password_hash: String,
    pub role: String,
    pub status: String,
    pub must_change_password: bool,
    pub locked_until: Option<DateTime<Utc>>,
    pub last_login_at: Option<DateTime<Utc>>,
    /// AES-256-GCM 암호문(admin_auth::otp). 등록 전이면 None.
    pub otp_secret: Option<Vec<u8>>,
    pub otp_enabled_at: Option<DateTime<Utc>>,
    pub otp_pending_secret: Option<Vec<u8>>,
    pub otp_pending_created_at: Option<DateTime<Utc>>,
}

impl AdminUserRow {
    /// owner는 OTP 등록이 강제된다. 등록 전이면 화면·API가 등록으로 보낸다.
    /// `owner_otp_required`는 AdminAuthSettings 값(운영은 항상 true).
    pub fn otp_setup_required(&self, owner_otp_required: bool) -> bool {
        owner_otp_required && self.role == "owner" && self.otp_enabled_at.is_none()
    }
}

#[derive(sqlx::FromRow, Debug, Clone)]
pub struct AdminSessionRow {
    pub id: Uuid,
    pub admin_user_id: Uuid,
    pub rotated_at: Option<DateTime<Utc>>,
    pub last_used_at: DateTime<Utc>,
    pub recovered_at: Option<DateTime<Utc>>,
    pub idle_expires_at: DateTime<Utc>,
    pub absolute_expires_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
}

impl AdminSessionRow {
    pub fn is_usable(&self, now: DateTime<Utc>) -> bool {
        self.revoked_at.is_none() && self.idle_expires_at > now && self.absolute_expires_at > now
    }
}
