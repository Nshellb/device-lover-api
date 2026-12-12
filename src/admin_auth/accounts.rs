//! 관리자 계정 관리(owner 전용). 목록·생성·수정·비밀번호 초기화·잠금 해제.
use argon2::password_hash::rand_core::{OsRng, RngCore};
use chrono::{DateTime, Utc};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use serde_json::json;

use super::audit::{self, AuditAction, AuditActor};
use super::otp;
use super::{AdminRole, normalize_login_id, validate_login_id, validate_password};
use crate::auth::hash_password;
use crate::dto::{
    AdminAccountResponse, AdminAccountStatus, CreateAdminAccountRequest, UpdateAdminAccountRequest,
};
use crate::error::AppError;
use crate::state::AppState;

const NAME_MAX_CHARS: usize = 50;
const EMAIL_MAX_CHARS: usize = 254;
const TEMPORARY_PASSWORD_CHARS: usize = 12;
/// 임시 비밀번호 문자 집합. 눈으로 옮겨 적을 때 헷갈리는 0/O, 1/l/I는 뺐다.
const TEMPORARY_PASSWORD_ALPHABET: &[u8] =
    b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz23456789";

#[derive(sqlx::FromRow)]
struct AdminAccountRow {
    id: Uuid,
    login_id: String,
    name: String,
    email: Option<String>,
    role: String,
    status: String,
    must_change_password: bool,
    locked_until: Option<DateTime<Utc>>,
    last_login_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    created_by_login_id: Option<String>,
    disabled_at: Option<DateTime<Utc>>,
    disabled_by_login_id: Option<String>,
    otp_enabled: bool,
}

const ACCOUNT_SELECT: &str = "
    SELECT a.id, a.login_id, a.name, a.email, a.role, a.status, a.must_change_password,
           a.locked_until, a.last_login_at, a.created_at, c.login_id AS created_by_login_id,
           a.disabled_at, d.login_id AS disabled_by_login_id,
           a.otp_enabled_at IS NOT NULL AS otp_enabled
    FROM admin_users a
    LEFT JOIN admin_users c ON c.id = a.created_by
    LEFT JOIN admin_users d ON d.id = a.disabled_by";

impl AdminAccountRow {
    fn into_response(self, now: DateTime<Utc>) -> Result<AdminAccountResponse, AppError> {
        Ok(AdminAccountResponse {
            id: self.id,
            login_id: self.login_id,
            name: self.name,
            email: self.email,
            role: AdminRole::parse(&self.role).ok_or(AppError::Internal)?,
            status: AdminAccountStatus::parse(&self.status).ok_or(AppError::Internal)?,
            must_change_password: self.must_change_password,
            // 지난 잠금은 의미가 없으니 현재 잠겨 있을 때만 내려준다.
            locked_until: self.locked_until.filter(|until| *until > now),
            last_login_at: self.last_login_at,
            created_at: self.created_at,
            created_by_login_id: self.created_by_login_id,
            disabled_at: self.disabled_at,
            disabled_by_login_id: self.disabled_by_login_id,
            otp_enabled: self.otp_enabled,
        })
    }
}

pub async fn list_accounts(state: &AppState) -> Result<Vec<AdminAccountResponse>, AppError> {
    let now = Utc::now();
    sqlx::query_as::<_, AdminAccountRow>(&format!(
        "{ACCOUNT_SELECT} ORDER BY a.status = 'active' DESC, a.created_at, a.login_id"
    ))
    .fetch_all(&state.db)
    .await?
    .into_iter()
    .map(|row| row.into_response(now))
    .collect()
}

