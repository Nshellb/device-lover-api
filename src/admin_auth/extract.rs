use std::convert::Infallible;

use axum::extract::FromRequestParts;
use axum::http::header::{AUTHORIZATION, USER_AGENT};
use axum::http::request::Parts;
use uuid::Uuid;

use super::cookie::{ACCESS_TOKEN_COOKIE, read_cookie, require_allowed_origin};
use super::{AdminRole, decode_access_token};
use crate::client_ip::client_ip;
use crate::error::AppError;
use crate::state::AppState;

const MAX_USER_AGENT_CHARS: usize = 512;

/// 유효한 관리자 AT + 살아 있는 세션·활성 계정. 비밀번호 변경·OTP 등록이 필요한 상태도
/// 통과시킨다. 내 정보·비밀번호 변경·OTP 등록처럼 그 상태에서도 열려 있어야 하는 API에만 쓴다.
#[derive(Clone, Copy, Debug)]
pub struct AdminSession {
    pub admin_id: Uuid,
    pub session_id: Uuid,
    pub role: AdminRole,
    pub must_change_password: bool,
    /// owner인데 OTP를 아직 등록하지 않았다.
    pub otp_setup_required: bool,
}

impl FromRequestParts<AppState> for AdminSession {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        // 브라우저(BO 화면)는 API가 심은 httpOnly 쿠키로, 그 밖의 클라이언트는 Bearer로 온다.
        let token = match bearer_token(parts) {
            Some(token) => token,
            None => {
                let token = read_cookie(&parts.headers, ACCESS_TOKEN_COOKIE)
                    .ok_or(AppError::Unauthorized)?;
                require_allowed_origin(
                    &state.settings.admin_origins,
                    &parts.method,
                    &parts.headers,
                )?;
                token
            }
        };
        let claims = decode_access_token(token, &state.settings.admin.jwt_secret)?;

        // AT 서명만 믿지 않고 세션·계정 상태를 매 요청 확인한다. 세션 폐기(로그아웃·권한 변경·
        // 비밀번호 초기화)와 계정 비활성화가 AT 만료(최대 15분)를 기다리지 않고 바로 반영되고,
        // 권한·비밀번호 변경 필요 여부도 토큰 값이 아닌 현재 DB 값을 쓴다.
        let (role, must_change_password, otp_setup_required): (String, bool, bool) =
            sqlx::query_as(
                "SELECT u.role, u.must_change_password,
                    ($3 AND u.role = 'owner' AND u.otp_enabled_at IS NULL)
             FROM admin_sessions s
             JOIN admin_users u ON u.id = s.admin_user_id
             WHERE s.id = $1 AND s.admin_user_id = $2
               AND s.revoked_at IS NULL AND s.absolute_expires_at > now()
               AND u.status = 'active'",
            )
            .bind(claims.sid)
            .bind(claims.sub)
            .bind(state.settings.admin.owner_otp_required)
            .fetch_optional(&state.db)
            .await?
            .ok_or(AppError::Unauthorized)?;

        Ok(Self {
            admin_id: claims.sub,
            session_id: claims.sid,
            role: AdminRole::parse(&role).ok_or(AppError::Internal)?,
            must_change_password,
            otp_setup_required,
        })
    }
}

/// 일반 관리자 API용. 비밀번호 변경이 필요한 계정은 403 `password_change_required`,
/// OTP를 등록하지 않은 owner는 403 `otp_setup_required`.
#[derive(Clone, Copy, Debug)]
pub struct AdminAuth(pub AdminSession);

impl FromRequestParts<AppState> for AdminAuth {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let session = AdminSession::from_request_parts(parts, state).await?;
        if session.must_change_password {
            return Err(AppError::PasswordChangeRequired);
        }
        if session.otp_setup_required {
            return Err(AppError::OtpSetupRequired);
        }

        Ok(Self(session))
    }
}

/// owner 전용 API(계정 관리 등). editor는 403 `forbidden`.
#[derive(Clone, Copy, Debug)]
pub struct OwnerAuth(pub AdminSession);

impl FromRequestParts<AppState> for OwnerAuth {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let AdminAuth(session) = AdminAuth::from_request_parts(parts, state).await?;
        if session.role != AdminRole::Owner {
            return Err(AppError::Forbidden);
        }

        Ok(Self(session))
    }
}

/// 요청한 클라이언트 정보. 접속기록과 로그인 시도 제한(IP별)에 쓴다.
/// IP 규칙은 crate::client_ip(`CLIENT_IP_HEADER`, 없으면 TCP 연결 주소).
#[derive(Clone, Debug, Default)]
pub struct ClientMeta {
    pub ip: Option<String>,
    pub user_agent: Option<String>,
}

impl FromRequestParts<AppState> for ClientMeta {
    type Rejection = Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let header = |name: &str| {
            parts
                .headers
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::trim)
                .filter(|value| !value.is_empty())
        };

        let ip = client_ip(
            &parts.headers,
            &parts.extensions,
            state.settings.traffic.client_ip_header.as_deref(),
        )
        .map(|ip| ip.to_string());
        let user_agent =
            header(USER_AGENT.as_str()).map(|value| truncate(value, MAX_USER_AGENT_CHARS));

        Ok(Self { ip, user_agent })
    }
}

fn bearer_token(parts: &Parts) -> Option<&str> {
    parts
        .headers
        .get(AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}

fn truncate(value: &str, max_chars: usize) -> String {
    value.chars().take(max_chars).collect()
}
