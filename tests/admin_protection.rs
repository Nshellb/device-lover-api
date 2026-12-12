//! 관리자 API 보호 범위. AdminAuth는 AT 서명에 더해 세션·계정 상태를 DB에서 확인한다.
//! 무토큰·공개 API·없는 라우트 검사는 DB 없이, 나머지는 DATABASE_URL이 있을 때만 돈다.
mod support;

use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header::AUTHORIZATION, header::CONTENT_TYPE};
use device_lover_api::admin_auth::AdminRole;
use device_lover_api::build_app;
use device_lover_api::config::{AdminAuthSettings, Settings};
use device_lover_api::state::AppState;
use http_body_util::BodyExt;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use support::{ADMIN_JWT_SECRET, insert_admin_session, sessionless_token};
use tower::ServiceExt;

const UNUSED_DATABASE_URL: &str = "postgres://postgres:postgres@127.0.0.1/device_lover_unused";
const SOME_ID: &str = "00000000-0000-0000-0000-000000000000";

fn app_with(database_url: &str) -> (Router, PgPool) {
    let settings = Settings {
        host: [0, 0, 0, 0].into(),
        port: 0,
        database_url: database_url.to_owned(),
        admin: AdminAuthSettings::new(ADMIN_JWT_SECRET.to_owned()),
        public_origins: Vec::new(),
        admin_origins: vec!["http://bo.test".to_owned()],
        traffic: device_lover_api::config::TrafficSettings::default(),
    };
    let pool = PgPoolOptions::new()
        .acquire_timeout(Duration::from_millis(1000))
        .connect_lazy(database_url)
        .unwrap();
    (
        build_app(
            AppState::new(settings, pool.clone()),
            Duration::from_secs(5),
        ),
        pool,
    )
}

/// DB 없이 도는 검사(무토큰 401, 공개 API, 없는 라우트)용.
fn test_app() -> Router {
    app_with(UNUSED_DATABASE_URL).0
}