pub async fn get_account(state: &AppState, id: Uuid) -> Result<AdminAccountResponse, AppError> {
    sqlx::query_as::<_, AdminAccountRow>(&format!("{ACCOUNT_SELECT} WHERE a.id = $1"))
        .bind(id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(AppError::NotFound)?
        .into_response(Utc::now())
}

/// 계정을 만들고 (계정, 임시 비밀번호)를 돌려준다. 임시 비밀번호는 저장하지 않으므로
/// 이 응답에서 한 번만 볼 수 있다. 새 계정은 첫 로그인 때 비밀번호 변경이 강제된다.
pub async fn create_account(
    state: &AppState,
    actor: &AuditActor,
    request: &CreateAdminAccountRequest,
) -> Result<(AdminAccountResponse, String), AppError> {
    let login_id = normalize_login_id(&request.login_id);
    validate_login_id(&login_id)?;
    let name = validate_name(&request.name)?;
    let email = validate_email(request.email.as_deref())?;

    let temporary_password = generate_temporary_password();
    let password_hash = hash_password(&temporary_password)?;

    let mut tx = state.db.begin().await?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO admin_users
             (login_id, name, email, password_hash, role, must_change_password, created_by)
         VALUES ($1, $2, $3, $4, $5, true, $6)
         RETURNING id",
    )
    .bind(&login_id)
    .bind(name)
    .bind(email)
    .bind(password_hash)
    .bind(request.role.as_str())
    .bind(actor.admin_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| match &error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            AppError::Conflict("loginId already exists".into())
        }
        _ => AppError::Database(error),
    })?;
    audit::record(
        &mut *tx,
        actor,
        AuditAction::AccountCreated,
        id,
        json!({ "name": name, "email": email, "role": request.role }),
    )
    .await?;
    tx.commit().await?;

    Ok((get_account(state, id).await?, temporary_password))
}

