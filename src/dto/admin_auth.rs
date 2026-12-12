use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::admin_auth::{AdminRole, IssuedTokens};

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdminLoginRequest {
    pub login_id: String,
    pub password: String,
    /// 2단계 인증을 켠 계정만: 인증 앱의 6자리 코드 또는 복구 코드. 없으면 401 `otp_required`.
    #[serde(default)]
    pub otp: Option<String>,
}

/// OTP 등록 시작 응답. 비밀값은 저장하지 말고 인증 앱 등록에만 쓴다.
#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdminOtpSetupResponse {
    /// 인증 앱에 직접 입력하는 비밀값(base32)
    pub secret: String,
    /// QR 내용(otpauth://)
    pub otpauth_uri: String,
    /// otpauthUri의 QR 코드(SVG 문서)
    pub qr_svg: String,
    /// 이 시간 안에 첫 코드로 등록을 확인해야 한다.
    pub expires_in_minutes: i64,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdminOtpEnableRequest {
    /// 인증 앱의 6자리 코드
    pub code: String,
}

/// 등록 완료. 복구 코드는 이 응답에서만 볼 수 있다(각 1회용).
#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdminOtpEnabledResponse {
    pub recovery_codes: Vec<String>,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdminOtpDisableRequest {
    pub current_password: String,
    /// 인증 앱의 6자리 코드 또는 복구 코드
    pub code: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdminChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

/// 로그인·refresh 응답. 토큰 자체는 httpOnly 쿠키(bo_at·bo_rt)로만 내려 스크립트가 읽지 못하게 한다.
#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdminSessionResponse {
    pub access_token_expires_at: DateTime<Utc>,
    /// RT 만료 시각(idle·절대 만료 중 이른 쪽)
    pub refresh_token_expires_at: DateTime<Utc>,
    pub must_change_password: bool,
    /// owner가 OTP를 아직 등록하지 않았다. 등록 전에는 내 정보·비밀번호·OTP API만 열린다.
    pub otp_setup_required: bool,
}

impl From<&IssuedTokens> for AdminSessionResponse {
    fn from(tokens: &IssuedTokens) -> Self {
        Self {
            access_token_expires_at: tokens.access_token_expires_at,
            refresh_token_expires_at: tokens.refresh_token_expires_at,
            must_change_password: tokens.must_change_password,
            otp_setup_required: tokens.otp_setup_required,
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
    pub otp_enabled: bool,
    pub otp_setup_required: bool,
    /// 현재 세션의 로그인 시각
    pub session_started_at: DateTime<Utc>,
    pub last_login_at: Option<DateTime<Utc>>,
}
