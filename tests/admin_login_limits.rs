//! 로그인 시도 제한(IP·계정 시간창), BO 프록시 비밀값, 서버 콘솔 복구.
mod support;

use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header::CONTENT_TYPE};
use axum::response::Response;
use device_lover_api::admin_auth::{
    AdminRole, CLIENT_IP_HEADER, MAX_FAILURES_PER_ACCOUNT, MAX_FAILURES_PER_IP,
    MAX_FAILURES_PER_IP_AND_ACCOUNT, PROXY_SECRET_HEADER, recover_account,
};
use device_lover_api::auth::hash_password;
use device_lover_api::build_app;
use device_lover_api::config::{AdminAuthSettings, Settings};
use device_lover_api::error::AppError;
use device_lover_api::state::AppState;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use support::{ADMIN_JWT_SECRET, random_ip};
use tower::ServiceExt;
use uuid::Uuid;

const PASSWORD: &str = "admin12345";
const PROXY_SECRET: &str = "test-proxy-secret-at-least-32-bytes-long";

async fn connected_app(proxy_secret: Option<&str>) -> Option<(Router, PgPool)> {
    let Ok(database_url) = std::env::var("DATABASE_URL") else {
        eprintln!("skipping login limit test: DATABASE_URL is not set");
        return None;
    };
    let mut admin = AdminAuthSettings::new(ADMIN_JWT_SECRET.to_owned());
    admin.proxy_secret = proxy_secret.map(str::to_owned);
    let settings = Settings {
        host: [0, 0, 0, 0].into(),
        port: 0,
        database_url: database_url.clone(),
        admin,
    };
    let pool = PgPoolOptions::new()
        .acquire_timeout(Duration::from_secs(1))
        .connect_lazy(&database_url)
        .ok()?;
    if let Err(error) = pool.acquire().await {
        eprintln!("skipping login limit test: database is unreachable: {error}");
        return None;
    }
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();
    let app = build_app(
        AppState::new(settings, pool.clone()),
        Duration::from_secs(5),
    );
    Some((app, pool))
}

fn unique_login_id() -> String {
    format!("l{}", &Uuid::new_v4().simple().to_string()[..20])
}

async fn insert_admin(pool: &PgPool, role: &str) -> String {
    let login_id = unique_login_id();
    sqlx::query(
        "INSERT INTO admin_users (login_id, name, password_hash, role) VALUES ($1, '테스트', $2, $3)",
    )
    .bind(&login_id)
    .bind(hash_password(PASSWORD).unwrap())
    .bind(role)
    .execute(pool)
    .await
    .unwrap();
    login_id
}