/// 이름·이메일·권한 수정. 권한이 바뀌면 대상 계정의 세션을 모두 폐기한다(새 권한으로 다시 로그인).
/// - 본인 권한은 바꿀 수 없다(실수로 owner를 잃는 것 방지).
/// - 활성 owner가 한 명도 남지 않게 되는 강등은 막는다.
pub async fn update_account(
    state: &AppState,
    actor: &AuditActor,
    target_id: Uuid,
    request: &UpdateAdminAccountRequest,
) -> Result<AdminAccountResponse, AppError> {
    let name = request.name.as_deref().map(validate_name).transpose()?;
    // email: 생략하면 그대로, 빈 문자열이면 지운다.
    let email = request
        .email
        .as_deref()
        .map(|email| validate_email(Some(email)))
        .transpose()?;

    let mut tx = state.db.begin().await?;
    if request.role.is_some() {
        lock_owner_guard(&mut tx).await?;
    }
    let (current_name, current_email, current_role): (String, Option<String>, String) =
        sqlx::query_as("SELECT name, email, role FROM admin_users WHERE id = $1 FOR UPDATE")
            .bind(target_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(AppError::NotFound)?;
    let current_role = AdminRole::parse(&current_role).ok_or(AppError::Internal)?;
    let role_changed = request.role.is_some_and(|role| role != current_role);

    if role_changed {
        if actor.admin_id == Some(target_id) {
            return Err(AppError::Validation("cannot change your own role".into()));
        }
        if current_role == AdminRole::Owner {
            ensure_another_active_owner(&mut tx, target_id).await?;
        }
    }

    sqlx::query(
        "UPDATE admin_users
         SET name = COALESCE($2, name),
             email = CASE WHEN $3 THEN $4 ELSE email END,
             role = COALESCE($5, role),
             updated_at = now()
         WHERE id = $1",
    )
    .bind(target_id)
    .bind(name)
    .bind(email.is_some())
    .bind(email.flatten())
    .bind(request.role.map(AdminRole::as_str))
    .execute(&mut *tx)
    .await?;

    if role_changed {
        revoke_all_sessions(&mut tx, target_id, "role_changed").await?;
    }

    let mut changes = serde_json::Map::new();
    if let Some(name) = name.filter(|name| *name != current_name) {
        changes.insert("name".into(), json!({ "from": current_name, "to": name }));
    }
    if let Some(email) = email.filter(|email| *email != current_email.as_deref()) {
        changes.insert(
            "email".into(),
            json!({ "from": current_email, "to": email }),
        );
    }
    if let Some(role) = request.role.filter(|_| role_changed) {
        changes.insert("role".into(), json!({ "from": current_role, "to": role }));
    }
    if !changes.is_empty() {
        audit::record(
            &mut *tx,
            actor,
            AuditAction::AccountUpdated,
            target_id,
            json!({ "changes": changes }),
        )
        .await?;
    }
    tx.commit().await?;

    get_account(state, target_id).await
}

/// 새 임시 비밀번호를 발급하고 잠금도 푼다. 대상의 세션은 모두 폐기되고, 다음 로그인 때
/// 비밀번호 변경이 강제된다. 본인 비밀번호는 /me/password로 바꾼다.
pub async fn reset_password(
    state: &AppState,
    actor: &AuditActor,
    target_id: Uuid,
) -> Result<String, AppError> {
    if actor.admin_id == Some(target_id) {
        return Err(AppError::Validation(
            "use /api/v1/admin/me/password to change your own password".into(),
        ));
    }

    let temporary_password = generate_temporary_password();
    let password_hash = hash_password(&temporary_password)?;
    let mut tx = state.db.begin().await?;

    let updated = sqlx::query(
        "UPDATE admin_users
         SET password_hash = $2, must_change_password = true, password_changed_at = now(),
             locked_until = NULL, failures_reset_at = now(), updated_at = now()
         WHERE id = $1",
    )
    .bind(target_id)
    .bind(password_hash)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if updated == 0 {
        return Err(AppError::NotFound);
    }

    revoke_all_sessions(&mut tx, target_id, "password_reset").await?;
    audit::record(
        &mut *tx,
        actor,
        AuditAction::PasswordReset,
        target_id,
        json!({}),
    )
    .await?;
    tx.commit().await?;

    Ok(temporary_password)
}

/// 로그인 실패 잠금을 푼다. 비밀번호와 세션은 그대로 둔다.
pub async fn unlock_account(
    state: &AppState,
    actor: &AuditActor,
    target_id: Uuid,
) -> Result<AdminAccountResponse, AppError> {
    let mut tx = state.db.begin().await?;
    // 잠겨 있지 않아도 실패 집계는 초기화되므로 기록은 남긴다.
    let was_locked: bool = sqlx::query_scalar(
        "UPDATE admin_users u
         SET locked_until = NULL, failures_reset_at = now()
         FROM (SELECT id, COALESCE(locked_until > now(), false) AS was_locked
               FROM admin_users WHERE id = $1 FOR UPDATE) before
         WHERE u.id = before.id
         RETURNING before.was_locked",
    )
    .bind(target_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AppError::NotFound)?;
    audit::record(
        &mut *tx,
        actor,
        AuditAction::AccountUnlocked,
        target_id,
        json!({ "wasLocked": was_locked }),
    )
    .await?;
    tx.commit().await?;

    get_account(state, target_id).await
}

/// 다른 계정의 OTP를 지운다(휴대폰 분실 등). 대상의 세션은 모두 폐기되고, 다음 로그인은
/// 비밀번호만으로 된다. 대상이 owner면 로그인 직후 다시 등록해야 한다.
/// 본인 OTP는 /api/v1/admin/me/otp/disable로 지운다.
pub async fn reset_otp(
    state: &AppState,
    actor: &AuditActor,
    target_id: Uuid,
) -> Result<AdminAccountResponse, AppError> {
    if actor.admin_id == Some(target_id) {
        return Err(AppError::Validation(
            "use /api/v1/admin/me/otp/disable to remove your own two-factor authentication".into(),
        ));
    }

    let mut tx = state.db.begin().await?;
    let was_enabled: bool = sqlx::query_scalar(
        "SELECT otp_enabled_at IS NOT NULL FROM admin_users WHERE id = $1 FOR UPDATE",
    )
    .bind(target_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AppError::NotFound)?;
    otp::clear_otp(&mut tx, target_id).await?;
    revoke_all_sessions(&mut tx, target_id, "otp_reset").await?;
    audit::record(
        &mut *tx,
        actor,
        AuditAction::OtpReset,
        target_id,
        json!({ "wasEnabled": was_enabled }),
    )
    .await?;
    tx.commit().await?;

    get_account(state, target_id).await
}

/// 계정 비활성화(BO의 "삭제"). 행은 남겨 생성자·접속 기록을 보존하고, 세션은 모두 폐기해
/// 다음 요청부터 막힌다(AdminSession이 매 요청 계정 상태를 확인). 로그인·갱신도 거절된다.
/// - 본인 계정은 비활성화할 수 없다.
/// - 활성 owner가 한 명도 남지 않게 되는 비활성화는 막는다.
/// - 이미 비활성이면 그대로 돌려준다(재시도 안전).
pub async fn disable_account(
    state: &AppState,
    actor: &AuditActor,
    target_id: Uuid,
) -> Result<AdminAccountResponse, AppError> {
    if actor.admin_id == Some(target_id) {
        return Err(AppError::Validation(
            "cannot disable your own account".into(),
        ));
    }

    let mut tx = state.db.begin().await?;
    lock_owner_guard(&mut tx).await?;
    let (role, status): (String, String) =
        sqlx::query_as("SELECT role, status FROM admin_users WHERE id = $1 FOR UPDATE")
            .bind(target_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(AppError::NotFound)?;

    if status == "active" {
        if role == AdminRole::Owner.as_str() {
            ensure_another_active_owner(&mut tx, target_id).await?;
        }
        sqlx::query(
            "UPDATE admin_users
             SET status = 'disabled', disabled_at = now(), disabled_by = $2, updated_at = now()
             WHERE id = $1",
        )
        .bind(target_id)
        .bind(actor.admin_id)
        .execute(&mut *tx)
        .await?;
        revoke_all_sessions(&mut tx, target_id, "disabled").await?;
        audit::record(
            &mut *tx,
            actor,
            AuditAction::AccountDisabled,
            target_id,
            json!({}),
        )
        .await?;
    }
    tx.commit().await?;

    get_account(state, target_id).await
}

/// 비활성 계정을 다시 활성화한다. 비밀번호는 그대로이고 잠금은 푼다. 오래 쉬던 계정이면
/// 비밀번호 초기화를 함께 쓰면 된다. 이미 활성이면 그대로 돌려준다.
pub async fn enable_account(
    state: &AppState,
    actor: &AuditActor,
    target_id: Uuid,
) -> Result<AdminAccountResponse, AppError> {
    let mut tx = state.db.begin().await?;
    let enabled = sqlx::query(
        "UPDATE admin_users
         SET status = 'active', disabled_at = NULL, disabled_by = NULL,
             locked_until = NULL, failures_reset_at = now(), updated_at = now()
         WHERE id = $1 AND status = 'disabled'",
    )
    .bind(target_id)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    if enabled {
        audit::record(
            &mut *tx,
            actor,
            AuditAction::AccountEnabled,
            target_id,
            json!({}),
        )
        .await?;
    }
    tx.commit().await?;
    // 0행이면 없는 계정(404)이거나 이미 활성(현재 상태)이다. 어느 쪽이든 get_account가 맞게 답한다.
    get_account(state, target_id).await
}

pub struct RecoveredAccount {
    pub login_id: String,
    pub role: AdminRole,
    pub temporary_password: String,
}

/// 서버 콘솔용 복구(`device-lover-api admin-recover`). BO에 들어갈 수 있는 오너가 없을 때
/// (유일한 오너가 비밀번호를 잊었거나 잠겼을 때) 쓴다. 계정을 활성화하고 잠금을 풀고 새 임시
/// 비밀번호를 발급하며, 기존 세션은 모두 폐기한다. `make_owner`면 오너로 올린다.
/// DB 접근 권한이 곧 이 권한이므로 별도 인증은 없다.
pub async fn recover_account(
    db: &sqlx::PgPool,
    login_id: &str,
    make_owner: bool,
) -> Result<RecoveredAccount, AppError> {
    let login_id = normalize_login_id(login_id);
    let temporary_password = generate_temporary_password();
    let password_hash = hash_password(&temporary_password)?;
    let mut tx = db.begin().await?;
    lock_owner_guard(&mut tx).await?;

    let row: Option<(Uuid, String, String)> = sqlx::query_as(
        "UPDATE admin_users u
         SET status = 'active', disabled_at = NULL, disabled_by = NULL,
             role = CASE WHEN $3 THEN 'owner' ELSE u.role END,
             password_hash = $2, must_change_password = true, password_changed_at = now(),
             locked_until = NULL, failures_reset_at = now(), updated_at = now()
         FROM (SELECT id, role FROM admin_users WHERE login_id = $1 FOR UPDATE) before
         WHERE u.id = before.id
         RETURNING u.id, u.role, before.role",
    )
    .bind(&login_id)
    .bind(password_hash)
    .bind(make_owner)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((id, role, role_before)) = row else {
        return Err(AppError::NotFound);
    };

    revoke_all_sessions(&mut tx, id, "recovered").await?;
    // 휴대폰을 잃었거나 OTP 암호화 키가 바뀐 경우도 이 명령으로 푼다. owner면 다시 등록하게 된다.
    otp::clear_otp(&mut tx, id).await?;
    sqlx::query(
        "INSERT INTO admin_login_events (admin_user_id, login_id, event, user_agent)
         VALUES ($1, $2, 'account_recovered', 'admin-recover CLI')",
    )
    .bind(id)
    .bind(&login_id)
    .execute(&mut *tx)
    .await?;
    audit::record(
        &mut *tx,
        &AuditActor::console(),
        AuditAction::AccountRecovered,
        id,
        json!({ "madeOwner": make_owner, "roleBefore": role_before }),
    )
    .await?;
    tx.commit().await?;

    Ok(RecoveredAccount {
        login_id,
        role: AdminRole::parse(&role).ok_or(AppError::Internal)?,
        temporary_password,
    })
}

/// 오너 수에 영향을 주는 변경(권한 변경·비활성화)을 한 번에 하나씩 처리하게 하는 트랜잭션 잠금.
/// 행 잠금으로 하면 "대상 행 → 오너 행들" 순서가 요청마다 달라 서로를 동시에 강등·비활성화할 때
/// 교착(deadlock)이 난다. 트랜잭션 첫 문장에서 잡고 커밋·롤백 때 풀린다.
async fn lock_owner_guard(tx: &mut Transaction<'_, Postgres>) -> Result<(), AppError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('admin_users.owner_guard'))")
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// `excluded_id`를 빼고도 활성 owner가 남는지 확인한다. 호출 전에 `lock_owner_guard`를 잡아야
/// 동시 요청이 엇갈려 0명이 되지 않는다(잠금 뒤 문장은 앞선 커밋을 본다).
async fn ensure_another_active_owner(
    tx: &mut Transaction<'_, Postgres>,
    excluded_id: Uuid,
) -> Result<(), AppError> {
    let another: bool = sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM admin_users WHERE role = 'owner' AND status = 'active' AND id <> $1
         )",
    )
    .bind(excluded_id)
    .fetch_one(&mut **tx)
    .await?;

    if !another {
        return Err(AppError::Conflict(
            "at least one active owner must remain".into(),
        ));
    }
    Ok(())
}

async fn revoke_all_sessions(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    reason: &str,
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE admin_sessions SET revoked_at = now(), revoked_reason = $2
         WHERE admin_user_id = $1 AND revoked_at IS NULL",
    )
    .bind(user_id)
    .bind(reason)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub(crate) fn validate_name(name: &str) -> Result<&str, AppError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > NAME_MAX_CHARS {
        return Err(AppError::Validation(format!(
            "name must be 1-{NAME_MAX_CHARS} characters"
        )));
    }
    Ok(name)
}

