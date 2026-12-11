//! 3단계: 관리자 API 보호 범위. AdminAuth는 AT 서명만 검증하므로 DB 없이 돈다.
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header::AUTHORIZATION, header::CONTENT_TYPE};
use device_lover_api::admin_auth::{AdminRole, encode_access_token};
use device_lover_api::build_app;
use device_lover_api::config::{AdminAuthSettings, Settings};
use device_lover_api::state::AppState;
use http_body_util::BodyExt;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use uuid::Uuid;

const UNUSED_DATABASE_URL: &str = "postgres://postgres:postgres@127.0.0.1/device_lover_unused";
const ADMIN_JWT_SECRET: &str = "test-admin-jwt-secret-at-least-32-bytes";
const SOME_ID: &str = "00000000-0000-0000-0000-000000000000";

fn test_app() -> Router {
    let settings = Settings {
        host: [0, 0, 0, 0].into(),
        port: 0,
        database_url: UNUSED_DATABASE_URL.to_owned(),
        admin: AdminAuthSettings::new(ADMIN_JWT_SECRET.to_owned()),
    };
    let pool = PgPoolOptions::new()
        .acquire_timeout(Duration::from_millis(200))
        .connect_lazy(UNUSED_DATABASE_URL)
        .unwrap();
    build_app(AppState::new(settings, pool), Duration::from_secs(5))
}

fn token(must_change_password: bool) -> String {
    token_with_role(AdminRole::Editor, must_change_password)
}

