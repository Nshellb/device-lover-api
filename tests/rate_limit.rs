//! 요청 수 제한. DB 없이 확인한다: 검색의 잘못된 파라미터는 DB 전에 400으로 끝나지만,
//! 제한은 핸들러보다 먼저 세므로 400 응답도 토큰을 쓴다.

use std::time::Duration;

use axum::body::Body;
use axum::http::header::{CACHE_CONTROL, RETRY_AFTER};
use axum::http::{Request, StatusCode};
use device_lover_api::build_app;
use device_lover_api::config::{AdminAuthSettings, RateLimitMode, Settings, TrafficSettings};
use device_lover_api::rate_limit::INTERNAL_KEY_HEADER;
use device_lover_api::state::AppState;
use http_body_util::BodyExt;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

const UNUSED_DATABASE_URL: &str = "postgres://postgres:postgres@127.0.0.1/device_lover_test";
const INTERNAL_KEY: &str = "internal-key-for-tests-at-least-32-bytes";
/// 검색 그룹의 순간 허용량(rate_limit::LimitGroup::Search)
const SEARCH_BURST: usize = 20;
/// DB 없이 끝나는 검색 요청(알 수 없는 파라미터 → 400)
const SEARCH: &str = "/api/v1/search?unknown=1";

fn test_app(mode: RateLimitMode) -> axum::Router {
    let settings = Settings {
        host: [0, 0, 0, 0].into(),
        port: 0,
        database_url: UNUSED_DATABASE_URL.to_owned(),
        admin: AdminAuthSettings::new("test-admin-jwt-secret-at-least-32-bytes".to_owned()),
        public_origins: Vec::new(),
        admin_origins: vec!["http://bo.test".to_owned()],
        api_docs: false,
        traffic: TrafficSettings::default()
            .with_client_ip_header("x-real-ip")
            .with_internal_api_key(INTERNAL_KEY)
            .with_rate_limit_mode(mode),
    };
    let pool = PgPoolOptions::new()
        .acquire_timeout(Duration::from_secs(1))
        .connect_lazy(UNUSED_DATABASE_URL)
        .unwrap();
    build_app(AppState::new(settings, pool), Duration::from_secs(5))
}

async fn search_from(
    app: &axum::Router,
    ip: &str,
    internal_key: Option<&str>,
) -> axum::response::Response {
    let mut request = Request::builder().uri(SEARCH).header("x-real-ip", ip);
    if let Some(key) = internal_key {
        request = request.header(INTERNAL_KEY_HEADER, key);
    }
    app.clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

async fn use_burst(app: &axum::Router, ip: &str) {
    for _ in 0..SEARCH_BURST {
        let response = search_from(app, ip, None).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn enforce_returns_429_with_retry_after_once_the_burst_is_used() {
    let app = test_app(RateLimitMode::Enforce);
    use_burst(&app, "203.0.113.10").await;

    let response = search_from(&app, "203.0.113.10", None).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    // 분당 20개 = 3초에 1개
    assert_eq!(response.headers()[RETRY_AFTER], "3");
    assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["error"]["code"], "rate_limited");

    // 다른 클라이언트는 영향 없음
    let response = search_from(&app, "203.0.113.11", None).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn internal_key_is_never_limited() {
    let app = test_app(RateLimitMode::Enforce);
    use_burst(&app, "203.0.113.20").await;

    let response = search_from(&app, "203.0.113.20", Some(INTERNAL_KEY)).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // 틀린 키는 일반 요청과 같다
    let response = search_from(&app, "203.0.113.20", Some("wrong-key")).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn log_and_off_modes_never_block() {
    for mode in [RateLimitMode::Log, RateLimitMode::Off] {
        let app = test_app(mode);
        use_burst(&app, "203.0.113.30").await;
        let response = search_from(&app, "203.0.113.30", None).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{mode:?}");
    }
}

#[tokio::test]
async fn ipv6_clients_share_a_64_prefix_bucket() {
    let app = test_app(RateLimitMode::Enforce);
    use_burst(&app, "2001:db8:5:6::1").await;

    // 같은 /64의 다른 주소로 바꿔도 우회되지 않는다
    let response = search_from(&app, "2001:db8:5:6:ffff::2", None).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
}