/// 세션 확인까지 필요한 검사용. DATABASE_URL이 없거나 닿지 않으면 건너뛴다.
async fn connected_app() -> Option<(Router, PgPool)> {
    let Ok(database_url) = std::env::var("DATABASE_URL") else {
        eprintln!("skipping admin protection DB test: DATABASE_URL is not set");
        return None;
    };
    let (app, pool) = app_with(&database_url);
    if let Err(error) = pool.acquire().await {
        eprintln!("skipping admin protection DB test: database is unreachable: {error}");
        return None;
    }
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();
    Some((app, pool))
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
    let Some((app, pool)) = connected_app().await else {
        return;
    };
    let admin = insert_admin_session(&pool, "editor", true).await;
    for (method, uri) in protected_endpoints() {
        let (status, code) = call(&app, method.clone(), &uri, Some(&admin.token)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
        assert_eq!(code, "password_change_required", "{method} {uri}");
    }
}

#[tokio::test]
async fn valid_admin_session_passes_the_auth_gate() {
    let Some((app, pool)) = connected_app().await else {
        return;
    };
    let admin = insert_admin_session(&pool, "editor", false).await;
    for (method, uri) in protected_endpoints() {
        // 인증 다음 단계(검증 400 / 없음 404 등)에서 멈추면 된다.
        let (status, _) = call(&app, method.clone(), &uri, Some(&admin.token)).await;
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

fn account_endpoints() -> Vec<(Method, String)> {
    let id = SOME_ID;
    vec![
        (Method::GET, "/api/v1/admin/accounts".to_owned()),
        (Method::POST, "/api/v1/admin/accounts".to_owned()),
        (Method::PATCH, format!("/api/v1/admin/accounts/{id}")),
        (
            Method::POST,
            format!("/api/v1/admin/accounts/{id}/reset-password"),
        ),
        (Method::POST, format!("/api/v1/admin/accounts/{id}/unlock")),
        (Method::POST, format!("/api/v1/admin/accounts/{id}/disable")),
        (Method::POST, format!("/api/v1/admin/accounts/{id}/enable")),
        (Method::GET, "/api/v1/admin/audit-events".to_owned()),
    ]
}

#[tokio::test]
async fn account_management_is_owner_only() {
    let app = test_app();
    for (method, uri) in account_endpoints() {
        let (status, _) = call(&app, method.clone(), &uri, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {uri}");
    }

    let Some((app, pool)) = connected_app().await else {
        return;
    };
    let editor = insert_admin_session(&pool, "editor", false).await;
    let owner = insert_admin_session(&pool, "owner", false).await;
    for (method, uri) in account_endpoints() {
        let (status, code) = call(&app, method.clone(), &uri, Some(&editor.token)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
        assert_eq!(code, "forbidden", "{method} {uri}");
        let (status, _) = call(&app, method.clone(), &uri, Some(&owner.token)).await;
        assert!(
            status != StatusCode::UNAUTHORIZED && status != StatusCode::FORBIDDEN,
            "{method} {uri} -> {status}"
        );
    }
}

/// 서명이 맞는 AT라도 세션·계정 상태가 바뀌면 다음 요청부터 바로 반영된다(AT 만료를 기다리지 않음).
#[tokio::test]
async fn session_and_account_changes_apply_to_the_next_request() {
    let Some((app, pool)) = connected_app().await else {
        return;
    };
    let brands = "/api/v1/brands";
    let accounts = "/api/v1/admin/accounts";
    let exec = |sql: &'static str, id: uuid::Uuid| {
        let pool = pool.clone();
        async move {
            sqlx::query(sql).bind(id).execute(&pool).await.unwrap();
        }
    };

    // DB에 세션이 없는 AT, 다른 사람의 세션 id를 넣은 AT
    let token = sessionless_token(AdminRole::Owner);
    assert_eq!(
        call(&app, Method::GET, brands, Some(&token)).await.0,
        StatusCode::UNAUTHORIZED
    );
    let victim = insert_admin_session(&pool, "owner", false).await;
    let forged = device_lover_api::admin_auth::encode_access_token(
        ADMIN_JWT_SECRET,
        chrono::Duration::minutes(15),
        chrono::Utc::now(),
        uuid::Uuid::new_v4(),
        victim.session_id,
        AdminRole::Owner,
        false,
    )
    .unwrap()
    .0;
    assert_eq!(
        call(&app, Method::GET, brands, Some(&forged)).await.0,
        StatusCode::UNAUTHORIZED
    );

    // 세션 폐기(로그아웃·권한 변경·비번 초기화) → 401
    let admin = insert_admin_session(&pool, "editor", false).await;
    assert_eq!(
        call(&app, Method::GET, brands, Some(&admin.token)).await.0,
        StatusCode::OK
    );
    exec(
        "UPDATE admin_sessions SET revoked_at = now() WHERE id = $1",
        admin.session_id,
    )
    .await;
    assert_eq!(
        call(&app, Method::GET, brands, Some(&admin.token)).await.0,
        StatusCode::UNAUTHORIZED
    );

    // 세션 절대 만료 → 401
    let admin = insert_admin_session(&pool, "editor", false).await;
    exec(
        "UPDATE admin_sessions SET absolute_expires_at = now() - interval '1 second' WHERE id = $1",
        admin.session_id,
    )
    .await;
    assert_eq!(
        call(&app, Method::GET, brands, Some(&admin.token)).await.0,
        StatusCode::UNAUTHORIZED
    );

    // 계정 비활성화 → 401
    let admin = insert_admin_session(&pool, "editor", false).await;
    exec(
        "UPDATE admin_users SET status = 'disabled' WHERE id = $1",
        admin.id,
    )
    .await;
    assert_eq!(
        call(&app, Method::GET, brands, Some(&admin.token)).await.0,
        StatusCode::UNAUTHORIZED
    );

    // 권한: AT의 role이 아니라 DB의 현재 값을 쓴다
    let owner = insert_admin_session(&pool, "owner", false).await;
    assert_eq!(
        call(&app, Method::GET, accounts, Some(&owner.token))
            .await
            .0,
        StatusCode::OK
    );
    exec(
        "UPDATE admin_users SET role = 'editor' WHERE id = $1",
        owner.id,
    )
    .await;
    assert_eq!(
        call(&app, Method::GET, accounts, Some(&owner.token))
            .await
            .0,
        StatusCode::FORBIDDEN
    );

    // 비밀번호 변경 필요 여부도 DB 값: 비번 초기화로 켜지면 바로 막히고, 변경으로 꺼지면 바로 풀린다
    let admin = insert_admin_session(&pool, "editor", false).await;
    exec(
        "UPDATE admin_users SET must_change_password = true WHERE id = $1",
        admin.id,
    )
    .await;
    let (status, code) = call(&app, Method::GET, brands, Some(&admin.token)).await;
    assert_eq!(
        (status, code.as_str()),
        (StatusCode::FORBIDDEN, "password_change_required")
    );
    let admin = insert_admin_session(&pool, "editor", true).await;
    exec(
        "UPDATE admin_users SET must_change_password = false WHERE id = $1",
        admin.id,
    )
    .await;
    assert_eq!(
        call(&app, Method::GET, brands, Some(&admin.token)).await.0,
        StatusCode::OK
    );
}
