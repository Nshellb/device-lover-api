//! 통합 테스트 공용: 관리자 API는 매 요청 세션·계정을 DB에서 확인하므로, 실제 계정·세션 행을
//! 만들고 그 세션의 AT를 발급한다. 로그인(argon2)을 거치지 않아 빠르다.
#![allow(dead_code)]

use std::sync::OnceLock;

use device_lover_api::admin_auth::{AdminRole, encode_access_token};
use sqlx::PgPool;
use uuid::Uuid;

pub const ADMIN_JWT_SECRET: &str = "test-admin-jwt-secret-at-least-32-bytes";

pub struct TestAdmin {
    pub id: Uuid,
    pub session_id: Uuid,
    pub token: String,
}

/// `role`("owner"/"editor") 계정과 활성 세션을 만들고 AT를 돌려준다.
/// owner는 OTP를 등록한 상태로 만든다(등록 전 owner는 owner API가 막히므로). 비밀값은 가짜라
/// 코드 검증에는 쓸 수 없다. OTP 흐름 자체는 tests/admin_otp.rs가 실제 등록으로 확인한다.
pub async fn insert_admin_session(
    pool: &PgPool,
    role: &str,
    must_change_password: bool,
) -> TestAdmin {
    let login_id = format!("t{}", &Uuid::new_v4().simple().to_string()[..20]);
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO admin_users
             (login_id, name, password_hash, role, must_change_password, otp_secret, otp_enabled_at)
         VALUES ($1, '테스트', 'not-a-real-hash', $2, $3,
                 CASE WHEN $2 = 'owner' THEN '\\x00'::bytea END,
                 CASE WHEN $2 = 'owner' THEN now() END)
         RETURNING id",
    )
    .bind(&login_id)
    .bind(role)
    .bind(must_change_password)
    .fetch_one(pool)
    .await
    .unwrap();
    let session_id: Uuid = sqlx::query_scalar(
        "INSERT INTO admin_sessions (admin_user_id, token_hash, idle_expires_at, absolute_expires_at)
         VALUES ($1, $2, now() + interval '2 hours', now() + interval '12 hours') RETURNING id",
    )
    .bind(id)
    .bind(Uuid::new_v4().as_bytes().to_vec())
    .fetch_one(pool)
    .await
    .unwrap();
    let role = AdminRole::parse(role).unwrap();
    let (token, _) = encode_access_token(
        ADMIN_JWT_SECRET,
        chrono::Duration::minutes(15),
        chrono::Utc::now(),
        id,
        session_id,
        role,
        must_change_password,
        false,
    )
    .unwrap();
    TestAdmin {
        id,
        session_id,
        token,
    }
}

/// DB 세션이 없는 AT. 인증 전에 끝나는 라우팅(404·405) 검사나, 세션이 없으면 401임을 확인할 때 쓴다.
pub fn sessionless_token(role: AdminRole) -> String {
    encode_access_token(
        ADMIN_JWT_SECRET,
        chrono::Duration::minutes(15),
        chrono::Utc::now(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        role,
        false,
        false,
    )
    .unwrap()
    .0
}

static SHARED_EDITOR: OnceLock<String> = OnceLock::new();

/// 테스트 바이너리 하나에서 같이 쓰는 editor AT. DB 테스트에서 마이그레이션 뒤 한 번 호출해 둔다.
pub async fn ensure_shared_editor(pool: &PgPool) {
    if SHARED_EDITOR.get().is_none() {
        let admin = insert_admin_session(pool, "editor", false).await;
        let _ = SHARED_EDITOR.set(admin.token);
    }
}

/// `ensure_shared_editor` 전이면 세션 없는 AT(라우팅 검사용).
pub fn shared_editor_bearer() -> String {
    let token = SHARED_EDITOR
        .get()
        .cloned()
        .unwrap_or_else(|| sessionless_token(AdminRole::Editor));
    format!("Bearer {token}")
}

/// 테스트용 임의 IP(문서용 대역이 아닌 10.0.0.0/8 안에서 무작위).
pub fn random_ip() -> String {
    let bytes = *Uuid::new_v4().as_bytes();
    format!("10.{}.{}.{}", bytes[0], bytes[1], bytes[2])
}

/// BO 브라우저가 싣는 Origin. 각 테스트 앱의 `admin_origins`와 같다.
#[allow(dead_code)]
pub const TEST_ORIGIN: &str = "http://bo.test";

/// 응답의 Set-Cookie에서 값을 꺼낸다(삭제 쿠키는 빈 문자열).
#[allow(dead_code)]
pub fn set_cookie(response: &axum::response::Response, name: &str) -> Option<String> {
    response
        .headers()
        .get_all(axum::http::header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .filter_map(|value| value.split(';').next()?.split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value.to_owned())
}

/// refresh·logout 요청: RT 쿠키와 허용된 Origin을 싣는다.
#[allow(dead_code)]
pub fn session_request(path: &str, refresh_token: &str) -> axum::http::Request<axum::body::Body> {
    axum::http::Request::builder()
        .method(axum::http::Method::POST)
        .uri(path)
        .header(axum::http::header::ORIGIN, TEST_ORIGIN)
        .header(axum::http::header::COOKIE, format!("bo_rt={refresh_token}"))
        .body(axum::body::Body::empty())
        .unwrap()
}
