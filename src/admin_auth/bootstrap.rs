use sqlx::PgPool;

use super::{normalize_login_id, validate_login_id, validate_password};
use crate::auth::hash_password;
use crate::config::AdminAuthSettings;
use crate::error::AppError;

const BOOTSTRAP_ADMIN_NAME: &str = "관리자";

/// 관리자 계정이 하나도 없을 때만 env의 최초 owner 계정을 만든다.
/// 이미 계정이 있으면 아무것도 하지 않으므로 env를 남겨둬도 덮어쓰지 않는다.
/// 생성된 계정은 첫 로그인 때 비밀번호 변경이 강제된다.
pub async fn bootstrap_admin(pool: &PgPool, settings: &AdminAuthSettings) -> Result<(), AppError> {
    let Some(bootstrap) = &settings.bootstrap else {
        return Ok(());
    };

    let has_admin: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM admin_users)")
        .fetch_one(pool)
        .await?;
    if has_admin {
        tracing::info!(
            "admin accounts already exist; ADMIN_BOOTSTRAP_* is ignored and can be removed"
        );
        return Ok(());
    }

    let login_id = normalize_login_id(&bootstrap.login_id);
    validate_login_id(&login_id)?;
    validate_password(&bootstrap.password)?;
    let password_hash = hash_password(&bootstrap.password)?;

    // 여러 인스턴스가 동시에 떠도 한 번만 생성되도록 조건부 INSERT + ON CONFLICT.
    let created = sqlx::query(
        "INSERT INTO admin_users (login_id, name, password_hash, role, must_change_password)
         SELECT $1, $2, $3, 'owner', true
         WHERE NOT EXISTS (SELECT 1 FROM admin_users)
         ON CONFLICT (login_id) DO NOTHING",
    )
    .bind(&login_id)
    .bind(BOOTSTRAP_ADMIN_NAME)
    .bind(password_hash)
    .execute(pool)
    .await?
    .rows_affected();

    if created > 0 {
        tracing::info!(login_id, "bootstrap owner account created");
    }

    Ok(())
}
