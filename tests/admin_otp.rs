//! 관리자 2단계 인증(OTP): owner 등록 강제, 등록·로그인·재사용 차단·복구 코드·해제·초기화.
mod support;

use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{
    Method, Request, StatusCode,
    header::{AUTHORIZATION, CONTENT_TYPE},
};
use axum::response::Response;
use device_lover_api::admin_auth::recover_account;
use device_lover_api::auth::hash_password;
use device_lover_api::build_app;
use device_lover_api::config::{AdminAuthSettings, Settings};
use device_lover_api::state::AppState;
use hmac::{Hmac, Mac};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sha1::Sha1;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use uuid::Uuid;

const ADMIN_JWT_SECRET: &str = "test-admin-jwt-secret-at-least-32-bytes";
const PASSWORD: &str = "admin12345";

async fn connected_test_app() -> Option<(Router, PgPool)> {
    let Ok(database_url) = std::env::var("DATABASE_URL") else {
        eprintln!("skipping admin otp test: DATABASE_URL is not set");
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
        eprintln!("skipping admin otp test: database is unreachable: {error}");
        return None;
    }
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("migrations should succeed");
    let state = AppState::new(settings, pool.clone());
    Some((build_app(state, Duration::from_secs(5)), pool))
}

async fn insert_admin(pool: &PgPool, role: &str, must_change_password: bool) -> String {
    let login_id = format!("t{}", &Uuid::new_v4().simple().to_string()[..20]);
    sqlx::query(
        "INSERT INTO admin_users (login_id, name, password_hash, role, must_change_password)
         VALUES ($1, '테스트', $2, $3, $4)",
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

async fn body_json(response: Response) -> Value {
    let body = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&body).unwrap_or(Value::Null)
}

struct LoginResult {
    status: StatusCode,
    body: Value,
    access_token: Option<String>,
    refresh_token: Option<String>,
}

async fn login(app: &Router, login_id: &str, otp: Option<&str>) -> LoginResult {
    let mut body = json!({ "loginId": login_id, "password": PASSWORD });
    if let Some(otp) = otp {
        body["otp"] = json!(otp);
    }
    let response = send(
        app,
        Method::POST,
        "/api/v1/admin/auth/login",
        None,
        Some(body),
    )
    .await;
    let access_token = support::set_cookie(&response, "bo_at").filter(|value| !value.is_empty());
    let refresh_token = support::set_cookie(&response, "bo_rt").filter(|value| !value.is_empty());
    LoginResult {
        status: response.status(),
        body: body_json(response).await,
        access_token,
        refresh_token,
    }
}

fn error_code(body: &Value) -> &str {
    body["error"]["code"].as_str().unwrap_or_default()
}

/// 서버 구현과 따로 쓴 RFC 4648 base32 해독 + RFC 6238 TOTP
fn base32_decode(value: &str) -> Vec<u8> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = Vec::new();
    let (mut buffer, mut bits) = (0u64, 0);
    for byte in value.bytes() {
        let index = ALPHABET.iter().position(|c| *c == byte).unwrap() as u64;
        buffer = (buffer << 5) | index;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    out
}

fn code_at_step(secret_base32: &str, step: i64) -> String {
    let mut mac = <Hmac<Sha1> as Mac>::new_from_slice(&base32_decode(secret_base32)).unwrap();
    mac.update(&(step as u64).to_be_bytes());
    let hash = mac.finalize().into_bytes();
    let offset = usize::from(hash[19] & 0x0f);
    let binary = u32::from_be_bytes([
        hash[offset] & 0x7f,
        hash[offset + 1],
        hash[offset + 2],
        hash[offset + 3],
    ]);
    format!("{:06}", binary % 1_000_000)
}

fn current_step() -> i64 {
    chrono::Utc::now().timestamp() / 30
}

/// 등록 시작 → 첫 코드로 확인. 확인에 쓴 구간은 지금보다 한 구간 앞(cur-1)이라, 이후 cur+1
/// 코드는 30초 경계를 넘어도 항상 "아직 안 쓴, 허용 범위 안" 코드가 된다.
async fn enroll(app: &Router, token: &str) -> (String, Vec<String>, i64) {
    let response = send(
        app,
        Method::POST,
        "/api/v1/admin/me/otp/setup",
        Some(token),
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let setup = body_json(response).await;
    let secret = setup["secret"].as_str().unwrap().to_owned();
    assert!(setup["otpauthUri"].as_str().unwrap().contains(&secret));
    assert!(setup["qrSvg"].as_str().unwrap().contains("<svg"));

    let wrong = send(
        app,
        Method::POST,
        "/api/v1/admin/me/otp/enable",
        Some(token),
        Some(json!({ "code": "000000" })),
    )
    .await;
    // 000000이 우연히 맞을 확률은 무시할 만하다(3/1,000,000).
    assert_eq!(wrong.status(), StatusCode::BAD_REQUEST);

    let used_step = current_step() - 1;
    let response = send(
        app,
        Method::POST,
        "/api/v1/admin/me/otp/enable",
        Some(token),
        Some(json!({ "code": code_at_step(&secret, used_step) })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let codes: Vec<String> = body_json(response).await["recoveryCodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|code| code.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(codes.len(), 10);
    (secret, codes, used_step)
}

#[tokio::test]
async fn owner_must_enroll_and_then_log_in_with_a_code() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    let owner = insert_admin(&pool, "owner", false).await;

    // 1) 등록 전: 로그인은 되지만 owner API는 막히고, 내 정보·등록 API만 열린다.
    let first = login(&app, &owner, None).await;
    assert_eq!(first.status, StatusCode::OK);
    assert_eq!(first.body["otpSetupRequired"], true);
    let token = first.access_token.unwrap();
    let blocked = send(
        &app,
        Method::GET,
        "/api/v1/admin/accounts",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(blocked.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body_json(blocked).await), "otp_setup_required");
    let catalog = send(&app, Method::GET, "/api/v1/brands", Some(&token), None).await;
    assert_eq!(catalog.status(), StatusCode::FORBIDDEN);
    let me = body_json(send(&app, Method::GET, "/api/v1/admin/me", Some(&token), None).await).await;
    assert_eq!(me["otpEnabled"], false);
    assert_eq!(me["otpSetupRequired"], true);

    // 2) 등록하면 다른 세션은 폐기되고, refresh한 세션은 owner API를 쓴다.
    let other_session = login(&app, &owner, None).await.refresh_token.unwrap();
    let (secret, recovery_codes, used_step) = enroll(&app, &token).await;
    let refreshed = app
        .clone()
        .oneshot(support::session_request(
            "/api/v1/admin/auth/refresh",
            &first.refresh_token.unwrap(),
        ))
        .await
        .unwrap();
    assert_eq!(refreshed.status(), StatusCode::OK);
    let refreshed_token = support::set_cookie(&refreshed, "bo_at").unwrap();
    assert_eq!(body_json(refreshed).await["otpSetupRequired"], false);
    let allowed = send(
        &app,
        Method::GET,
        "/api/v1/admin/accounts",
        Some(&refreshed_token),
        None,
    )
    .await;
    assert_eq!(allowed.status(), StatusCode::OK);
    let revoked = app
        .clone()
        .oneshot(support::session_request(
            "/api/v1/admin/auth/refresh",
            &other_session,
        ))
        .await
        .unwrap();
    assert_eq!(revoked.status(), StatusCode::UNAUTHORIZED);
    let again = send(
        &app,
        Method::POST,
        "/api/v1/admin/me/otp/setup",
        Some(&refreshed_token),
        None,
    )
    .await;
    assert_eq!(again.status(), StatusCode::CONFLICT);

    // 3) 이제 로그인에 코드가 필요하다. 코드 없이는 otp_required(실패로 안 셈), 틀리면 invalid_otp.
    let missing = login(&app, &owner, None).await;
    assert_eq!(missing.status, StatusCode::UNAUTHORIZED);
    assert_eq!(error_code(&missing.body), "otp_required");
    assert!(missing.access_token.is_none());
    let wrong = login(&app, &owner, Some("000000")).await;
    assert_eq!(error_code(&wrong.body), "invalid_otp");
    // 등록 확인에 쓴 코드는 다시 쓸 수 없다.
    let replay = login(&app, &owner, Some(&code_at_step(&secret, used_step))).await;
    assert_eq!(error_code(&replay.body), "invalid_otp");

    let next_code = code_at_step(&secret, current_step() + 1);
    let ok = login(&app, &owner, Some(&next_code)).await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.body);
    assert_eq!(ok.body["otpSetupRequired"], false);
    let reused = login(&app, &owner, Some(&next_code)).await;
    assert_eq!(error_code(&reused.body), "invalid_otp");

    // 4) 복구 코드: 형식을 느슨하게 받고, 한 번만 쓴다.
    let recovery = recovery_codes[0].to_uppercase().replace('-', " ");
    let recovered = login(&app, &owner, Some(&recovery)).await;
    assert_eq!(recovered.status, StatusCode::OK, "{}", recovered.body);
    let recovery_again = login(&app, &owner, Some(&recovery_codes[0])).await;
    assert_eq!(error_code(&recovery_again.body), "invalid_otp");
}

#[tokio::test]
async fn disable_requires_password_and_code_and_owner_must_enroll_again() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    let owner = insert_admin(&pool, "owner", false).await;
    let first = login(&app, &owner, None).await;
    let token = first.access_token.unwrap();
    let (_secret, recovery_codes, _) = enroll(&app, &token).await;

    for (password, code) in [
        ("wrong-password1", recovery_codes[0].as_str()),
        (PASSWORD, "000000"),
    ] {
        let response = send(
            &app,
            Method::POST,
            "/api/v1/admin/me/otp/disable",
            Some(&token),
            Some(json!({ "currentPassword": password, "code": code })),
        )
        .await;
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "{password} {code}"
        );
    }
    let disabled = send(
        &app,
        Method::POST,
        "/api/v1/admin/me/otp/disable",
        Some(&token),
        Some(json!({ "currentPassword": PASSWORD, "code": recovery_codes[1] })),
    )
    .await;
    assert_eq!(disabled.status(), StatusCode::NO_CONTENT);

    let me = body_json(send(&app, Method::GET, "/api/v1/admin/me", Some(&token), None).await).await;
    assert_eq!(me["otpEnabled"], false);
    assert_eq!(me["otpSetupRequired"], true);
    let blocked = send(
        &app,
        Method::GET,
        "/api/v1/admin/accounts",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(error_code(&body_json(blocked).await), "otp_setup_required");
    // 해제 뒤에는 비밀번호만으로 로그인된다(그리고 다시 등록하게 된다).
    let relogin = login(&app, &owner, None).await;
    assert_eq!(relogin.status, StatusCode::OK);
    assert_eq!(relogin.body["otpSetupRequired"], true);
}

#[tokio::test]
async fn editor_is_optional_and_owner_or_console_can_reset() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    // editor는 등록 없이도 카탈로그 API를 쓴다.
    let editor = insert_admin(&pool, "editor", false).await;
    let editor_token = login(&app, &editor, None).await.access_token.unwrap();
    let catalog = send(
        &app,
        Method::GET,
        "/api/v1/brands",
        Some(&editor_token),
        None,
    )
    .await;
    assert_eq!(catalog.status(), StatusCode::OK);
    enroll(&app, &editor_token).await;
    assert_eq!(
        error_code(&login(&app, &editor, None).await.body),
        "otp_required"
    );

    // owner가 editor의 OTP를 초기화하면 editor 세션은 끊기고 비밀번호만으로 다시 들어온다.
    let owner = insert_admin(&pool, "owner", false).await;
    let owner_first = login(&app, &owner, None).await;
    let owner_token = owner_first.access_token.unwrap();
    enroll(&app, &owner_token).await;
    let owner_token = support::set_cookie(
        &app.clone()
            .oneshot(support::session_request(
                "/api/v1/admin/auth/refresh",
                &owner_first.refresh_token.unwrap(),
            ))
            .await
            .unwrap(),
        "bo_at",
    )
    .unwrap();
    let editor_id: Uuid = sqlx::query_scalar("SELECT id FROM admin_users WHERE login_id = $1")
        .bind(&editor)
        .fetch_one(&pool)
        .await
        .unwrap();
    let reset = send(
        &app,
        Method::POST,
        &format!("/api/v1/admin/accounts/{editor_id}/otp/reset"),
        Some(&owner_token),
        None,
    )
    .await;
    assert_eq!(reset.status(), StatusCode::OK);
    assert_eq!(body_json(reset).await["otpEnabled"], false);
    let gone = send(
        &app,
        Method::GET,
        "/api/v1/brands",
        Some(&editor_token),
        None,
    )
    .await;
    assert_eq!(gone.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(login(&app, &editor, None).await.status, StatusCode::OK);
    let action: String = sqlx::query_scalar(
        "SELECT action FROM admin_audit_events WHERE target_id = $1 ORDER BY id DESC LIMIT 1",
    )
    .bind(editor_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(action, "otp_reset");

    // 서버 콘솔 복구(admin-recover)도 OTP를 지운다(휴대폰 분실·암호화 키 분실 대비).
    recover_account(&pool, &owner, false).await.unwrap();
    let enabled: bool = sqlx::query_scalar(
        "SELECT otp_enabled_at IS NOT NULL FROM admin_users WHERE login_id = $1",
    )
    .bind(&owner)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!enabled);
}

#[tokio::test]
async fn setup_waits_for_password_change() {
    let Some((app, pool)) = connected_test_app().await else {
        return;
    };
    // 빈 DB에서 만들어지는 최초 owner(bootstrap)와 같은 상태: 비밀번호 변경 → OTP 등록 순서.
    let owner = insert_admin(&pool, "owner", true).await;
    let first = login(&app, &owner, None).await;
    assert_eq!(first.body["mustChangePassword"], true);
    assert_eq!(first.body["otpSetupRequired"], true);
    let token = first.access_token.unwrap();
    let setup = send(
        &app,
        Method::POST,
        "/api/v1/admin/me/otp/setup",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(setup.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        error_code(&body_json(setup).await),
        "password_change_required"
    );
}
