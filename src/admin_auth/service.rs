use std::sync::OnceLock;

use chrono::{DateTime, Duration, Utc};
use sqlx::{Executor, Postgres, Transaction};
use uuid::Uuid;

use super::otp::{self, CodeMatch};
use super::{
    AdminRole, AdminSession, ClientMeta, encode_access_token, generate_refresh_token,
    hash_refresh_token, normalize_login_id, validate_password,
};
use crate::auth::{hash_password, verify_password};
use crate::config::AdminAuthSettings;
use crate::dto::{AdminMeResponse, AdminOtpEnabledResponse, AdminOtpSetupResponse};
use crate::error::AppError;
use crate::models::{AdminSessionRow, AdminUserRow};
use crate::state::AppState;

// 로그인 시도 제한. 실패는 admin_login_events에 남기고 시간창으로 센다.
// 같은 IP에서 한 계정을 5번 틀리면 그 IP만 막고(429), 계정 전체 잠금(423)은 여러 IP에서
// 1시간에 30번 틀렸을 때만 건다. IP 하나로는 15분에 5번까지라 남의 계정을 잠글 수 없다.
/// 같은 IP·같은 계정 실패 허용 횟수(시간창 안)
pub const MAX_FAILURES_PER_IP_AND_ACCOUNT: i64 = 5;
/// 같은 IP의 전체 실패 허용 횟수(여러 계정에 돌려 넣는 시도 차단)
pub const MAX_FAILURES_PER_IP: i64 = 20;
pub const IP_THROTTLE_WINDOW_MINUTES: i32 = 15;
/// 모든 IP를 합친 계정 실패 허용 횟수. 넘으면 계정을 잠근다(분산 대입 차단).
pub const MAX_FAILURES_PER_ACCOUNT: i64 = 30;
pub const ACCOUNT_FAILURE_WINDOW_MINUTES: i32 = 60;
pub const LOCK_DURATION_MINUTES: i32 = 15;
/// 계정당 동시 활성 세션 수. 넘치면 가장 오래 안 쓴 세션부터 폐기한다.
pub const MAX_ACTIVE_SESSIONS: i64 = 5;
/// 같은 RT로 동시에 들어온 refresh를 탈취로 오판하지 않기 위한 유예 시간.
pub const REFRESH_GRACE_SECONDS: i64 = 10;
/// 만료·폐기된 세션 행을 지우기까지의 보관 기간(접속기록은 admin_login_events에 따로 남는다).
const STALE_SESSION_RETENTION_DAYS: i32 = 30;

pub struct IssuedTokens {
    pub access_token: String,
    pub access_token_expires_at: DateTime<Utc>,
    pub refresh_token: Option<String>,
    pub refresh_token_expires_at: DateTime<Utc>,
    pub must_change_password: bool,
    pub otp_setup_required: bool,
}

#[derive(Clone, Copy)]
enum LoginEvent {
    LoginSuccess,
    LoginFailure,
    LoginLocked,
    LoginThrottled,
    Logout,
    RefreshReuseDetected,
    RefreshRecovered,
    PasswordChanged,
    OtpEnabled,
    OtpDisabled,
    OtpRecoveryCodeUsed,
}

impl LoginEvent {
    fn as_str(self) -> &'static str {
        match self {
            Self::LoginSuccess => "login_success",
            Self::LoginFailure => "login_failure",
            Self::LoginLocked => "login_locked",
            Self::LoginThrottled => "login_throttled",
            Self::Logout => "logout",
            Self::RefreshReuseDetected => "refresh_reuse_detected",
            Self::RefreshRecovered => "refresh_recovered",
            Self::PasswordChanged => "password_changed",
            Self::OtpEnabled => "otp_enabled",
            Self::OtpDisabled => "otp_disabled",
            Self::OtpRecoveryCodeUsed => "otp_recovery_code_used",
        }
    }
}