async fn login_with(
    app: &Router,
    login_id: &str,
    password: &str,
    headers: &[(&str, &str)],
) -> Response {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/admin/auth/login")
        .header(CONTENT_TYPE, "application/json");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    app.clone()
        .oneshot(
            request
                .body(Body::from(
                    json!({ "loginId": login_id, "password": password }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn login_from(app: &Router, ip: &str, login_id: &str, password: &str) -> StatusCode {
    login_with(app, login_id, password, &[("x-forwarded-for", ip)])
        .await
        .status()
}

async fn json_body(response: Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn one_ip_is_throttled_per_account_without_locking_the_owner_out() {
    let Some((app, pool)) = connected_app(None).await else {
        return;
    };
    let login_id = insert_admin(&pool, "owner").await;
    let attacker = random_ip();

    for _ in 0..MAX_FAILURES_PER_IP_AND_ACCOUNT {
        assert_eq!(
            login_from(&app, &attacker, &login_id, "wrong12345").await,
            StatusCode::UNAUTHORIZED
        );
    }
    // 그 IP는 맞는 비밀번호여도 막힌다(검증 전에 거절)
    let response = login_with(&app, &login_id, PASSWORD, &[("x-forwarded-for", &attacker)]).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        json_body(response).await["error"]["code"],
        "too_many_attempts"
    );

    // 다른 IP의 진짜 사용자는 영향이 없다(예전엔 5번 실패로 계정이 잠겼다)
    let owner_ip = random_ip();
    assert_eq!(
        login_from(&app, &owner_ip, &login_id, PASSWORD).await,
        StatusCode::OK
    );

    // 로그인 성공 이후로는 이전 실패를 세지 않아, 같은 IP에서도 다시 시도할 수 있다
    assert_eq!(
        login_from(&app, &attacker, &login_id, PASSWORD).await,
        StatusCode::OK
    );
}

#[tokio::test]
async fn one_ip_spraying_many_accounts_is_throttled() {
    let Some((app, _pool)) = connected_app(None).await else {
        return;
    };
    let attacker = random_ip();
    for _ in 0..MAX_FAILURES_PER_IP {
        // 없는 아이디도 똑같이 센다(아이디 존재 여부가 드러나지 않게)
        assert_eq!(
            login_from(&app, &attacker, &unique_login_id(), "wrong12345").await,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        login_from(&app, &attacker, &unique_login_id(), "wrong12345").await,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        login_from(&app, &random_ip(), &unique_login_id(), "wrong12345").await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn failures_from_many_ips_lock_the_account_until_unlocked() {
    let Some((app, pool)) = connected_app(None).await else {
        return;
    };
    let login_id = insert_admin(&pool, "editor").await;

    for attempt in 1..=MAX_FAILURES_PER_ACCOUNT {
        let status = login_from(&app, &random_ip(), &login_id, "wrong12345").await;
        let expected = if attempt == MAX_FAILURES_PER_ACCOUNT {
            StatusCode::LOCKED
        } else {
            StatusCode::UNAUTHORIZED
        };
        assert_eq!(status, expected, "attempt {attempt}");
    }
    assert_eq!(
        login_from(&app, &random_ip(), &login_id, PASSWORD).await,
        StatusCode::LOCKED
    );

    // 잠금 해제(owner의 unlock과 같은 갱신)는 이전 실패를 집계에서 뺀다 → 한 번 더 틀려도 다시 잠기지 않는다
    sqlx::query(
        "UPDATE admin_users SET locked_until = NULL, failures_reset_at = now() WHERE login_id = $1",
    )
    .bind(&login_id)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        login_from(&app, &random_ip(), &login_id, "wrong12345").await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        login_from(&app, &random_ip(), &login_id, PASSWORD).await,
        StatusCode::OK
    );
}

#[tokio::test]
async fn with_proxy_secret_login_only_accepts_bo_requests_and_uses_bo_client_ip() {
    let Some((app, pool)) = connected_app(Some(PROXY_SECRET)).await else {
        return;
    };
    let login_id = insert_admin(&pool, "editor").await;

    // API를 직접 부르면(비밀값 없음·틀림) 403. X-Forwarded-For로 IP를 바꿔도 소용없다
    assert_eq!(
        login_from(&app, &random_ip(), &login_id, PASSWORD).await,
        StatusCode::FORBIDDEN
    );
    let wrong = login_with(
        &app,
        &login_id,
        PASSWORD,
        &[
            (PROXY_SECRET_HEADER, "not-the-secret"),
            (CLIENT_IP_HEADER, "10.1.2.3"),
        ],
    )
    .await;
    assert_eq!(wrong.status(), StatusCode::FORBIDDEN);

    // BO 경유: X-Admin-Client-Ip를 기록·집계 키로 쓰고 X-Forwarded-For는 무시한다
    let client_ip = random_ip();
    let spoofed = random_ip();
    let via_bo = [
        (PROXY_SECRET_HEADER, PROXY_SECRET),
        (CLIENT_IP_HEADER, client_ip.as_str()),
        ("x-forwarded-for", spoofed.as_str()),
    ];
    for _ in 0..MAX_FAILURES_PER_IP_AND_ACCOUNT {
        assert_eq!(
            login_with(&app, &login_id, "wrong12345", &via_bo)
                .await
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        login_with(&app, &login_id, PASSWORD, &via_bo)
            .await
            .status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    let ips: Vec<Option<String>> =
        sqlx::query_scalar("SELECT DISTINCT ip FROM admin_login_events WHERE login_id = $1")
            .bind(&login_id)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(ips, vec![Some(client_ip)]);

    // 다른 클라이언트 IP는 영향 없음
    let other = random_ip();
    let response = login_with(
        &app,
        &login_id,
        PASSWORD,
        &[
            (PROXY_SECRET_HEADER, PROXY_SECRET),
            (CLIENT_IP_HEADER, other.as_str()),
        ],
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn admin_recover_restores_a_disabled_locked_account_as_owner() {
    let Some((app, pool)) = connected_app(None).await else {
        return;
    };
    let login_id = insert_admin(&pool, "editor").await;
    let refresh_token = json_body(
        login_with(
            &app,
            &login_id,
            PASSWORD,
            &[("x-forwarded-for", &random_ip())],
        )
        .await,
    )
    .await["refreshToken"]
        .as_str()
        .unwrap()
        .to_owned();
    sqlx::query(
        "UPDATE admin_users
         SET status = 'disabled', disabled_at = now(), locked_until = now() + interval '1 hour'
         WHERE login_id = $1",
    )
    .bind(&login_id)
    .execute(&pool)
    .await
    .unwrap();

    // 대문자로 넣어도 정규화된다
    let recovered = recover_account(&pool, &login_id.to_uppercase(), true)
        .await
        .unwrap();
    assert_eq!(recovered.login_id, login_id);
    assert_eq!(recovered.role, AdminRole::Owner);

    let (status, role, disabled_at): (String, String, Option<chrono::DateTime<chrono::Utc>>) =
        sqlx::query_as("SELECT status, role, disabled_at FROM admin_users WHERE login_id = $1")
            .bind(&login_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((status.as_str(), role.as_str()), ("active", "owner"));
    assert!(disabled_at.is_none());

    // 옛 세션은 폐기, 옛 비밀번호는 안 되고 임시 비밀번호로 로그인(변경 강제)
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/admin/auth/refresh")
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "refreshToken": refresh_token }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        login_from(&app, &random_ip(), &login_id, PASSWORD).await,
        StatusCode::UNAUTHORIZED
    );
    let response = login_with(
        &app,
        &login_id,
        &recovered.temporary_password,
        &[("x-forwarded-for", &random_ip())],
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await["mustChangePassword"], true);

    let event: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM admin_login_events WHERE login_id = $1 AND event = 'account_recovered'",
    )
    .bind(&login_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(event, 1);

    // 감사 기록: 행위자 없음(콘솔), 이전 권한
    let (actor_id, detail): (Option<Uuid>, Value) = sqlx::query_as(
        "SELECT e.actor_id, e.detail FROM admin_audit_events e
         JOIN admin_users t ON t.id = e.target_id
         WHERE t.login_id = $1 AND e.action = 'account_recovered'",
    )
    .bind(&login_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(actor_id.is_none());
    assert_eq!(detail, json!({ "madeOwner": true, "roleBefore": "editor" }));

    assert!(matches!(
        recover_account(&pool, &unique_login_id(), false).await,
        Err(AppError::NotFound)
    ));
}
