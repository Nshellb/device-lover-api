use std::convert::Infallible;
use std::net::IpAddr;

use axum::extract::FromRequestParts;
use axum::http::header::{AUTHORIZATION, USER_AGENT};
use axum::http::request::Parts;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{AdminRole, decode_access_token};
use crate::error::AppError;
use crate::state::AppState;

const MAX_IP_CHARS: usize = 64;
const MAX_USER_AGENT_CHARS: usize = 512;

/// 유효한 관리자 AT + 살아 있는 세션·활성 계정. 비밀번호 변경이 필요한 상태도 통과시킨다.
/// 내 정보 조회·비밀번호 변경처럼 그 상태에서도 열려 있어야 하는 API에만 쓴다.
#[derive(Clone, Copy, Debug)]
pub struct AdminSession {
    pub admin_id: Uuid,
    pub session_id: Uuid,
    pub role: AdminRole,
    pub must_change_password: bool,
}

impl FromRequestParts<AppState> for AdminSession {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = bearer_token(parts).ok_or(AppError::Unauthorized)?;
        let claims = decode_access_token(token, &state.settings.admin.jwt_secret)?;

        // AT 서명만 믿지 않고 세션·계정 상태를 매 요청 확인한다. 세션 폐기(로그아웃·권한 변경·
        // 비밀번호 초기화)와 계정 비활성화가 AT 만료(최대 15분)를 기다리지 않고 바로 반영되고,
        // 권한·비밀번호 변경 필요 여부도 토큰 값이 아닌 현재 DB 값을 쓴다.
        let (role, must_change_password): (String, bool) = sqlx::query_as(
            "SELECT u.role, u.must_change_password
             FROM admin_sessions s
             JOIN admin_users u ON u.id = s.admin_user_id
             WHERE s.id = $1 AND s.admin_user_id = $2
               AND s.revoked_at IS NULL AND s.absolute_expires_at > now()
               AND u.status = 'active'",
        )
        .bind(claims.sid)
        .bind(claims.sub)
        .fetch_optional(&state.db)
        .await?
        .ok_or(AppError::Unauthorized)?;

        Ok(Self {
            admin_id: claims.sub,
            session_id: claims.sid,
            role: AdminRole::parse(&role).ok_or(AppError::Internal)?,
            must_change_password,
        })
    }
}

/// 일반 관리자 API용. 비밀번호 변경이 필요한 계정은 403 `password_change_required`.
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

/// BO 서버(BFF)가 API를 부를 때 싣는 헤더.
pub const PROXY_SECRET_HEADER: &str = "x-admin-proxy-secret";
pub const CLIENT_IP_HEADER: &str = "x-admin-client-ip";

/// 로그인 요청의 클라이언트 정보. 접속기록과 로그인 시도 제한(IP별)에 쓴다.
/// - `ADMIN_PROXY_SECRET`이 설정돼 있고 요청의 비밀값이 맞으면(BO 경유) `X-Admin-Client-Ip`를 믿는다.
/// - 그 외에는 `X-Forwarded-For` 첫 값. 위조할 수 있으므로 비밀값이 설정된 환경에서는
///   로그인 자체가 BO 경유(`via_proxy`)만 허용된다(service::login).
#[derive(Clone, Debug, Default)]
pub struct ClientMeta {
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub via_proxy: bool,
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

        let via_proxy = state
            .settings
            .admin
            .proxy_secret
            .as_deref()
            .zip(header(PROXY_SECRET_HEADER))
            .is_some_and(|(expected, given)| secrets_match(expected, given));

        let ip = if via_proxy {
            // BO가 확인한 클라이언트 IP. 형식이 아니면 버린다(집계 키가 오염되지 않게).
            header(CLIENT_IP_HEADER)
                .and_then(|value| value.parse::<IpAddr>().ok())
                .map(|ip| ip.to_string())
        } else {
            header("x-forwarded-for")
                .and_then(|value| value.split(',').next())
                .map(|value| truncate(value.trim(), MAX_IP_CHARS))
        };
        let user_agent =
            header(USER_AGENT.as_str()).map(|value| truncate(value, MAX_USER_AGENT_CHARS));

        Ok(Self {
            ip,
            user_agent,
            via_proxy,
        })
    }
}

/// 비교 시간으로 비밀값이 드러나지 않게 해시끼리 비교한다.
fn secrets_match(expected: &str, given: &str) -> bool {
    Sha256::digest(expected.as_bytes()) == Sha256::digest(given.as_bytes())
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
