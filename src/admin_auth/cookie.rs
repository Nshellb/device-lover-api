//! 관리자 세션 쿠키와 Origin 확인. 쿠키는 API만 발급·삭제한다.
//! BO 서버는 bo_at를 읽어 서버 렌더링 조회에 Bearer로 싣고, exp·mcp로 화면을 고른다.

use axum::http::header::{COOKIE, ORIGIN};
use axum::http::{HeaderMap, HeaderValue, Method};
use chrono::{DateTime, Utc};

use super::IssuedTokens;
use crate::config::AdminAuthSettings;
use crate::error::AppError;

pub const ACCESS_TOKEN_COOKIE: &str = "bo_at";
pub const REFRESH_TOKEN_COOKIE: &str = "bo_rt";

pub fn read_cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value)
        .filter(|value| !value.is_empty())
}

/// 로그인·refresh 결과. grace 구간(새 RT 없음)이면 RT 쿠키는 건드리지 않는다.
pub fn session_cookies(
    settings: &AdminAuthSettings,
    tokens: &IssuedTokens,
) -> Result<Vec<HeaderValue>, AppError> {
    let now = Utc::now();
    let mut cookies = vec![build(
        settings,
        ACCESS_TOKEN_COOKIE,
        &tokens.access_token,
        seconds_until(tokens.access_token_expires_at, now),
    )?];
    if let Some(refresh_token) = &tokens.refresh_token {
        cookies.push(build(
            settings,
            REFRESH_TOKEN_COOKIE,
            refresh_token,
            seconds_until(tokens.refresh_token_expires_at, now),
        )?);
    }
    Ok(cookies)
}

pub fn cleared_cookies(settings: &AdminAuthSettings) -> Result<Vec<HeaderValue>, AppError> {
    [ACCESS_TOKEN_COOKIE, REFRESH_TOKEN_COOKIE]
        .into_iter()
        .map(|name| build(settings, name, "", 0))
        .collect()
}

/// 쿠키로 인증하는 변경 요청은 BO 출처에서 온 것만 받는다(CSRF).
/// SameSite=Lax는 같은 사이트의 다른 서브도메인(FO 등)은 막지 못해서 Origin을 직접 본다.
pub fn require_allowed_origin(
    admin_origins: &[String],
    method: &Method,
    headers: &HeaderMap,
) -> Result<(), AppError> {
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return Ok(());
    }
    let origin = headers.get(ORIGIN).and_then(|value| value.to_str().ok());
    match origin {
        Some(origin) if admin_origins.iter().any(|allowed| allowed == origin) => Ok(()),
        _ => Err(AppError::Forbidden),
    }
}

fn build(
    settings: &AdminAuthSettings,
    name: &str,
    value: &str,
    max_age: i64,
) -> Result<HeaderValue, AppError> {
    let mut cookie = format!("{name}={value}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Lax");
    if settings.cookie_secure {
        cookie.push_str("; Secure");
    }
    if let Some(domain) = &settings.cookie_domain {
        cookie.push_str("; Domain=");
        cookie.push_str(domain);
    }
    HeaderValue::from_str(&cookie).map_err(|_| AppError::Internal)
}

fn seconds_until(at: DateTime<Utc>, now: DateTime<Utc>) -> i64 {
    (at - now).num_seconds().max(0)
}
