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
use device_lover_api::config::{AdminAuthSettings, BootstrapAdmin, Settings};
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
        eprintln!("skipping admin auth test: DATABASE_URL is not set");
        return None;
    };

    let settings = Settings {
        host: [0, 0, 0, 0].into(),
        port: 0,
        database_url: database_url.clone(),
        admin: AdminAuthSettings::new(ADMIN_JWT_SECRET.to_owned()),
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
        eprintln!("skipping admin auth test: database is unreachable: {error}");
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

async fn insert_admin(pool: &PgPool, role: &str, must_change_password: bool) -> String {
    let login_id = unique_login_id();
    sqlx::query(
        "INSERT INTO admin_users (login_id, name, password_hash, role, must_change_password)
         VALUES ($1, 'Test Admin', $2, $3, $4)",
    )
    .bind(&login_id)
    .bind(hash_password(PASSWORD).unwrap())
    .bind(role)
    .bind(must_change_password)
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

async fn refresh(app: &Router, refresh_token: &str) -> Response {
    app.clone()
        .oneshot(support::session_request(
            "/api/v1/admin/auth/refresh",
            refresh_token,
        ))
        .await
        .unwrap()
}

#[tokio::test]
async fn login_me_and_refresh_rotation_with_reuse_detection() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    let login_id = insert_admin(&pool, "owner", false).await;

    // 대문자·공백이 섞여도 정규화해서 로그인된다.
    let response = login(&app, &format!("  {} ", login_id.to_uppercase()), PASSWORD).await;
    assert_eq!(response.status(), StatusCode::OK);
    let tokens = json_body(response).await;
    let access_token = tokens["accessToken"].as_str().unwrap().to_owned();
    let first_rt = tokens["refreshToken"].as_str().unwrap().to_owned();
    assert_eq!(tokens["mustChangePassword"], false);

    let response = send(
        &app,
        Method::GET,
        "/api/v1/admin/me",
        Some(&access_token),
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let me = json_body(response).await;
    assert_eq!(me["loginId"], login_id);
    assert_eq!(me["role"], "owner");

    // 회전: 새 RT 발급
    let response = refresh(&app, &first_rt).await;
    assert_eq!(response.status(), StatusCode::OK);
    let rotated = json_body(response).await;
    let second_rt = rotated["refreshToken"].as_str().unwrap().to_owned();
    assert_ne!(second_rt, first_rt);

    // grace 안에 최신 RT로 다시 와도 또 회전하지 않는다(AT만).
    let response = refresh(&app, &second_rt).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(json_body(response).await["refreshToken"].is_null());

    // grace 안의 직전 RT: AT만 재발급, RT는 null
    let response = refresh(&app, &first_rt).await;
    assert_eq!(response.status(), StatusCode::OK);
    let grace = json_body(response).await;
    assert!(grace["accessToken"].is_string());
    assert!(grace["refreshToken"].is_null());

    // grace 밖의 직전 RT 재사용(새 RT는 이미 쓰였으니 응답 유실이 아니다) → 세션 폐기, 최신 RT도 더는 못 씀
    sqlx::query(
        "UPDATE admin_sessions SET rotated_at = now() - interval '1 minute'
         WHERE admin_user_id = (SELECT id FROM admin_users WHERE login_id = $1)",
    )
    .bind(&login_id)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        refresh(&app, &first_rt).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        refresh(&app, &second_rt).await.status(),
        StatusCode::UNAUTHORIZED
    );

    let reuse_events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM admin_login_events WHERE login_id = $1 AND event = 'refresh_reuse_detected'",
    )
    .bind(&login_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(reuse_events, 1);

    // 폐기된 세션의 AT로는 /me가 막힌다(세션 확인).
    let response = send(
        &app,
        Method::GET,
        "/api/v1/admin/me",
        Some(&access_token),
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

/// 시간이 흐른 것처럼 세션의 회전 시각들을 함께 1분 앞당긴다(서로 같던 값은 같게 유지).
async fn age_session(pool: &sqlx::PgPool, login_id: &str) {
    sqlx::query(
        "UPDATE admin_sessions
         SET rotated_at = rotated_at - interval '1 minute',
             last_used_at = last_used_at - interval '1 minute',
             recovered_at = recovered_at - interval '1 minute'
         WHERE admin_user_id = (SELECT id FROM admin_users WHERE login_id = $1)",
    )
    .bind(login_id)
    .execute(pool)
    .await
    .unwrap();
}

async fn count_events(pool: &sqlx::PgPool, login_id: &str, event: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM admin_login_events WHERE login_id = $1 AND event = $2")
        .bind(login_id)
        .bind(event)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn refreshed_rt(app: &Router, refresh_token: &str) -> String {
    let response = refresh(app, refresh_token).await;
    assert_eq!(response.status(), StatusCode::OK);
    json_body(response).await["refreshToken"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn lost_rotation_is_recovered_once_and_abandoned_rt_counts_as_reuse() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    let login_id = insert_admin(&pool, "editor", false).await;
    let response = login(&app, &login_id, PASSWORD).await;
    let first_rt = json_body(response).await["refreshToken"]
        .as_str()
        .unwrap()
        .to_owned();

    // 회전 응답(second_rt)을 브라우저가 못 받았다 → grace가 지난 뒤 first_rt로 다시 온다.
    let lost_rt = refreshed_rt(&app, &first_rt).await;
    age_session(&pool, &login_id).await;
    let response = refresh(&app, &first_rt).await;
    assert_eq!(response.status(), StatusCode::OK);
    let recovered = json_body(response).await;
    let recovered_rt = recovered["refreshToken"].as_str().unwrap().to_owned();
    assert!(recovered["accessToken"].is_string());
    assert_ne!(recovered_rt, first_rt);
    assert_ne!(recovered_rt, lost_rt);
    assert_eq!(count_events(&pool, &login_id, "refresh_recovered").await, 1);

    // 같은 브라우저가 first_rt로 동시에 보낸 다른 요청: grace → AT만
    let response = refresh(&app, &first_rt).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(json_body(response).await["refreshToken"].is_null());

    // 복구로 받은 RT는 평소처럼 회전된다.
    age_session(&pool, &login_id).await;
    let next_rt = refreshed_rt(&app, &recovered_rt).await;

    // 못 받았다던 RT가 나타났다 = 그 RT를 받은 쪽이 따로 있었다 → 세션 폐기
    assert_eq!(
        refresh(&app, &lost_rt).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        refresh(&app, &next_rt).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        count_events(&pool, &login_id, "refresh_reuse_detected").await,
        1
    );
}

#[tokio::test]
async fn second_recovery_in_a_row_is_treated_as_reuse() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    let login_id = insert_admin(&pool, "editor", false).await;
    let response = login(&app, &login_id, PASSWORD).await;
    let first_rt = json_body(response).await["refreshToken"]
        .as_str()
        .unwrap()
        .to_owned();

    refreshed_rt(&app, &first_rt).await;
    age_session(&pool, &login_id).await;
    let recovered_rt = refreshed_rt(&app, &first_rt).await;

    // 복구 회전 뒤 새 RT를 한 번도 안 쓴 채 first_rt가 또 오면, 복구된 RT를 받은 쪽과
    // first_rt를 가진 쪽이 따로 있는 것 → 재사용으로 본다(abandoned 기록을 덮어쓰지 않는다).
    age_session(&pool, &login_id).await;
    assert_eq!(
        refresh(&app, &first_rt).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        refresh(&app, &recovered_rt).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(count_events(&pool, &login_id, "refresh_recovered").await, 1);
    assert_eq!(
        count_events(&pool, &login_id, "refresh_reuse_detected").await,
        1
    );
}

#[tokio::test]
async fn wrong_password_and_unknown_id_share_401_and_locked_account_is_423() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    let login_id = insert_admin(&pool, "editor", false).await;

    let unknown = login(&app, &unique_login_id(), PASSWORD).await;
    assert_eq!(unknown.status(), StatusCode::UNAUTHORIZED);
    let wrong = login(&app, &login_id, "wrong12345").await;
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        json_body(unknown).await["error"]["code"],
        json_body(wrong).await["error"]["code"]
    );

    // 잠긴 동안에는 올바른 비밀번호도 거부(잠금 조건은 tests/admin_login_limits.rs)
    sqlx::query(
        "UPDATE admin_users SET locked_until = now() + interval '10 minutes' WHERE login_id = $1",
    )
    .bind(&login_id)
    .execute(&pool)
    .await
    .unwrap();
    let response = login(&app, &login_id, PASSWORD).await;
    assert_eq!(response.status(), StatusCode::LOCKED);
    assert_eq!(json_body(response).await["error"]["code"], "account_locked");

    // 잠금이 풀리면 로그인된다.
    sqlx::query(
        "UPDATE admin_users SET locked_until = now() - interval '1 second' WHERE login_id = $1",
    )
    .bind(&login_id)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        login(&app, &login_id, PASSWORD).await.status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn disabled_account_cannot_login() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    let login_id = insert_admin(&pool, "editor", false).await;
    sqlx::query("UPDATE admin_users SET status = 'disabled' WHERE login_id = $1")
        .bind(&login_id)
        .execute(&pool)
        .await
        .unwrap();

    assert_eq!(
        login(&app, &login_id, PASSWORD).await.status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn forced_password_change_flow() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    let login_id = insert_admin(&pool, "owner", true).await;

    let tokens = json_body(login(&app, &login_id, PASSWORD).await).await;
    assert_eq!(tokens["mustChangePassword"], true);
    let access_token = tokens["accessToken"].as_str().unwrap().to_owned();
    let refresh_token = tokens["refreshToken"].as_str().unwrap().to_owned();

    // 다른 기기 세션(변경 후 폐기돼야 함)
    let other = json_body(login(&app, &login_id, PASSWORD).await).await;
    let other_rt = other["refreshToken"].as_str().unwrap().to_owned();

    let change =
        |current: &str, new: &str| json!({ "currentPassword": current, "newPassword": new });
    let uri = "/api/v1/admin/me/password";

    let weak = send(
        &app,
        Method::POST,
        uri,
        Some(&access_token),
        Some(change(PASSWORD, "abcdefghij")),
    )
    .await;
    assert_eq!(weak.status(), StatusCode::BAD_REQUEST);
    let wrong_current = send(
        &app,
        Method::POST,
        uri,
        Some(&access_token),
        Some(change("nope123456", "newpass1234")),
    )
    .await;
    assert_eq!(wrong_current.status(), StatusCode::BAD_REQUEST);
    let same = send(
        &app,
        Method::POST,
        uri,
        Some(&access_token),
        Some(change(PASSWORD, PASSWORD)),
    )
    .await;
    assert_eq!(same.status(), StatusCode::BAD_REQUEST);

    let ok = send(
        &app,
        Method::POST,
        uri,
        Some(&access_token),
        Some(change(PASSWORD, "newpass1234")),
    )
    .await;
    assert_eq!(ok.status(), StatusCode::NO_CONTENT);

    // 현재 세션은 유지되고, refresh하면 변경 필요 플래그가 풀린다.
    let refreshed = json_body(refresh(&app, &refresh_token).await).await;
    assert_eq!(refreshed["mustChangePassword"], false);
    // 다른 세션은 폐기
    assert_eq!(
        refresh(&app, &other_rt).await.status(),
        StatusCode::UNAUTHORIZED
    );
    // 새 비밀번호로 로그인
    assert_eq!(
        login(&app, &login_id, "newpass1234").await.status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn logout_revokes_refresh_token() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    let login_id = insert_admin(&pool, "editor", false).await;
    let tokens = json_body(login(&app, &login_id, PASSWORD).await).await;
    let refresh_token = tokens["refreshToken"].as_str().unwrap().to_owned();

    let logout = || {
        app.clone().oneshot(support::session_request(
            "/api/v1/admin/auth/logout",
            &refresh_token,
        ))
    };
    let response = logout().await.unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(support::set_cookie(&response, "bo_at").as_deref(), Some(""));
    assert_eq!(support::set_cookie(&response, "bo_rt").as_deref(), Some(""));
    // 멱등
    assert_eq!(logout().await.unwrap().status(), StatusCode::NO_CONTENT);

    assert_eq!(
        refresh(&app, &refresh_token).await.status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn session_limit_revokes_oldest() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    let login_id = insert_admin(&pool, "editor", false).await;

    let mut refresh_tokens = Vec::new();
    for _ in 0..6 {
        let tokens = json_body(login(&app, &login_id, PASSWORD).await).await;
        refresh_tokens.push(tokens["refreshToken"].as_str().unwrap().to_owned());
    }

    // 6번째 로그인 때 가장 오래된 1개가 밀려난다.
    assert_eq!(
        refresh(&app, &refresh_tokens[0]).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        refresh(&app, &refresh_tokens[5]).await.status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn foreign_or_missing_token_is_rejected() {
    let Some((app, _pool)) = connected_test_app().await else {
        return;
    };
    let (foreign_token, _) = device_lover_api::admin_auth::encode_access_token(
        "another-secret-that-is-at-least-32-bytes",
        chrono::Duration::minutes(15),
        chrono::Utc::now(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        device_lover_api::admin_auth::AdminRole::Owner,
        false,
        false,
    )
    .unwrap();

    let response = send(
        &app,
        Method::GET,
        "/api/v1/admin/me",
        Some(&foreign_token),
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = send(&app, Method::GET, "/api/v1/admin/me", None, None).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn bootstrap_creates_owner_only_when_no_admin_exists() {
    let Some((_app, pool)) = connected_test_app().await else {
        return;
    };
    let mut settings = AdminAuthSettings::new(ADMIN_JWT_SECRET.to_owned());
    let login_id = unique_login_id();
    settings.bootstrap = Some(BootstrapAdmin {
        login_id: login_id.clone(),
        password: PASSWORD.to_owned(),
    });

    // 다른 테스트가 만든 관리자가 있으면 만들지 않는다.
    insert_admin(&pool, "editor", false).await;
    device_lover_api::admin_auth::bootstrap_admin(&pool, &settings)
        .await
        .unwrap();
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM admin_users WHERE login_id = $1)")
            .bind(&login_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(!exists);
}

fn cookie_request(method: Method, uri: &str, cookie: &str, origin: Option<&str>) -> Request<Body> {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header(axum::http::header::COOKIE, cookie);
    if let Some(origin) = origin {
        request = request.header(axum::http::header::ORIGIN, origin);
    }
    request.body(Body::empty()).unwrap()
}

#[tokio::test]
async fn browser_session_uses_cookies_with_origin_checks() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    let login_id = insert_admin(&pool, "editor", false).await;
    let response = login(&app, &login_id, PASSWORD).await;
    assert_eq!(response.status(), StatusCode::OK);
    let set_cookies: Vec<String> = response
        .headers()
        .get_all(axum::http::header::SET_COOKIE)
        .iter()
        .map(|value| value.to_str().unwrap().to_owned())
        .collect();
    assert!(set_cookies.iter().all(|cookie| cookie.contains("HttpOnly")
        && cookie.contains("SameSite=Lax")
        && cookie.contains("Secure")
        && cookie.contains("Path=/")));
    let access_token = support::set_cookie(&response, "bo_at").unwrap();
    let refresh_token = support::set_cookie(&response, "bo_rt").unwrap();
    // 본문에는 토큰이 없다(스크립트가 읽지 못하게)
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert!(body.get("accessToken").is_none() && body.get("refreshToken").is_none());

    // AT 쿠키로 조회
    let at_cookie = format!("bo_at={access_token}");
    let me = app
        .clone()
        .oneshot(cookie_request(
            Method::GET,
            "/api/v1/admin/me",
            &at_cookie,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(me.status(), StatusCode::OK);

    // 쿠키 인증 변경 요청은 허용된 Origin만(없거나 다르면 403)
    for origin in [None, Some("http://evil.test")] {
        let response = app
            .clone()
            .oneshot(cookie_request(
                Method::POST,
                "/api/v1/admin/me/password",
                &at_cookie,
                origin,
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    let rt_cookie = format!("bo_rt={refresh_token}");
    let response = app
        .clone()
        .oneshot(cookie_request(
            Method::POST,
            "/api/v1/admin/auth/refresh",
            &rt_cookie,
            Some("http://evil.test"),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    // 화면 이동용 GET refresh: 허용 출처 밖으로는 안 보낸다
    let response = app
        .clone()
        .oneshot(cookie_request(
            Method::GET,
            "/api/v1/admin/auth/refresh?return_to=https%3A%2F%2Fevil.test%2F",
            &rt_cookie,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // 쿠키를 회전하고 되돌아간다
    let response = app
        .clone()
        .oneshot(cookie_request(
            Method::GET,
            "/api/v1/admin/auth/refresh?return_to=http%3A%2F%2Fbo.test%2Fdevices%3Fpage%3D2",
            &rt_cookie,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        response.headers()[axum::http::header::LOCATION],
        "http://bo.test/devices?page=2"
    );
    let rotated = support::set_cookie(&response, "bo_rt").unwrap();
    assert!(!rotated.is_empty() && rotated != refresh_token);
    assert!(support::set_cookie(&response, "bo_at").is_some_and(|value| !value.is_empty()));

    // 죽은 세션이면 쿠키를 지우고 되돌린다(BO는 쿠키가 없으니 로그인 화면으로)
    sqlx::query("UPDATE admin_sessions SET revoked_at = now() WHERE admin_user_id = (SELECT id FROM admin_users WHERE login_id = $1)")
        .bind(&login_id)
        .execute(&pool)
        .await
        .unwrap();
    let response = app
        .clone()
        .oneshot(cookie_request(
            Method::GET,
            "/api/v1/admin/auth/refresh?return_to=http%3A%2F%2Fbo.test%2F",
            &format!("bo_rt={rotated}"),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(support::set_cookie(&response, "bo_rt").as_deref(), Some(""));
    assert_eq!(support::set_cookie(&response, "bo_at").as_deref(), Some(""));
}

#[tokio::test]
async fn dev_login_needs_the_dev_token() {
    let Ok(database_url) = std::env::var("DATABASE_URL") else {
        return;
    };
    let Some((_, pool)) = connected_test_app().await else {
        return;
    };
    let mut admin = AdminAuthSettings::new(ADMIN_JWT_SECRET.to_owned());
    admin.dev_token = Some("dev-token".to_owned());
    let settings = Settings {
        host: [0, 0, 0, 0].into(),
        port: 0,
        database_url,
        admin,
        public_origins: Vec::new(),
        admin_origins: vec![support::TEST_ORIGIN.to_owned()],
        api_docs: false,
        traffic: device_lover_api::config::TrafficSettings::default(),
    };
    let app = build_app(
        AppState::new(settings, pool.clone()),
        Duration::from_secs(5),
    );
    let login_id = insert_admin(&pool, "editor", false).await;
    let dev_login = |token: &str| {
        app.clone().oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/admin/auth/dev-login")
                .header(AUTHORIZATION, format!("Bearer {token}"))
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "loginId": login_id }).to_string()))
                .unwrap(),
        )
    };

    assert_eq!(
        dev_login("wrong").await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let response = dev_login("dev-token").await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(support::set_cookie(&response, "bo_at").is_some_and(|value| !value.is_empty()));

    // 토큰이 설정되지 않은 앱(릴리스 빌드와 같음)에는 경로가 없는 것처럼 404
    let (app, _) = connected_test_app().await.unwrap();
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/admin/auth/dev-login")
                .header(AUTHORIZATION, "Bearer dev-token")
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "loginId": login_id }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}
