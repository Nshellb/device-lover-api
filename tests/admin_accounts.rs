mod support;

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
        admin: AdminAuthSettings::new(ADMIN_JWT_SECRET.to_owned()).without_owner_otp(),
        public_origins: Vec::new(),
        admin_origins: vec!["http://bo.test".to_owned()],
        api_docs: false,
        traffic: device_lover_api::config::TrafficSettings::default()
            .with_client_ip_header("x-real-ip"),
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
    // 요청마다 다른 IP: 공유 테스트 DB에서 IP별 로그인 제한이 테스트끼리 섞이지 않게 한다.
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header("x-real-ip", support::random_ip());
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

/// 로그인·refresh 응답의 토큰은 쿠키로만 온다. 기존 단언을 그대로 쓰도록 쿠키 값을
/// `accessToken`·`refreshToken`(새 RT가 없으면 null)으로 본문에 붙여 돌려준다.
async fn json_body(response: Response) -> Value {
    let access_token = support::set_cookie(&response, "bo_at").filter(|value| !value.is_empty());
    let refresh_token = support::set_cookie(&response, "bo_rt").filter(|value| !value.is_empty());
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let mut value: Value = serde_json::from_slice(&body).unwrap();
    if let (Some(access_token), Some(object)) = (access_token, value.as_object_mut()) {
        object.insert("accessToken".into(), json!(access_token));
        object.insert("refreshToken".into(), json!(refresh_token));
    }
    value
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

async fn refresh_token(app: &Router, login_id: &str) -> String {
    let tokens = json_body(login(app, login_id, PASSWORD).await).await;
    tokens["refreshToken"].as_str().unwrap().to_owned()
}

async fn refresh_status(app: &Router, refresh_token: &str) -> StatusCode {
    app.clone()
        .oneshot(support::session_request(
            "/api/v1/admin/auth/refresh",
            refresh_token,
        ))
        .await
        .unwrap()
        .status()
}

async fn account_id(pool: &PgPool, login_id: &str) -> Uuid {
    sqlx::query_scalar("SELECT id FROM admin_users WHERE login_id = $1")
        .bind(login_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

fn app_for(database_url: &str, pool: PgPool) -> Router {
    let settings = Settings {
        host: [0, 0, 0, 0].into(),
        port: 0,
        database_url: database_url.to_owned(),
        // OTP 흐름은 tests/admin_otp.rs. 여기서는 비밀번호 로그인만으로 owner API를 쓴다.
        admin: AdminAuthSettings::new(ADMIN_JWT_SECRET.to_owned()).without_owner_otp(),
        public_origins: Vec::new(),
        admin_origins: vec!["http://bo.test".to_owned()],
        api_docs: false,
        traffic: device_lover_api::config::TrafficSettings::default()
            .with_client_ip_header("x-real-ip"),
    };
    build_app(AppState::new(settings, pool), Duration::from_secs(5))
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

#[tokio::test]
async fn update_changes_fields_and_role_change_revokes_target_sessions() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    let owner = access_token(&app, &insert_admin(&pool, "owner").await).await;
    let target_login_id = insert_admin(&pool, "editor").await;
    let target_id = account_id(&pool, &target_login_id).await;
    let target_rt = refresh_token(&app, &target_login_id).await;
    let uri = format!("/api/v1/admin/accounts/{target_id}");

    // 이름·이메일만 바꾸면 세션은 유지
    let response = send(
        &app,
        Method::PATCH,
        &uri,
        Some(&owner),
        Some(json!({ "name": " 바뀐 이름 ", "email": "x@example.com" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let account = json_body(response).await;
    assert_eq!(account["name"], "바뀐 이름");
    assert_eq!(account["email"], "x@example.com");
    assert_eq!(account["role"], "editor");
    assert_eq!(refresh_status(&app, &target_rt).await, StatusCode::OK);

    // 빈 이메일은 지운다
    let response = send(
        &app,
        Method::PATCH,
        &uri,
        Some(&owner),
        Some(json!({ "email": "" })),
    )
    .await;
    assert!(json_body(response).await["email"].is_null());

    // 권한 변경 → 대상 세션 폐기
    let target_rt = refresh_token(&app, &target_login_id).await;
    let response = send(
        &app,
        Method::PATCH,
        &uri,
        Some(&owner),
        Some(json!({ "role": "owner" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await["role"], "owner");
    assert_eq!(
        refresh_status(&app, &target_rt).await,
        StatusCode::UNAUTHORIZED
    );

    // 없는 계정은 404
    let missing = format!("/api/v1/admin/accounts/{}", Uuid::new_v4());
    let response = send(
        &app,
        Method::PATCH,
        &missing,
        Some(&owner),
        Some(json!({ "name": "x" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn owner_cannot_change_own_role_or_reset_own_password() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    let owner_login_id = insert_admin(&pool, "owner").await;
    let owner_id = account_id(&pool, &owner_login_id).await;
    let owner = access_token(&app, &owner_login_id).await;

    let response = send(
        &app,
        Method::PATCH,
        &format!("/api/v1/admin/accounts/{owner_id}"),
        Some(&owner),
        Some(json!({ "role": "editor" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // 같은 권한을 다시 보내는 건 변경이 아니므로 허용(이름 수정 폼이 role을 같이 보내도 됨)
    let response = send(
        &app,
        Method::PATCH,
        &format!("/api/v1/admin/accounts/{owner_id}"),
        Some(&owner),
        Some(json!({ "role": "owner", "name": "본인" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);

    let response = send(
        &app,
        Method::POST,
        &format!("/api/v1/admin/accounts/{owner_id}/reset-password"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn reset_password_issues_temporary_password_clears_lock_and_revokes_sessions() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    let owner = access_token(&app, &insert_admin(&pool, "owner").await).await;
    let target_login_id = insert_admin(&pool, "editor").await;
    let target_id = account_id(&pool, &target_login_id).await;
    let target_rt = refresh_token(&app, &target_login_id).await;
    sqlx::query(
        "UPDATE admin_users SET locked_until = now() + interval '10 minutes' WHERE id = $1",
    )
    .bind(target_id)
    .execute(&pool)
    .await
    .unwrap();

    let response = send(
        &app,
        Method::POST,
        &format!("/api/v1/admin/accounts/{target_id}/reset-password"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let temporary_password = json_body(response).await["temporaryPassword"]
        .as_str()
        .unwrap()
        .to_owned();

    assert_eq!(
        refresh_status(&app, &target_rt).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        login(&app, &target_login_id, PASSWORD).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let response = login(&app, &target_login_id, &temporary_password).await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "lock cleared, temp password works"
    );
    assert_eq!(json_body(response).await["mustChangePassword"], true);
}

#[tokio::test]
async fn unlock_clears_login_lock() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    let owner = access_token(&app, &insert_admin(&pool, "owner").await).await;
    let target_login_id = insert_admin(&pool, "editor").await;
    let target_id = account_id(&pool, &target_login_id).await;
    sqlx::query(
        "UPDATE admin_users SET locked_until = now() + interval '10 minutes' WHERE id = $1",
    )
    .bind(target_id)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        login(&app, &target_login_id, PASSWORD).await.status(),
        StatusCode::LOCKED
    );

    let response = send(
        &app,
        Method::POST,
        &format!("/api/v1/admin/accounts/{target_id}/unlock"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(json_body(response).await["lockedUntil"].is_null());
    assert_eq!(
        login(&app, &target_login_id, PASSWORD).await.status(),
        StatusCode::OK
    );
}

/// 마지막 활성 owner 보호는 다른 owner가 없는 DB가 필요해 일회용 DB를 만든다.
#[tokio::test]
async fn concurrent_mutual_demotion_keeps_one_active_owner() {
    let Some((_app, pool)) = connected_test_app().await else {
        return;
    };
    // 이전 실행이 실패로 끝나 남긴 일회용 DB 정리(이 테스트만 만든다)
    let leftovers: Vec<String> = sqlx::query_scalar(
        "SELECT datname FROM pg_database WHERE datname LIKE 'dl\\_owner\\_guard\\_%'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    for name in leftovers {
        let _ = sqlx::query(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))
            .execute(&pool)
            .await;
    }
    let database_url = std::env::var("DATABASE_URL").unwrap();
    let scratch = format!("dl_owner_guard_{}", Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE DATABASE {scratch}"))
        .execute(&pool)
        .await
        .unwrap();
    let scratch_url = match database_url.rsplit_once('/') {
        Some((base, _)) => format!("{base}/{scratch}"),
        None => panic!("DATABASE_URL has no database name"),
    };
    let scratch_pool = PgPoolOptions::new().connect(&scratch_url).await.unwrap();
    sqlx::migrate!("./migrations")
        .run(&scratch_pool)
        .await
        .unwrap();
    let app = app_for(&scratch_url, scratch_pool.clone());

    let first = insert_admin(&scratch_pool, "owner").await;
    let second = insert_admin(&scratch_pool, "owner").await;
    let first_token = access_token(&app, &first).await;
    let second_token = access_token(&app, &second).await;
    let first_id = account_id(&scratch_pool, &first).await;
    let second_id = account_id(&scratch_pool, &second).await;

    // 오너 둘이 서로를 동시에 강등해도 한쪽만 성공하고 활성 오너는 1명 남는다.
    // 진 쪽은 인증 시점에 이미 세션이 폐기됐으면 401(강등은 세션 폐기), editor로만 보이면 403,
    // 트랜잭션 안에서 막히면 409.
    let demote = |token: String, target: Uuid| {
        let app = app.clone();
        async move {
            send(
                &app,
                Method::PATCH,
                &format!("/api/v1/admin/accounts/{target}"),
                Some(&token),
                Some(json!({ "role": "editor" })),
            )
            .await
            .status()
        }
    };
    let (a, b) = tokio::join!(
        demote(first_token, second_id),
        demote(second_token, first_id)
    );
    let mut statuses = [a, b];
    statuses.sort();
    assert_eq!(statuses[0], StatusCode::OK, "{statuses:?}");
    assert!(
        [
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
            StatusCode::CONFLICT
        ]
        .contains(&statuses[1]),
        "{statuses:?}"
    );
    let owners: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM admin_users WHERE role = 'owner' AND status = 'active'",
    )
    .fetch_one(&scratch_pool)
    .await
    .unwrap();
    assert_eq!(owners, 1);

    // 비활성화도 같다: 진 쪽을 다시 owner로 올리고(강등으로 세션이 폐기돼 새로 로그인) 서로 동시에 비활성화
    sqlx::query("UPDATE admin_users SET role = 'owner'")
        .execute(&scratch_pool)
        .await
        .unwrap();
    let first_token = access_token(&app, &first).await;
    let second_token = access_token(&app, &second).await;
    let disable = |token: String, target: Uuid| {
        let app = app.clone();
        async move {
            send(
                &app,
                Method::POST,
                &format!("/api/v1/admin/accounts/{target}/disable"),
                Some(&token),
                None,
            )
            .await
            .status()
        }
    };
    let (a, b) = tokio::join!(
        disable(first_token, second_id),
        disable(second_token, first_id)
    );
    let mut statuses = [a, b];
    statuses.sort();
    assert_eq!(statuses[0], StatusCode::OK, "{statuses:?}");
    // 진 쪽은 인증 시점에 이미 비활성이면 401, 트랜잭션 안에서 막히면 409
    assert!(
        [StatusCode::UNAUTHORIZED, StatusCode::CONFLICT].contains(&statuses[1]),
        "{statuses:?}"
    );
    let owners: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM admin_users WHERE role = 'owner' AND status = 'active'",
    )
    .fetch_one(&scratch_pool)
    .await
    .unwrap();
    assert_eq!(owners, 1);

    scratch_pool.close().await;
    let _ = sqlx::query(&format!("DROP DATABASE IF EXISTS {scratch} WITH (FORCE)"))
        .execute(&pool)
        .await;
}

#[tokio::test]
async fn disable_blocks_target_immediately_and_enable_restores_login() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    let owner_login_id = insert_admin(&pool, "owner").await;
    let owner = access_token(&app, &owner_login_id).await;
    let target_login_id = insert_admin(&pool, "editor").await;
    let target_id = account_id(&pool, &target_login_id).await;
    let tokens = json_body(login(&app, &target_login_id, PASSWORD).await).await;
    let target_at = tokens["accessToken"].as_str().unwrap().to_owned();
    let target_rt = tokens["refreshToken"].as_str().unwrap().to_owned();
    let brands = |token: String| {
        let app = app.clone();
        async move {
            send(&app, Method::GET, "/api/v1/brands", Some(&token), None)
                .await
                .status()
        }
    };
    assert_eq!(brands(target_at.clone()).await, StatusCode::OK);

    let disable_uri = format!("/api/v1/admin/accounts/{target_id}/disable");
    let response = send(&app, Method::POST, &disable_uri, Some(&owner), None).await;
    assert_eq!(response.status(), StatusCode::OK);
    let account = json_body(response).await;
    assert_eq!(account["status"], "disabled");
    assert_eq!(account["disabledByLoginId"], owner_login_id.as_str());
    assert!(account["disabledAt"].is_string());

    // 아직 만료 전인 AT도 바로 막히고, 갱신·로그인도 안 된다
    assert_eq!(brands(target_at).await, StatusCode::UNAUTHORIZED);
    assert_eq!(
        refresh_status(&app, &target_rt).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        login(&app, &target_login_id, PASSWORD).await.status(),
        StatusCode::UNAUTHORIZED
    );

    // 재시도 안전
    let response = send(&app, Method::POST, &disable_uri, Some(&owner), None).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await["status"], "disabled");

    let enable_uri = format!("/api/v1/admin/accounts/{target_id}/enable");
    let response = send(&app, Method::POST, &enable_uri, Some(&owner), None).await;
    assert_eq!(response.status(), StatusCode::OK);
    let account = json_body(response).await;
    assert_eq!(account["status"], "active");
    assert!(account["disabledAt"].is_null());
    assert!(account["disabledByLoginId"].is_null());
    // 비활성 전 세션은 되살아나지 않고, 기존 비밀번호로 다시 로그인한다
    assert_eq!(
        refresh_status(&app, &target_rt).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        login(&app, &target_login_id, PASSWORD).await.status(),
        StatusCode::OK
    );
    let response = send(&app, Method::POST, &enable_uri, Some(&owner), None).await;
    assert_eq!(json_body(response).await["status"], "active");
}

#[tokio::test]
async fn cannot_disable_own_account_and_missing_accounts_are_404() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    let owner_login_id = insert_admin(&pool, "owner").await;
    let owner_id = account_id(&pool, &owner_login_id).await;
    let owner = access_token(&app, &owner_login_id).await;

    let response = send(
        &app,
        Method::POST,
        &format!("/api/v1/admin/accounts/{owner_id}/disable"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let missing = Uuid::new_v4();
    for action in ["disable", "enable"] {
        let response = send(
            &app,
            Method::POST,
            &format!("/api/v1/admin/accounts/{missing}/{action}"),
            Some(&owner),
            None,
        )
        .await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{action}");
    }
}

#[tokio::test]
async fn account_management_actions_leave_audit_events() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    let owner_login_id = insert_admin(&pool, "owner").await;
    let owner = access_token(&app, &owner_login_id).await;
    let post = |uri: String| {
        let app = app.clone();
        let owner = owner.clone();
        async move {
            send(&app, Method::POST, &uri, Some(&owner), None)
                .await
                .status()
        }
    };

    let login_id = unique_login_id();
    let response = send(
        &app,
        Method::POST,
        "/api/v1/admin/accounts",
        Some(&owner),
        Some(json!({ "loginId": login_id, "name": "감사 대상", "role": "editor" })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let target_id = json_body(response).await["account"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let account_uri = format!("/api/v1/admin/accounts/{target_id}");

    // 바뀐 게 없는 저장은 기록하지 않는다
    let patch = |body: Value| {
        let app = app.clone();
        let owner = owner.clone();
        let uri = account_uri.clone();
        async move {
            send(&app, Method::PATCH, &uri, Some(&owner), Some(body))
                .await
                .status()
        }
    };
    assert_eq!(
        patch(json!({ "name": "감사 대상", "role": "editor" })).await,
        StatusCode::OK
    );
    assert_eq!(
        patch(json!({ "name": "바뀐 이름", "email": "a@example.com", "role": "owner" })).await,
        StatusCode::OK
    );
    assert_eq!(post(format!("{account_uri}/unlock")).await, StatusCode::OK);
    assert_eq!(
        post(format!("{account_uri}/reset-password")).await,
        StatusCode::OK
    );
    assert_eq!(post(format!("{account_uri}/disable")).await, StatusCode::OK);
    assert_eq!(post(format!("{account_uri}/disable")).await, StatusCode::OK); // 이미 비활성 → 기록 없음
    assert_eq!(post(format!("{account_uri}/enable")).await, StatusCode::OK);
    assert_eq!(post(format!("{account_uri}/enable")).await, StatusCode::OK); // 이미 활성 → 기록 없음

    let response = send(
        &app,
        Method::GET,
        &format!("/api/v1/admin/audit-events?targetId={target_id}"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let events = json_body(response).await;
    let events = events.as_array().unwrap();
    let actions: Vec<&str> = events
        .iter()
        .map(|event| event["action"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        [
            "account_enabled",
            "account_disabled",
            "password_reset",
            "account_unlocked",
            "account_updated",
            "account_created"
        ]
    );
    for event in events {
        assert_eq!(event["actorLoginId"], owner_login_id.as_str());
        assert_eq!(event["targetLoginId"], login_id.as_str());
        assert!(event["ip"].as_str().is_some_and(|ip| ip.starts_with("10.")));
    }
    assert_eq!(
        events[4]["detail"],
        json!({ "changes": {
            "name": { "from": "감사 대상", "to": "바뀐 이름" },
            "email": { "from": null, "to": "a@example.com" },
            "role": { "from": "editor", "to": "owner" }
        } })
    );
    assert_eq!(events[3]["detail"], json!({ "wasLocked": false }));
    assert_eq!(
        events[5]["detail"],
        json!({ "name": "감사 대상", "email": null, "role": "editor" })
    );
    // 비밀번호는 어디에도 남지 않는다
    assert!(
        !serde_json::to_string(&events)
            .unwrap()
            .contains("temporaryPassword")
    );

    // 페이지: limit + before
    let newest_id = events[0]["id"].as_i64().unwrap();
    let response = send(
        &app,
        Method::GET,
        &format!("/api/v1/admin/audit-events?targetId={target_id}&limit=2&before={newest_id}"),
        Some(&owner),
        None,
    )
    .await;
    let page = json_body(response).await;
    let page: Vec<&str> = page
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["action"].as_str().unwrap())
        .collect();
    assert_eq!(page, ["account_disabled", "password_reset"]);

    for query in [
        "unknown=1",
        "limit=0",
        "limit=201",
        "targetId=x",
        "before=1&before=2",
    ] {
        let response = send(
            &app,
            Method::GET,
            &format!("/api/v1/admin/audit-events?{query}"),
            Some(&owner),
            None,
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{query}");
    }
}