/// OTP를 등록한 계정은 `otp`(인증 앱 6자리 또는 복구 코드)까지 맞아야 세션을 연다.
/// 비밀번호가 맞고 `otp`가 없으면 401 `otp_required`(실패로 세지 않음), 틀리면 401 `invalid_otp`
/// (비밀번호 실패와 같이 세어 IP·계정 제한에 걸린다).
pub async fn login(
    state: &AppState,
    login_id: &str,
    password: &str,
    otp_code: Option<&str>,
    meta: &ClientMeta,
) -> Result<IssuedTokens, AppError> {
    let login_id = normalize_login_id(login_id);
    if is_throttled(&state.db, &login_id, meta).await? {
        record_event(&state.db, None, &login_id, LoginEvent::LoginThrottled, meta).await?;
        return Err(AppError::TooManyAttempts);
    }

    let user = sqlx::query_as::<_, AdminUserRow>("SELECT * FROM admin_users WHERE login_id = $1")
        .bind(&login_id)
        .fetch_optional(&state.db)
        .await?;

    let Some(user) = user else {
        // 없는 아이디도 해시 검증 시간을 들여 응답 시간으로 계정 존재 여부가 드러나지 않게 한다.
        verify_password(password, dummy_password_hash());
        record_event(&state.db, None, &login_id, LoginEvent::LoginFailure, meta).await?;
        return Err(AppError::Unauthorized);
    };

    let now = Utc::now();
    if user.locked_until.is_some_and(|until| until > now) {
        record_event(
            &state.db,
            Some(user.id),
            &login_id,
            LoginEvent::LoginLocked,
            meta,
        )
        .await?;
        return Err(AppError::AccountLocked);
    }

    if !verify_password(password, &user.password_hash) {
        record_event(
            &state.db,
            Some(user.id),
            &login_id,
            LoginEvent::LoginFailure,
            meta,
        )
        .await?;
        if lock_if_too_many_failures(&state.db, user.id, &login_id).await? {
            record_event(
                &state.db,
                Some(user.id),
                &login_id,
                LoginEvent::LoginLocked,
                meta,
            )
            .await?;
            return Err(AppError::AccountLocked);
        }
        return Err(AppError::Unauthorized);
    }

    if user.status != "active" {
        record_event(
            &state.db,
            Some(user.id),
            &login_id,
            LoginEvent::LoginFailure,
            meta,
        )
        .await?;
        return Err(AppError::Unauthorized);
    }

    if user.otp_enabled_at.is_some() {
        let Some(code) = otp_code.map(str::trim).filter(|code| !code.is_empty()) else {
            return Err(AppError::OtpRequired);
        };
        let key = &state.settings.admin.otp_encryption_key;
        match otp::consume_code(&state.db, key, &user, code, now).await? {
            Some(CodeMatch::Totp) => {}
            Some(CodeMatch::RecoveryCode) => {
                record_event(
                    &state.db,
                    Some(user.id),
                    &login_id,
                    LoginEvent::OtpRecoveryCodeUsed,
                    meta,
                )
                .await?;
            }
            None => {
                record_event(
                    &state.db,
                    Some(user.id),
                    &login_id,
                    LoginEvent::LoginFailure,
                    meta,
                )
                .await?;
                if lock_if_too_many_failures(&state.db, user.id, &login_id).await? {
                    record_event(
                        &state.db,
                        Some(user.id),
                        &login_id,
                        LoginEvent::LoginLocked,
                        meta,
                    )
                    .await?;
                    return Err(AppError::AccountLocked);
                }
                return Err(AppError::InvalidOtp);
            }
        }
    }

    start_session(state, &user, &login_id, meta, now).await
}

