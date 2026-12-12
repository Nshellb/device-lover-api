use std::time::Duration;

use axum::body::Body;
use axum::http::header::CACHE_CONTROL;
use axum::http::{Request, StatusCode};
use device_lover_api::build_app;
use device_lover_api::cache_control::{CATALOG, NO_STORE, POPULAR};
use device_lover_api::config::{AdminAuthSettings, Settings};
use device_lover_api::state::AppState;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

const UNUSED_DATABASE_URL: &str = "postgres://postgres:postgres@127.0.0.1/device_lover_test";

fn test_app(database_url: &str) -> (axum::Router, PgPool) {
    let settings = Settings {
        host: [0, 0, 0, 0].into(),
        port: 0,
        database_url: database_url.to_owned(),
        admin: AdminAuthSettings::new("test-admin-jwt-secret-at-least-32-bytes".to_owned()),
        public_origins: Vec::new(),
        admin_origins: vec!["http://bo.test".to_owned()],
        api_docs: false,
        traffic: device_lover_api::config::TrafficSettings::default(),
    };
    let pool = PgPoolOptions::new()
        .acquire_timeout(Duration::from_secs(1))
        .connect_lazy(database_url)
        .unwrap();
    let state = AppState::new(settings, pool.clone());
    (build_app(state, Duration::from_secs(5)), pool)
}

async fn get(app: axum::Router, uri: &str) -> (StatusCode, Option<String>) {
    let response = app
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let cache_control = response
        .headers()
        .get(CACHE_CONTROL)
        .map(|value| value.to_str().unwrap().to_owned());
    (response.status(), cache_control)
}

#[tokio::test]
async fn errors_auth_and_unknown_routes_are_no_store() {
    let (app, _) = test_app(UNUSED_DATABASE_URL);

    // 공개 조회라도 오류(검증 실패)는 저장하지 않는다. DB 전에 끝난다.
    let (status, cache) = get(app.clone(), "/api/v1/search?unknown=1").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(cache.as_deref(), Some(NO_STORE));

    let (status, cache) = get(app.clone(), "/api/v1/admin/me").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(cache.as_deref(), Some(NO_STORE));

    let (status, cache) = get(app, "/no-such-route").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(cache.as_deref(), Some(NO_STORE));
}

#[tokio::test]
async fn successful_public_reads_are_cacheable() {
    let Ok(database_url) = std::env::var("DATABASE_URL") else {
        eprintln!("skipping cache-control check: DATABASE_URL is not set");
        return;
    };
    let (app, pool) = test_app(&database_url);
    if let Err(error) = pool.acquire().await {
        eprintln!("skipping cache-control check: database is unreachable: {error}");
        return;
    }

    // 경로 템플릿(MatchedPath)이 미들웨어까지 전달되는지도 함께 확인한다.
    let (status, cache) = get(app.clone(), "/api/v1/home").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cache.as_deref(), Some(CATALOG));

    let (status, cache) = get(app.clone(), "/api/v1/search?q=eos").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cache.as_deref(), Some(CATALOG));

    let (status, cache) = get(app, "/api/v1/popular-devices").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cache.as_deref(), Some(POPULAR));
}
