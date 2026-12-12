//! 응답 `Cache-Control`. 인증 없이 보는 카탈로그 조회만 브라우저·CDN 캐시를 허용하고,
//! 나머지(관리자·인증·수집 POST·오류)는 모두 `no-store`로 둔다.
//!
//! 허용 목록은 경로 템플릿(MatchedPath) 기준이다. 새 공개 조회를 추가하면 여기에도 넣어야
//! 캐시되며, 빠뜨려도 `no-store`라 안전한 쪽으로 틀린다.
//!
//! 계층별 캐시 정책과 수정 반영 시간은 docs/caching.md에 정리했다. 값을 바꾸면 문서도 맞춘다.

use axum::extract::{MatchedPath, Request};
use axum::http::header::CACHE_CONTROL;
use axum::http::{HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::Response;

/// 카탈로그(사양·비교·검색). 브라우저 1분, CDN 5분, 만료 뒤 1분까지는 옛 응답을 주며 뒤에서 갱신.
/// stale-while-revalidate를 길게 두면 한산한 경로에서 그만큼 오래된 응답이 나간다(CDN 기준
/// s-maxage + swr). 관리자 수정이 CDN에서 사라지기까지 최대 약 6분.
pub const CATALOG: &str = "public, max-age=60, s-maxage=300, stale-while-revalidate=60";
/// 인기 기기. API 메모리 캐시(routes::popularity, 5분)와 같은 주기.
pub const POPULAR: &str = "public, max-age=300, s-maxage=300, stale-while-revalidate=60";
pub const NO_STORE: &str = "no-store";

/// 인증 없이 응답이 요청자와 무관한 GET만 넣는다(관리자 조회는 넣지 않음).
const CATALOG_PATHS: &[&str] = &[
    "/api/v1/catalog/schema",
    "/api/v1/devices",
    "/api/v1/devices/{identifier}",
    "/api/v1/comparisons",
    "/api/v1/comparisons/resolved",
    "/api/v1/cameras",
    "/api/v1/cameras/comparisons",
    "/api/v1/search",
    "/api/v1/home",
];
const POPULAR_PATHS: &[&str] = &["/api/v1/popular-devices"];

/// 성공(2xx)한 공개 GET·HEAD만 캐시한다. 오류는 일시적일 수 있어 저장하지 않는다.
pub fn policy(method: &Method, matched_path: Option<&str>, status: StatusCode) -> &'static str {
    if !matches!(*method, Method::GET | Method::HEAD) || !status.is_success() {
        return NO_STORE;
    }
    match matched_path {
        Some(path) if CATALOG_PATHS.contains(&path) => CATALOG,
        Some(path) if POPULAR_PATHS.contains(&path) => POPULAR,
        _ => NO_STORE,
    }
}

/// 핸들러가 직접 `Cache-Control`을 정했으면 그대로 둔다.
pub async fn set_cache_control(request: Request, next: Next) -> Response {
    let method = request.method().clone();
    let matched_path = request
        .extensions()
        .get::<MatchedPath>()
        .map(|path| path.as_str().to_owned());

    let mut response = next.run(request).await;
    if !response.headers().contains_key(CACHE_CONTROL) {
        let value = policy(&method, matched_path.as_deref(), response.status());
        response
            .headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static(value));
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_catalog_reads_are_cacheable() {
        let ok = StatusCode::OK;
        assert_eq!(policy(&Method::GET, Some("/api/v1/search"), ok), CATALOG);
        assert_eq!(
            policy(&Method::HEAD, Some("/api/v1/devices/{identifier}"), ok),
            CATALOG
        );
        assert_eq!(
            policy(&Method::GET, Some("/api/v1/popular-devices"), ok),
            POPULAR
        );
    }

    #[test]
    fn everything_else_is_no_store() {
        let ok = StatusCode::OK;
        // 같은 경로라도 변경 요청
        assert_eq!(policy(&Method::POST, Some("/api/v1/devices"), ok), NO_STORE);
        // 관리자 조회
        assert_eq!(
            policy(&Method::GET, Some("/api/v1/admin/devices"), ok),
            NO_STORE
        );
        assert_eq!(
            policy(&Method::GET, Some("/api/v1/devices/by-id/{id}"), ok),
            NO_STORE
        );
        assert_eq!(policy(&Method::GET, Some("/api/v1/brands"), ok), NO_STORE);
        // 공개 조회의 오류
        assert_eq!(
            policy(
                &Method::GET,
                Some("/api/v1/search"),
                StatusCode::BAD_REQUEST
            ),
            NO_STORE
        );
        assert_eq!(
            policy(
                &Method::GET,
                Some("/api/v1/home"),
                StatusCode::SERVICE_UNAVAILABLE
            ),
            NO_STORE
        );
        // 매칭되지 않은 경로(404 fallback)
        assert_eq!(policy(&Method::GET, None, StatusCode::NOT_FOUND), NO_STORE);
    }
}