/// 개발 전용(디버그 빌드 + `ADMIN_DEV_TOKEN`): 비밀번호 없이 활성 계정의 세션을 연다.
/// 호출 측(routes::admin_auth::dev_login)이 토큰을 확인한다.
pub async fn dev_login(
    state: &AppState,
    login_id: &str,
    meta: &ClientMeta,
) -> Result<IssuedTokens, AppError> {
    let login_id = normalize_login_id(login_id);
    let user = sqlx::query_as::<_, AdminUserRow>(
        "SELECT * FROM admin_users WHERE login_id = $1 AND status = 'active'",
    )
    .bind(&login_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(AppError::NotFound)?;
    start_session(state, &user, &login_id, meta, Utc::now()).await
}

async fn start_session(
    state: &AppState,
    user: &AdminUserRow,
    login_id: &str,
    meta: &ClientMeta,
    now: DateTime<Utc>,
) -> Result<IssuedTokens, AppError> {
    let role = parse_role(&user.role)?;
    let settings = &state.settings.admin;
    let mut tx = state.db.begin().await?;

    sqlx::query(
        "UPDATE admin_users
         SET locked_until = NULL, failures_reset_at = $2, last_login_at = $2
         WHERE id = $1",
    )
    .bind(user.id)
    .bind(now)
    .execute(&mut *tx)
    .await?;

    prune_sessions(&mut tx, user.id).await?;
    let (session_id, refresh_token, refresh_expires_at) =
        create_session(&mut tx, user.id, settings, meta, now).await?;
    record_event(
        &mut *tx,
        Some(user.id),
        login_id,
        LoginEvent::LoginSuccess,
        meta,
    )
    .await?;
    tx.commit().await?;

    let (access_token, access_token_expires_at) = encode_access_token(
        &settings.jwt_secret,
        settings.access_token_ttl,
        now,
        user.id,
        session_id,
        role,
        user.must_change_password,
        user.otp_setup_required(settings.owner_otp_required),
    )?;

    Ok(IssuedTokens {
        access_token,
        access_token_expires_at,
        refresh_token: Some(refresh_token),
        refresh_token_expires_at: refresh_expires_at,
        must_change_password: user.must_change_password,
        otp_setup_required: user.otp_setup_required(settings.owner_otp_required),
    })
}

pub async fn refresh(
    state: &AppState,
    refresh_token: &str,
    meta: &ClientMeta,
) -> Result<IssuedTokens, AppError> {
    let token_hash = hash_refresh_token(refresh_token.trim());
    let settings = &state.settings.admin;
    let now = Utc::now();
    let mut tx = state.db.begin().await?;

    // 1) 현재 RT: 회전한다. FOR UPDATE로 같은 RT의 동시 요청을 직렬화하면, 뒤 요청은
    //    갱신된 행과 더 이상 맞지 않아 2)의 grace 경로로 간다.
    let current = sqlx::query_as::<_, AdminSessionRow>(
        "SELECT * FROM admin_sessions WHERE token_hash = $1 FOR UPDATE",
    )
    .bind(&token_hash)
    .fetch_optional(&mut *tx)
    .await?;

    if let Some(session) = current {
        if !session.is_usable(now) {
            return Err(AppError::Unauthorized);
        }
        let user = load_active_user(&mut *tx, session.admin_user_id).await?;
        let role = parse_role(&user.role)?;

        // grace 안에 이미 한 번 회전했다면 또 회전하지 않는다. 연달아 회전하면 그 사이에
        // 출발한 요청이 두 단계 전 RT를 들고 와 prev와도 안 맞아 401을 받는다.
        if within_grace(session.rotated_at, now) {
            // 새 RT가 브라우저에 도착했다는 표시. 이후 직전 RT는 응답 유실 복구 대상이 아니다.
            sqlx::query("UPDATE admin_sessions SET last_used_at = $2 WHERE id = $1")
                .bind(session.id)
                .bind(now)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            return issue(
                settings,
                now,
                &user,
                role,
                session.id,
                None,
                session.idle_expires_at,
            );
        }

        let new_token = generate_refresh_token();
        let idle_expires_at = (now + settings.refresh_idle_ttl).min(session.absolute_expires_at);
        sqlx::query(
            "UPDATE admin_sessions
             SET prev_token_hash = token_hash, token_hash = $2, rotated_at = $3,
                 last_used_at = $3, idle_expires_at = $4
             WHERE id = $1",
        )
        .bind(session.id)
        .bind(hash_refresh_token(&new_token))
        .bind(now)
        .bind(idle_expires_at)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        return issue(
            settings,
            now,
            &user,
            role,
            session.id,
            Some(new_token),
            idle_expires_at,
        );
    }

    // 2) 직전 RT
    //    - grace 안: 동시 요청 → AT만 재발급(RT는 먼저 성공한 응답의 것을 쓴다).
    //    - grace 밖이지만 회전으로 준 새 RT가 한 번도 안 쓰였다: 회전 응답이 브라우저에 닿지
    //      못한 것(요청 취소 등) → 다시 회전한다. 못 받은 RT는 abandoned로 남겨, 나중에 나타나면
    //      (그 RT를 받은 쪽이 따로 있었다 = 탈취) 세션을 폐기한다. 시간 제한을 두지 않는 건
    //      응답 유실 뒤 사용자가 한참 쉬었다 돌아와도 끊기지 않게 하려는 것이다.
    //    - 그 밖: 이미 회전된 RT의 재사용 → 탈취로 보고 세션을 폐기한다.
    let previous = sqlx::query_as::<_, AdminSessionRow>(
        "SELECT * FROM admin_sessions WHERE prev_token_hash = $1 FOR UPDATE",
    )
    .bind(&token_hash)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(session) = previous else {
        // 3) 응답 유실 복구로 버려진 RT가 나타났다 → 그 RT를 받은 쪽이 따로 있었다는 뜻이라 탈취로 본다.
        let abandoned = sqlx::query_as::<_, AdminSessionRow>(
            "SELECT * FROM admin_sessions WHERE abandoned_token_hash = $1 FOR UPDATE",
        )
        .bind(&token_hash)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(session) = abandoned
            && session.revoked_at.is_none()
        {
            revoke_for_reuse(tx, &session, now, meta).await?;
        }
        return Err(AppError::Unauthorized);
    };
    if !session.is_usable(now) {
        return Err(AppError::Unauthorized);
    }

    if within_grace(session.rotated_at, now) {
        let user = load_active_user(&mut *tx, session.admin_user_id).await?;
        let role = parse_role(&user.role)?;
        tx.commit().await?;
        return issue(
            settings,
            now,
            &user,
            role,
            session.id,
            None,
            session.idle_expires_at,
        );
    }

    if is_lost_rotation(&session) {
        let user = load_active_user(&mut *tx, session.admin_user_id).await?;
        let role = parse_role(&user.role)?;
        let new_token = generate_refresh_token();
        let idle_expires_at = (now + settings.refresh_idle_ttl).min(session.absolute_expires_at);
        // prev_token_hash는 그대로 둔다: 같은 브라우저가 옛 RT로 동시에 보낸 다른 요청은 grace로 받는다.
        sqlx::query(
            "UPDATE admin_sessions
             SET abandoned_token_hash = token_hash, token_hash = $2, rotated_at = $3,
                 last_used_at = $3, recovered_at = $3, idle_expires_at = $4
             WHERE id = $1",
        )
        .bind(session.id)
        .bind(hash_refresh_token(&new_token))
        .bind(now)
        .bind(idle_expires_at)
        .execute(&mut *tx)
        .await?;
        record_event(
            &mut *tx,
            Some(user.id),
            &user.login_id,
            LoginEvent::RefreshRecovered,
            meta,
        )
        .await?;
        tx.commit().await?;
        tracing::info!(session_id = %session.id, "admin refresh recovered from a lost rotation");

        return issue(
            settings,
            now,
            &user,
            role,
            session.id,
            Some(new_token),
            idle_expires_at,
        );
    }

    revoke_for_reuse(tx, &session, now, meta).await?;
    Err(AppError::Unauthorized)
}

async fn revoke_for_reuse(
    mut tx: sqlx::Transaction<'_, Postgres>,
    session: &AdminSessionRow,
    now: DateTime<Utc>,
    meta: &ClientMeta,
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE admin_sessions
         SET revoked_at = $2, revoked_reason = 'refresh_token_reused'
         WHERE id = $1",
    )
    .bind(session.id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    let login_id: String = sqlx::query_scalar("SELECT login_id FROM admin_users WHERE id = $1")
        .bind(session.admin_user_id)
        .fetch_one(&mut *tx)
        .await?;
    record_event(
        &mut *tx,
        Some(session.admin_user_id),
        &login_id,
        LoginEvent::RefreshReuseDetected,
        meta,
    )
    .await?;
    tx.commit().await?;
    tracing::warn!(session_id = %session.id, "admin refresh token reuse detected; session revoked");
    Ok(())
}

/// RT로 세션을 폐기한다. 이미 없거나 폐기된 RT여도 성공으로 본다(멱등).
pub async fn logout(
    state: &AppState,
    refresh_token: &str,
    meta: &ClientMeta,
) -> Result<(), AppError> {
    let token_hash = hash_refresh_token(refresh_token.trim());
    let revoked: Option<(Uuid, String)> = sqlx::query_as(
        "WITH revoked AS (
             UPDATE admin_sessions
             SET revoked_at = now(), revoked_reason = 'logout'
             WHERE (token_hash = $1 OR prev_token_hash = $1) AND revoked_at IS NULL
             RETURNING admin_user_id
         )
         SELECT u.id, u.login_id FROM revoked r JOIN admin_users u ON u.id = r.admin_user_id",
    )
    .bind(&token_hash)
    .fetch_optional(&state.db)
    .await?;

    if let Some((user_id, login_id)) = revoked {
        record_event(
            &state.db,
            Some(user_id),
            &login_id,
            LoginEvent::Logout,
            meta,
        )
        .await?;
    }

    Ok(())
}