pub(crate) fn validate_email(email: Option<&str>) -> Result<Option<&str>, AppError> {
    let Some(email) = email.map(str::trim).filter(|email| !email.is_empty()) else {
        return Ok(None);
    };
    let valid = email.chars().count() <= EMAIL_MAX_CHARS
        && !email.chars().any(char::is_whitespace)
        && email
            .split_once('@')
            .is_some_and(|(local, domain)| !local.is_empty() && domain.contains('.'));
    if !valid {
        return Err(AppError::Validation("email is invalid".into()));
    }
    Ok(Some(email))
}

pub(crate) fn generate_temporary_password() -> String {
    loop {
        let password: String = (0..TEMPORARY_PASSWORD_CHARS)
            .map(|_| {
                TEMPORARY_PASSWORD_ALPHABET[random_index(TEMPORARY_PASSWORD_ALPHABET.len())] as char
            })
            .collect();
        // 영문만 또는 숫자만 나오면 정책(2종 조합)에 걸리므로 다시 뽑는다.
        if validate_password(&password).is_ok() {
            return password;
        }
    }
}

/// 0..len 균등 난수(나머지 편향 없이 기각 샘플링).
fn random_index(len: usize) -> usize {
    let len = len as u32;
    let zone = u32::MAX - (u32::MAX % len);
    loop {
        let value = OsRng.next_u32();
        if value < zone {
            return (value % len) as usize;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_passwords_follow_policy_and_alphabet() {
        for _ in 0..200 {
            let password = generate_temporary_password();
            assert_eq!(password.len(), TEMPORARY_PASSWORD_CHARS);
            assert!(validate_password(&password).is_ok());
            assert!(
                password
                    .bytes()
                    .all(|b| TEMPORARY_PASSWORD_ALPHABET.contains(&b))
            );
        }
    }

    #[test]
    fn name_and_email_rules() {
        assert_eq!(validate_name("  홍길동 ").unwrap(), "홍길동");
        assert!(validate_name("   ").is_err());
        assert!(validate_name(&"가".repeat(51)).is_err());
        assert_eq!(validate_email(None).unwrap(), None);
        assert_eq!(validate_email(Some("  ")).unwrap(), None);
        assert_eq!(validate_email(Some(" a@b.co ")).unwrap(), Some("a@b.co"));
        assert!(validate_email(Some("ab.co")).is_err());
        assert!(validate_email(Some("a@localhost")).is_err());
        assert!(validate_email(Some("a b@c.co")).is_err());
    }
}
