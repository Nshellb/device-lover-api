mod support;

use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use device_lover_api::build_app;
use device_lover_api::config::Settings;
use device_lover_api::state::AppState;
use http_body_util::BodyExt;
use serde_json::Value;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

const UNUSED_DATABASE_URL: &str = "postgres://postgres:postgres@127.0.0.1/device_lover_test";

fn test_app(database_url: &str) -> Result<(Router, PgPool), sqlx::Error> {
    let settings = Settings {
        host: [0, 0, 0, 0].into(),
        port: 0,
        database_url: database_url.to_owned(),
        admin: device_lover_api::config::AdminAuthSettings::new(
            support::ADMIN_JWT_SECRET.to_owned(),
        ),
        public_origins: Vec::new(),
        admin_origins: vec!["http://bo.test".to_owned()],
        api_docs: false,
        traffic: device_lover_api::config::TrafficSettings::default(),
    };
    let pool = PgPoolOptions::new()
        .acquire_timeout(Duration::from_secs(1))
        .connect_lazy(database_url)?;
    let state = AppState::new(settings, pool.clone());
    Ok((build_app(state, Duration::from_secs(5)), pool))
}

async fn get(app: &Router, uri: &str) -> Response {
    app.clone()
        .oneshot(
            Request::builder()
                .uri(uri)
                .header(
                    axum::http::header::AUTHORIZATION,
                    support::shared_editor_bearer(),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn response_json(response: Response) -> Value {
    let body = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&body).unwrap()
}

#[tokio::test]
async fn public_validation_errors_do_not_require_database_access() {
    let (app, _) = test_app(UNUSED_DATABASE_URL).unwrap();

    for uri in [
        "/api/v1/search?unknown=1",
        "/api/v1/search?page_size=0",
        // 공개 검색 상한(30)
        "/api/v1/search?page_size=31",
        "/api/v1/comparisons/resolved",
        "/api/v1/comparisons/resolved?identifiers=a&identifiers=b&identifiers=c&identifiers=d",
        "/api/v1/home?unexpected=1",
    ] {
        let response = get(&app, uri).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{uri}");
        let body = response_json(response).await;
        assert_eq!(body["error"]["code"], "validation_error", "{uri}");
    }
}

#[tokio::test]
async fn removed_public_reads_are_not_served() {
    let (app, _) = test_app(UNUSED_DATABASE_URL).unwrap();

    // 공개 범위 축소로 없앤 조회. 같은 경로에 관리자 POST(생성)가 남은 곳은 405.
    for (uri, status) in [
        ("/api/v1/devices", StatusCode::METHOD_NOT_ALLOWED),
        ("/api/v1/cameras", StatusCode::METHOD_NOT_ALLOWED),
        ("/api/v1/devices/galaxy-s24", StatusCode::NOT_FOUND),
        ("/api/v1/comparisons?identifiers=a", StatusCode::NOT_FOUND),
        (
            "/api/v1/cameras/comparisons?identifiers=a",
            StatusCode::NOT_FOUND,
        ),
        ("/api/v1/catalog/schema", StatusCode::NOT_FOUND),
    ] {
        assert_eq!(get(&app, uri).await.status(), status, "{uri}");
    }
}

#[tokio::test]
async fn catalog_migration_and_empty_responses_work_with_database() {
    let database_url = match std::env::var("DATABASE_URL") {
        Ok(database_url) => database_url,
        Err(_) => {
            eprintln!("skipping catalog database test: DATABASE_URL is not set");
            return;
        }
    };
    let (app, pool) = match test_app(&database_url) {
        Ok(app) => app,
        Err(error) => {
            eprintln!("skipping catalog database test: invalid DATABASE_URL: {error}");
            return;
        }
    };
    if let Err(error) = pool.acquire().await {
        eprintln!("skipping catalog database test: database is unreachable: {error}");
        return;
    }
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("catalog migration should succeed");
    support::ensure_shared_editor(&pool).await;

    let list_response = get(&app, "/api/v1/search?page_size=10").await;
    assert_eq!(list_response.status(), StatusCode::OK);
    let list = response_json(list_response).await;
    assert!(list["items"].is_array());
    assert_eq!(list["pagination"]["page"], 1);
    assert_eq!(list["pagination"]["pageSize"], 10);

    let home_response = get(&app, "/api/v1/home").await;
    assert_eq!(home_response.status(), StatusCode::OK);
    let home = response_json(home_response).await;
    assert_eq!(home["schemaVersion"], 1);
    assert!(home["devices"].as_array().unwrap().len() <= 2);

    // 관리자 목록 쿼리 검증(인증이 세션을 DB에서 확인하므로 DB 테스트에 둔다)
    for uri in [
        "/api/v1/admin/devices?category=camera",
        "/api/v1/admin/devices?search_field=slug",
        "/api/v1/admin/devices?publication_status=private",
        "/api/v1/admin/devices?sort=updated_at_desc",
        "/api/v1/admin/devices?brand=Samsung",
        "/api/v1/admin/device-brands?unexpected=1",
    ] {
        let response = get(&app, uri).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{uri}");
        let body = response_json(response).await;
        assert_eq!(body["error"]["code"], "validation_error", "{uri}");
    }
}