/// 현재 세션까지 확인하므로, 로그아웃·폐기된 세션의 AT로는 조회되지 않는다.
pub async fn me(state: &AppState, session: &AdminSession) -> Result<AdminMeResponse, AppError> {
    let user = load_active_user(&state.db, session.admin_id).await?;
    let session_started_at: DateTime<Utc> = sqlx::query_scalar(
        "SELECT created_at FROM admin_sessions
         WHERE id = $1 AND admin_user_id = $2 AND revoked_at IS NULL",
    )
    .bind(session.session_id)
    .bind(session.admin_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(AppError::Unauthorized)?;

    let otp_setup_required = user.otp_setup_required(state.settings.admin.owner_otp_required);
    Ok(AdminMeResponse {
        id: user.id,
        login_id: user.login_id,
        name: user.name,
        email: user.email,
        role: parse_role(&user.role)?,
        must_change_password: user.must_change_password,
        otp_enabled: user.otp_enabled_at.is_some(),
        otp_setup_required,
        session_started_at,
        last_login_at: user.last_login_at,
    })
}

/// 본인 비밀번호 변경. 현재 세션은 유지하고 다른 세션은 모두 폐기한다.
/// 변경 후 클라이언트가 refresh하면 `mcp`가 풀린 AT를 받는다.
pub async fn change_password(
    state: &AppState,
    session: &AdminSession,
    current_password: &str,
    new_password: &str,
    meta: &ClientMeta,
) -> Result<(), AppError> {
    let user = load_active_user(&state.db, session.admin_id).await?;

    if !verify_password(current_password, &user.password_hash) {
        return Err(AppError::Validation("current password is incorrect".into()));
    }
    validate_password(new_password)?;
    if new_password == current_password {
        return Err(AppError::Validation(
            "new password must differ from current password".into(),
        ));
    }

    let password_hash = hash_password(new_password)?;
    let mut tx = state.db.begin().await?;

    sqlx::query(
        "UPDATE admin_users
         SET password_hash = $2, must_change_password = false,
             password_changed_at = now(), updated_at = now()
         WHERE id = $1",
    )
    .bind(user.id)
    .bind(password_hash)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE admin_sessions
         SET revoked_at = now(), revoked_reason = 'password_changed'
         WHERE admin_user_id = $1 AND id <> $2 AND revoked_at IS NULL",
    )
    .bind(user.id)
    .bind(session.session_id)
    .execute(&mut *tx)
    .await?;

    record_event(
        &mut *tx,
        Some(user.id),
        &user.login_id,
        LoginEvent::PasswordChanged,
        meta,
    )
    .await?;
    tx.commit().await?;

    Ok(())
}

