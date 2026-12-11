use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{
    Method, Request, StatusCode,
    header::{AUTHORIZATION, CONTENT_TYPE},
};
use axum::response::Response;
use device_lover_api::auth::hash_password;
use device_lover_api::build_app;
use device_lover_api::config::{AdminAuthSettings, Settings};
use device_lover_api::state::AppState;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use uuid::Uuid;

const ADMIN_JWT_SECRET: &str = "test-admin-jwt-secret-at-least-32-bytes";
const PASSWORD: &str = "admin12345";

async fn connected_test_app() -> Option<(Router, PgPool)> {
    let Ok(database_url) = std::env::var("DATABASE_URL") else {
        eprintln!("skipping admin accounts test: DATABASE_URL is not set");
        return None;
    };
    let settings = Settings {
        host: [0, 0, 0, 0].into(),
        port: 0,
        database_url: database_url.clone(),
        admin: AdminAuthSettings::new(ADMIN_JWT_SECRET.to_owned()),
    };
    let pool = PgPoolOptions::new()
        .acquire_timeout(Duration::from_secs(1))
        .connect_lazy(&database_url)
        .ok()?;
    if let Err(error) = pool.acquire().await {
        eprintln!("skipping admin accounts test: database is unreachable: {error}");
        return None;
    }
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("migrations should succeed");
    let state = AppState::new(settings, pool.clone());
    Some((build_app(state, Duration::from_secs(5)), pool))
}

fn unique_login_id() -> String {
    format!("t{}", &Uuid::new_v4().simple().to_string()[..20])
}

async fn insert_admin(pool: &PgPool, role: &str) -> String {
    let login_id = unique_login_id();
    sqlx::query(
        "INSERT INTO admin_users (login_id, name, password_hash, role) VALUES ($1, 'Owner', $2, $3)",
    )
    .bind(&login_id)
    .bind(hash_password(PASSWORD).unwrap())
    .bind(role)
    .execute(pool)
    .await
    .unwrap();
    login_id
}

async fn send(
    app: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> Response {
    let mut request = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        request = request.header(AUTHORIZATION, format!("Bearer {token}"));
    }
    let body = match body {
        Some(body) => {
            request = request.header(CONTENT_TYPE, "application/json");
            Body::from(body.to_string())
        }
        None => Body::empty(),
    };
    app.clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap()
}

async fn json_body(response: Response) -> Value {
    let body = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&body).unwrap()
}

async fn login(app: &Router, login_id: &str, password: &str) -> Response {
    send(
        app,
        Method::POST,
        "/api/v1/admin/auth/login",
        None,
        Some(json!({ "loginId": login_id, "password": password })),
    )
    .await
}

async fn access_token(app: &Router, login_id: &str) -> String {
    let tokens = json_body(login(app, login_id, PASSWORD).await).await;
    tokens["accessToken"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn owner_creates_account_with_one_time_temporary_password() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    let owner_login_id = insert_admin(&pool, "owner").await;
    let owner = access_token(&app, &owner_login_id).await;
    let new_login_id = unique_login_id();

    let response = send(
        &app,
        Method::POST,
        "/api/v1/admin/accounts",
        Some(&owner),
        Some(json!({
            "loginId": new_login_id.to_uppercase(),
            "name": "  새 편집자 ",
            "email": " editor@example.com ",
            "role": "editor"
        })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let created = json_body(response).await;
    let account = &created["account"];
    assert_eq!(account["loginId"], new_login_id);
    assert_eq!(account["name"], "새 편집자");
    assert_eq!(account["email"], "editor@example.com");
    assert_eq!(account["role"], "editor");
    assert_eq!(account["status"], "active");
    assert_eq!(account["mustChangePassword"], true);
    assert_eq!(account["createdByLoginId"], owner_login_id);
    let temporary_password = created["temporaryPassword"].as_str().unwrap().to_owned();
    assert_eq!(temporary_password.len(), 12);

    // 임시 비밀번호로 로그인 → 비밀번호 변경 강제
    let response = login(&app, &new_login_id, &temporary_password).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await["mustChangePassword"], true);

    // 목록에 보인다
    let response = send(
        &app,
        Method::GET,
        "/api/v1/admin/accounts",
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let accounts = json_body(response).await;
    assert!(
        accounts
            .as_array()
            .unwrap()
            .iter()
            .any(|account| account["loginId"] == new_login_id)
    );

    // 같은 아이디는 409
    let response = send(
        &app,
        Method::POST,
        "/api/v1/admin/accounts",
        Some(&owner),
        Some(json!({ "loginId": new_login_id, "name": "중복", "role": "editor" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn create_validates_input() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    let owner = access_token(&app, &insert_admin(&pool, "owner").await).await;

    for body in [
        json!({ "loginId": "ab", "name": "짧은아이디", "role": "editor" }),
        json!({ "loginId": "has_underscore", "name": "밑줄", "role": "editor" }),
        json!({ "loginId": unique_login_id(), "name": "   ", "role": "editor" }),
        json!({ "loginId": unique_login_id(), "name": "메일", "email": "nope", "role": "editor" }),
        json!({ "loginId": unique_login_id(), "name": "역할", "role": "admin" }),
    ] {
        let response = send(
            &app,
            Method::POST,
            "/api/v1/admin/accounts",
            Some(&owner),
            Some(body.clone()),
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{body}");
    }
}

#[tokio::test]
async fn editor_cannot_manage_accounts() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    let editor = access_token(&app, &insert_admin(&pool, "editor").await).await;

    let response = send(
        &app,
        Method::GET,
        "/api/v1/admin/accounts",
        Some(&editor),
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = send(
        &app,
        Method::POST,
        "/api/v1/admin/accounts",
        Some(&editor),
        Some(json!({ "loginId": unique_login_id(), "name": "x", "role": "owner" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}
