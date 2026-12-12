//! BO 계정 관리 감사 기록. 기록은 변경과 같은 트랜잭션에서 남겨, 변경만 되고 기록이 빠지는
//! 일이 없게 한다. 실제로 바뀐 게 없으면(같은 값 저장, 이미 비활성인 계정 비활성화 등) 남기지 않는다.

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{Executor, Postgres};
use uuid::Uuid;

use super::ClientMeta;
use crate::dto::AdminAuditEventResponse;
use crate::error::AppError;
use crate::state::AppState;

pub const AUDIT_PAGE_DEFAULT: i64 = 50;
pub const AUDIT_PAGE_MAX: i64 = 200;

/// 행위자. 서버 콘솔(admin-recover)은 `admin_id`가 없다.
#[derive(Clone, Debug)]
pub struct AuditActor {
    pub admin_id: Option<Uuid>,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
}

impl AuditActor {
    pub fn admin(admin_id: Uuid, meta: &ClientMeta) -> Self {
        Self {
            admin_id: Some(admin_id),
            ip: meta.ip.clone(),
            user_agent: meta.user_agent.clone(),
        }
    }

    pub fn console() -> Self {
        Self {
            admin_id: None,
            ip: None,
            user_agent: Some("admin-recover CLI".into()),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum AuditAction {
    AccountCreated,
    AccountUpdated,
    PasswordReset,
    AccountUnlocked,
    AccountDisabled,
    AccountEnabled,
    AccountRecovered,
    OtpReset,
}

impl AuditAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AccountCreated => "account_created",
            Self::AccountUpdated => "account_updated",
            Self::PasswordReset => "password_reset",
            Self::AccountUnlocked => "account_unlocked",
            Self::AccountDisabled => "account_disabled",
            Self::AccountEnabled => "account_enabled",
            Self::AccountRecovered => "account_recovered",
            Self::OtpReset => "otp_reset",
        }
    }
}

pub(crate) async fn record(
    executor: impl Executor<'_, Database = Postgres>,
    actor: &AuditActor,
    action: AuditAction,
    target_id: Uuid,
    detail: Value,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO admin_audit_events (actor_id, action, target_id, detail, ip, user_agent)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(actor.admin_id)
    .bind(action.as_str())
    .bind(target_id)
    .bind(detail)
    .bind(&actor.ip)
    .bind(&actor.user_agent)
    .execute(executor)
    .await?;
    Ok(())
}

#[derive(sqlx::FromRow)]
struct AuditEventRow {
    id: i64,
    action: String,
    actor_id: Option<Uuid>,
    actor_login_id: Option<String>,
    target_id: Uuid,
    target_login_id: String,
    detail: Value,
    ip: Option<String>,
    created_at: DateTime<Utc>,
}

/// 최신순. `before`(이전 페이지 마지막 id)로 더 오래된 기록을 이어 받는다.
pub async fn list_audit_events(
    state: &AppState,
    target_id: Option<Uuid>,
    before: Option<i64>,
    limit: Option<i64>,
) -> Result<Vec<AdminAuditEventResponse>, AppError> {
    let limit = match limit {
        None => AUDIT_PAGE_DEFAULT,
        Some(limit) if (1..=AUDIT_PAGE_MAX).contains(&limit) => limit,
        Some(_) => {
            return Err(AppError::Validation(format!(
                "limit must be between 1 and {AUDIT_PAGE_MAX}"
            )));
        }
    };

    let rows = sqlx::query_as::<_, AuditEventRow>(
        "SELECT e.id, e.action, e.actor_id, a.login_id AS actor_login_id,
                e.target_id, t.login_id AS target_login_id, e.detail, e.ip, e.created_at
         FROM admin_audit_events e
         JOIN admin_users t ON t.id = e.target_id
         LEFT JOIN admin_users a ON a.id = e.actor_id
         WHERE ($1::uuid IS NULL OR e.target_id = $1)
           AND ($2::bigint IS NULL OR e.id < $2)
         ORDER BY e.id DESC
         LIMIT $3",
    )
    .bind(target_id)
    .bind(before)
    .bind(limit)
    .fetch_all(&state.db)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| AdminAuditEventResponse {
            id: row.id,
            action: row.action,
            actor_id: row.actor_id,
            actor_login_id: row.actor_login_id,
            target_id: row.target_id,
            target_login_id: row.target_login_id,
            detail: row.detail,
            ip: row.ip,
            created_at: row.created_at,
        })
        .collect())
}