/// OTP 등록 시작: 새 비밀값을 만들어 "등록 중"으로 저장하고 QR·직접 입력용 값을 돌려준다.
/// 이미 등록돼 있으면 409(먼저 해제). 다시 부르면 이전 등록 중 값은 버려진다.
pub async fn begin_otp_setup(
    state: &AppState,
    session: &AdminSession,
) -> Result<AdminOtpSetupResponse, AppError> {
    let user = load_active_user(&state.db, session.admin_id).await?;
    if user.must_change_password {
        return Err(AppError::PasswordChangeRequired);
    }
    if user.otp_enabled_at.is_some() {
        return Err(AppError::Conflict(
            "two-factor authentication is already enabled; disable it first".into(),
        ));
    }

    let secret = otp::generate_secret();
    let encrypted =
        otp::encrypt_secret(&state.settings.admin.otp_encryption_key, user.id, &secret)?;
    sqlx::query(
        "UPDATE admin_users SET otp_pending_secret = $2, otp_pending_created_at = now()
         WHERE id = $1",
    )
    .bind(user.id)
    .bind(encrypted)
    .execute(&state.db)
    .await?;

    let otpauth_uri = otp::otpauth_uri(&user.login_id, &secret);
    Ok(AdminOtpSetupResponse {
        secret: otp::base32(&secret),
        qr_svg: otp::qr_svg(&otpauth_uri)?,
        otpauth_uri,
        expires_in_minutes: otp::PENDING_SETUP_MINUTES,
    })
}