fn token_with_role(role: AdminRole, must_change_password: bool) -> String {
    encode_access_token(
        ADMIN_JWT_SECRET,
        chrono::Duration::minutes(15),
        chrono::Utc::now(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        role,
        must_change_password,
    )
    .unwrap()
    .0
}

async fn call(
    app: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
) -> (StatusCode, String) {
    let mut request = Request::builder().method(method.clone()).uri(uri);
    if let Some(token) = token {
        request = request.header(AUTHORIZATION, format!("Bearer {token}"));
    }
    let body = if method == Method::GET || method == Method::DELETE {
        Body::empty()
    } else {
        request = request.header(CONTENT_TYPE, "application/json");
        Body::from("{}")
    };
    let response = app
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let code = serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .and_then(|value| value["error"]["code"].as_str().map(str::to_owned))
        .unwrap_or_default();
    (status, code)
}

fn protected_endpoints() -> Vec<(Method, String)> {
    let id = SOME_ID;
    vec![
        (Method::GET, "/api/v1/admin/devices".into()),
        (Method::GET, "/api/v1/admin/device-brands".into()),
        (Method::GET, "/api/v1/admin/cameras".into()),
        (Method::GET, "/api/v1/admin/route-misses".into()),
        (Method::POST, "/api/v1/devices".into()),
        (Method::GET, format!("/api/v1/devices/by-id/{id}")),
        (Method::PUT, format!("/api/v1/devices/by-id/{id}")),
        (Method::GET, "/api/v1/devices/by-slug/galaxy-s24".into()),
        (Method::POST, "/api/v1/cameras".into()),
        (Method::GET, format!("/api/v1/cameras/by-id/{id}")),
        (Method::PUT, format!("/api/v1/cameras/by-id/{id}")),
        (Method::GET, "/api/v1/brands".into()),
        (Method::POST, "/api/v1/brands".into()),
        (Method::GET, format!("/api/v1/brands/{id}")),
        (Method::PUT, format!("/api/v1/brands/{id}")),
        (Method::DELETE, format!("/api/v1/brands/{id}")),
        (Method::GET, "/api/v1/software-versions".into()),
        (Method::POST, "/api/v1/software-versions".into()),
        (Method::GET, format!("/api/v1/software-versions/{id}")),
        (Method::PUT, format!("/api/v1/software-versions/{id}")),
        (Method::DELETE, format!("/api/v1/software-versions/{id}")),
        (Method::GET, "/api/v1/wireless-technologies".into()),
        (Method::POST, "/api/v1/wireless-technologies".into()),
        (Method::GET, format!("/api/v1/wireless-technologies/{id}")),
        (Method::PUT, format!("/api/v1/wireless-technologies/{id}")),
        (
            Method::DELETE,
            format!("/api/v1/wireless-technologies/{id}"),
        ),
    ]
}

#[tokio::test]
async fn admin_endpoints_require_admin_token() {
    let app = test_app();
    for (method, uri) in protected_endpoints() {
        let (status, code) = call(&app, method.clone(), &uri, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {uri}");
        assert_eq!(code, "unauthorized", "{method} {uri}");

        let (status, _) = call(&app, method.clone(), &uri, Some("not-a-jwt")).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "{method} {uri} with garbage token"
        );
    }
}

#[tokio::test]
async fn admin_endpoints_reject_accounts_that_must_change_password() {
    let app = test_app();
    let token = token(true);
    for (method, uri) in protected_endpoints() {
        let (status, code) = call(&app, method.clone(), &uri, Some(&token)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
        assert_eq!(code, "password_change_required", "{method} {uri}");
    }
}

#[tokio::test]
async fn valid_admin_token_passes_the_auth_gate() {
    let app = test_app();
    let token = token(false);
    for (method, uri) in protected_endpoints() {
        // DB가 없으니 인증 다음 단계(검증 400 / DB 503 등)에서 멈추면 된다.
        let (status, _) = call(&app, method.clone(), &uri, Some(&token)).await;
        assert!(
            status != StatusCode::UNAUTHORIZED && status != StatusCode::FORBIDDEN,
            "{method} {uri} -> {status}"
        );
    }
}

#[tokio::test]
async fn fo_public_endpoints_stay_open() {
    let app = test_app();
    // 쿼리·본문 검증에서 400이 나면 인증 없이 핸들러까지 간 것이다(DB 불필요).
    for (method, uri) in [
        (Method::GET, "/api/v1/devices?unknown=1"),
        (Method::GET, "/api/v1/devices/galaxy-s24?unknown=1"),
        (Method::GET, "/api/v1/home?unknown=1"),
        (Method::GET, "/api/v1/comparisons"),
        (Method::GET, "/api/v1/cameras?unknown=1"),
        (Method::GET, "/api/v1/cameras/comparisons"),
        (Method::GET, "/api/v1/popular-devices?unknown=1"),
        (Method::GET, "/api/v1/catalog/schema?unknown=1"),
        (Method::POST, "/api/v1/device-selections"),
        (Method::POST, "/api/v1/route-misses"),
    ] {
        let (status, _) = call(&app, method.clone(), uri, None).await;
        assert!(
            status != StatusCode::UNAUTHORIZED && status != StatusCode::FORBIDDEN,
            "{method} {uri} -> {status}"
        );
    }
}

#[tokio::test]
async fn removed_fo_user_routes_are_gone() {
    let app = test_app();
    for (method, uri) in [
        (Method::POST, "/users".to_owned()),
        (Method::GET, "/users".to_owned()),
        (Method::GET, format!("/users/{SOME_ID}")),
        (Method::POST, "/auth/login".to_owned()),
    ] {
        let (status, _) = call(&app, method.clone(), &uri, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}");
    }
}

#[tokio::test]
async fn account_management_is_owner_only() {
    let app = test_app();
    let editor = token_with_role(AdminRole::Editor, false);
    let owner = token_with_role(AdminRole::Owner, false);
    let id = SOME_ID;
    for (method, uri) in [
        (Method::GET, "/api/v1/admin/accounts".to_owned()),
        (Method::POST, "/api/v1/admin/accounts".to_owned()),
        (Method::PATCH, format!("/api/v1/admin/accounts/{id}")),
        (
            Method::POST,
            format!("/api/v1/admin/accounts/{id}/reset-password"),
        ),
        (Method::POST, format!("/api/v1/admin/accounts/{id}/unlock")),
    ] {
        let uri = uri.as_str();
        let (status, _) = call(&app, method.clone(), uri, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {uri}");
        let (status, code) = call(&app, method.clone(), uri, Some(&editor)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
        assert_eq!(code, "forbidden", "{method} {uri}");
        let (status, _) = call(&app, method.clone(), uri, Some(&owner)).await;
        assert!(
            status != StatusCode::UNAUTHORIZED && status != StatusCode::FORBIDDEN,
            "{method} {uri} -> {status}"
        );
    }
}