/// 등록 확인: 인증 앱의 첫 코드가 맞으면 켜고 복구 코드를 새로 발급한다(이 응답에서만 볼 수 있음).
/// 다른 세션은 OTP 없이 열린 것이라 모두 폐기한다. 클라이언트는 refresh로 `osr`이 풀린 AT를 받는다.
pub async fn enable_otp(
    state: &AppState,
    session: &AdminSession,
    code: &str,
    meta: &ClientMeta,
) -> Result<AdminOtpEnabledResponse, AppError> {
    let user = load_active_user(&state.db, session.admin_id).await?;
    if user.otp_enabled_at.is_some() {
        return Err(AppError::Conflict(
            "two-factor authentication is already enabled".into(),
        ));
    }
    let now = Utc::now();
    let pending = user
        .otp_pending_secret
        .as_deref()
        .filter(|_| otp::pending_setup_is_fresh(user.otp_pending_created_at, now))
        .ok_or_else(|| AppError::Validation("otp setup expired; start the setup again".into()))?;
    let secret = otp::decrypt_secret(&state.settings.admin.otp_encryption_key, user.id, pending)
        .ok_or_else(|| AppError::Validation("otp setup expired; start the setup again".into()))?;
    let step = otp::matching_step(&secret, code, now)
        .ok_or_else(|| AppError::Validation("one-time code is incorrect".into()))?;

    let recovery_codes = otp::generate_recovery_codes();
    let mut tx = state.db.begin().await?;
    let enabled = sqlx::query(
        "UPDATE admin_users
         SET otp_secret = otp_pending_secret, otp_enabled_at = $2, otp_last_step = $3,
             otp_pending_secret = NULL, otp_pending_created_at = NULL, updated_at = $2
         WHERE id = $1 AND otp_enabled_at IS NULL AND otp_pending_secret = $4",
    )
    .bind(user.id)
    .bind(now)
    .bind(step)
    .bind(pending)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if enabled == 0 {
        // 그사이 다른 탭에서 등록을 다시 시작했거나 끝냈다.
        return Err(AppError::Conflict(
            "otp setup changed in another session; start the setup again".into(),
        ));
    }
    sqlx::query("DELETE FROM admin_otp_recovery_codes WHERE admin_user_id = $1")
        .bind(user.id)
        .execute(&mut *tx)
        .await?;
    for code in &recovery_codes {
        sqlx::query(
            "INSERT INTO admin_otp_recovery_codes (admin_user_id, code_hash) VALUES ($1, $2)",
        )
        .bind(user.id)
        .bind(otp::hash_recovery_code(code))
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "UPDATE admin_sessions
         SET revoked_at = now(), revoked_reason = 'otp_enabled'
         WHERE admin_user_id = $1 AND id <> $2 AND revoked_at IS NULL",
    )
    .bind(user.id)
    .bind(session.session_id)
    .execute(&mut *tx)
    .await?;
    record_event(
        &mut *tx,
        Some(user.id),
        &user.login_id,
        LoginEvent::OtpEnabled,
        meta,
    )
    .await?;
    tx.commit().await?;

    Ok(AdminOtpEnabledResponse { recovery_codes })
}

/// 본인 OTP 해제(휴대폰 교체 등). 현재 비밀번호와 OTP(또는 복구 코드)가 모두 맞아야 한다.
/// 틀리면 로그인 실패와 같이 세어 IP·계정 제한을 건다. owner는 해제 직후 다시 등록해야 한다.
pub async fn disable_otp(
    state: &AppState,
    session: &AdminSession,
    current_password: &str,
    code: &str,
    meta: &ClientMeta,
) -> Result<(), AppError> {
    let user = load_active_user(&state.db, session.admin_id).await?;
    if user.otp_enabled_at.is_none() {
        return Ok(());
    }
    if is_throttled(&state.db, &user.login_id, meta).await? {
        record_event(
            &state.db,
            Some(user.id),
            &user.login_id,
            LoginEvent::LoginThrottled,
            meta,
        )
        .await?;
        return Err(AppError::TooManyAttempts);
    }

    let now = Utc::now();
    let password_ok = verify_password(current_password, &user.password_hash);
    let code_ok = password_ok
        && otp::consume_code(
            &state.db,
            &state.settings.admin.otp_encryption_key,
            &user,
            code.trim(),
            now,
        )
        .await?
        .is_some();
    if !code_ok {
        record_event(
            &state.db,
            Some(user.id),
            &user.login_id,
            LoginEvent::LoginFailure,
            meta,
        )
        .await?;
        return Err(AppError::Validation(if password_ok {
            "one-time code is incorrect".into()
        } else {
            "current password is incorrect".into()
        }));
    }

    let mut tx = state.db.begin().await?;
    otp::clear_otp(&mut tx, user.id).await?;
    record_event(
        &mut *tx,
        Some(user.id),
        &user.login_id,
        LoginEvent::OtpDisabled,
        meta,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

fn issue(
    settings: &AdminAuthSettings,
    now: DateTime<Utc>,
    user: &AdminUserRow,
    role: AdminRole,
    session_id: Uuid,
    refresh_token: Option<String>,
    refresh_token_expires_at: DateTime<Utc>,
) -> Result<IssuedTokens, AppError> {
    let (access_token, access_token_expires_at) = encode_access_token(
        &settings.jwt_secret,
        settings.access_token_ttl,
        now,
        user.id,
        session_id,
        role,
        user.must_change_password,
        user.otp_setup_required(settings.owner_otp_required),
    )?;

    Ok(IssuedTokens {
        access_token,
        access_token_expires_at,
        refresh_token,
        refresh_token_expires_at,
        must_change_password: user.must_change_password,
        otp_setup_required: user.otp_setup_required(settings.owner_otp_required),
    })
}

/// 실패 횟수를 올리고, 한도에 닿으면 잠근 뒤 횟수를 0으로 되돌린다.
/// 반환값: 이번 실패로 잠겼는지.
/// 이 IP에서 이 계정(또는 이 IP 전체)의 최근 실패가 한도를 넘었는지. 비밀번호 검증 전에 본다.
/// 계정 실패는 마지막 로그인 성공·잠금 해제 이후 것만 센다(오타 몇 번 뒤 로그인한 사람이 다음에
/// 바로 막히지 않게). 없는 아이디도 기록·집계돼 아이디 존재 여부와 무관하게 동작한다.
async fn is_throttled(
    executor: impl Executor<'_, Database = Postgres>,
    login_id: &str,
    meta: &ClientMeta,
) -> Result<bool, AppError> {
    let (same_account, same_ip): (i64, i64) = sqlx::query_as(
        "SELECT
             count(*) FILTER (
                 WHERE e.login_id = $1
                   AND e.created_at > COALESCE(
                       (SELECT failures_reset_at FROM admin_users WHERE login_id = $1),
                       '-infinity')
             ),
             count(*)
         FROM admin_login_events e
         WHERE e.event = 'login_failure'
           AND e.ip IS NOT DISTINCT FROM $2
           AND e.created_at > now() - make_interval(mins => $3)",
    )
    .bind(event_login_id(login_id))
    .bind(&meta.ip)
    .bind(IP_THROTTLE_WINDOW_MINUTES)
    .fetch_one(executor)
    .await?;

    Ok(same_account >= MAX_FAILURES_PER_IP_AND_ACCOUNT || same_ip >= MAX_FAILURES_PER_IP)
}

/// 모든 IP를 합친 최근 실패가 한도에 닿으면 계정을 잠그고 true. 방금 실패는 이미 기록돼 있다.
async fn lock_if_too_many_failures(
    executor: impl Executor<'_, Database = Postgres>,
    user_id: Uuid,
    login_id: &str,
) -> Result<bool, AppError> {
    let locked: Option<bool> = sqlx::query_scalar(
        "UPDATE admin_users u
         SET locked_until = now() + make_interval(mins => $4)
         WHERE u.id = $1
           AND (SELECT count(*) FROM admin_login_events e
                WHERE e.event = 'login_failure' AND e.login_id = $2
                  AND e.created_at > GREATEST(now() - make_interval(mins => $3),
                                              COALESCE(u.failures_reset_at, '-infinity'))) >= $5
         RETURNING true",
    )
    .bind(user_id)
    .bind(event_login_id(login_id))
    .bind(ACCOUNT_FAILURE_WINDOW_MINUTES)
    .bind(LOCK_DURATION_MINUTES)
    .bind(MAX_FAILURES_PER_ACCOUNT)
    .fetch_optional(executor)
    .await?;

    Ok(locked.unwrap_or(false))
}

/// 접속기록의 login_id는 64자까지만 저장한다. 집계도 같은 값으로 센다.
fn event_login_id(login_id: &str) -> String {
    login_id.chars().take(64).collect()
}

async fn prune_sessions(tx: &mut Transaction<'_, Postgres>, user_id: Uuid) -> Result<(), AppError> {
    sqlx::query(
        "DELETE FROM admin_sessions
         WHERE admin_user_id = $1
           AND LEAST(COALESCE(revoked_at, 'infinity'), idle_expires_at, absolute_expires_at)
               < now() - make_interval(days => $2)",
    )
    .bind(user_id)
    .bind(STALE_SESSION_RETENTION_DAYS)
    .execute(&mut **tx)
    .await?;

    // 새 세션 1개가 들어갈 자리를 남기고 나머지 활성 세션 중 오래된 것을 폐기한다.
    sqlx::query(
        "UPDATE admin_sessions
         SET revoked_at = now(), revoked_reason = 'session_limit'
         WHERE id IN (
             SELECT id FROM admin_sessions
             WHERE admin_user_id = $1 AND revoked_at IS NULL
               AND idle_expires_at > now() AND absolute_expires_at > now()
             ORDER BY last_used_at DESC
             OFFSET $2
         )",
    )
    .bind(user_id)
    .bind(MAX_ACTIVE_SESSIONS - 1)
    .execute(&mut **tx)
    .await?;

    Ok(())
}

async fn create_session(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    settings: &AdminAuthSettings,
    meta: &ClientMeta,
    now: DateTime<Utc>,
) -> Result<(Uuid, String, DateTime<Utc>), AppError> {
    let refresh_token = generate_refresh_token();
    let absolute_expires_at = now + settings.refresh_absolute_ttl;
    let idle_expires_at = (now + settings.refresh_idle_ttl).min(absolute_expires_at);

    let session_id: Uuid = sqlx::query_scalar(
        "INSERT INTO admin_sessions
             (admin_user_id, token_hash, created_at, last_used_at,
              idle_expires_at, absolute_expires_at, ip, user_agent)
         VALUES ($1, $2, $3, $3, $4, $5, $6, $7)
         RETURNING id",
    )
    .bind(user_id)
    .bind(hash_refresh_token(&refresh_token))
    .bind(now)
    .bind(idle_expires_at)
    .bind(absolute_expires_at)
    .bind(&meta.ip)
    .bind(&meta.user_agent)
    .fetch_one(&mut **tx)
    .await?;

    Ok((session_id, refresh_token, idle_expires_at))
}

async fn load_active_user(
    executor: impl Executor<'_, Database = Postgres>,
    user_id: Uuid,
) -> Result<AdminUserRow, AppError> {
    sqlx::query_as::<_, AdminUserRow>(
        "SELECT * FROM admin_users WHERE id = $1 AND status = 'active'",
    )
    .bind(user_id)
    .fetch_optional(executor)
    .await?
    .ok_or(AppError::Unauthorized)
}

async fn record_event(
    executor: impl Executor<'_, Database = Postgres>,
    user_id: Option<Uuid>,
    login_id: &str,
    event: LoginEvent,
    meta: &ClientMeta,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO admin_login_events (admin_user_id, login_id, event, ip, user_agent)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(user_id)
    .bind(event_login_id(login_id))
    .bind(event.as_str())
    .bind(&meta.ip)
    .bind(&meta.user_agent)
    .execute(executor)
    .await?;

    Ok(())
}

/// 회전으로 준 새 RT가 한 번도 쓰이지 않았고(회전할 때 last_used_at = rotated_at으로 맞추고,
/// 새 RT가 쓰이면 last_used_at이 뒤로 간다), 직전 회전이 복구 회전이 아니다.
fn is_lost_rotation(session: &AdminSessionRow) -> bool {
    session.rotated_at.is_some_and(|rotated_at| {
        session.last_used_at <= rotated_at && session.recovered_at != Some(rotated_at)
    })
}

fn within_grace(rotated_at: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    rotated_at
        .is_some_and(|rotated_at| now - rotated_at <= Duration::seconds(REFRESH_GRACE_SECONDS))
}

fn parse_role(role: &str) -> Result<AdminRole, AppError> {
    AdminRole::parse(role).ok_or(AppError::Internal)
}

fn dummy_password_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| hash_password("dummy-password-for-timing").unwrap_or_default())
}
