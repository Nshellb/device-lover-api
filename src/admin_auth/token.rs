use argon2::password_hash::rand_core::{OsRng, RngCore};
use chrono::{DateTime, Duration, Utc};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::AdminRole;
use crate::error::AppError;

pub const ADMIN_AUDIENCE: &str = "bo";
const REFRESH_TOKEN_BYTES: usize = 32;

#[derive(Debug, Serialize, Deserialize)]
pub struct AdminClaims {
    pub sub: Uuid,
    /// admin_sessions.id
    pub sid: Uuid,
    pub role: AdminRole,
    /// must_change_password. true면 비밀번호 변경 외 API를 막는다.
    pub mcp: bool,
    /// OTP 등록 필요(owner가 아직 등록 전). BO가 등록 화면으로 보내는 데 쓴다.
    /// 실제 차단은 AdminAuth가 DB 값으로 한다. 이 클레임이 없던 토큰은 false.
    #[serde(default)]
    pub osr: bool,
    pub aud: String,
    pub iat: i64,
    pub exp: i64,
}

pub fn encode_access_token(
    secret: &str,
    ttl: Duration,
    now: DateTime<Utc>,
    user_id: Uuid,
    session_id: Uuid,
    role: AdminRole,
    must_change_password: bool,
    otp_setup_required: bool,
) -> Result<(String, DateTime<Utc>), AppError> {
    let expires_at = now + ttl;
    let claims = AdminClaims {
        sub: user_id,
        sid: session_id,
        role,
        mcp: must_change_password,
        osr: otp_setup_required,
        aud: ADMIN_AUDIENCE.to_owned(),
        iat: now.timestamp(),
        exp: expires_at.timestamp(),
    };

    let token = encode(
        &Header::new(Algorithm::HS256),
        &claims,
        &EncodingKey::from_secret(secret.as_bytes()),
    )
    .map_err(|_| AppError::Internal)?;

    Ok((token, expires_at))
}

pub fn decode_access_token(token: &str, secret: &str) -> Result<AdminClaims, AppError> {
    let mut validation = Validation::new(Algorithm::HS256);
    validation.set_audience(&[ADMIN_AUDIENCE]);
    validation.leeway = 5;

    decode::<AdminClaims>(
        token,
        &DecodingKey::from_secret(secret.as_bytes()),
        &validation,
    )
    .map(|data| data.claims)
    .map_err(|_| AppError::Unauthorized)
}

/// 256비트 랜덤값의 hex 문자열(64자).
pub fn generate_refresh_token() -> String {
    let mut bytes = [0u8; REFRESH_TOKEN_BYTES];
    OsRng.fill_bytes(&mut bytes);
    to_hex(&bytes)
}

pub fn hash_refresh_token(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;

    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "unit-test-admin-secret-32-bytes-long";

    #[test]
    fn access_token_round_trip() {
        let user_id = Uuid::new_v4();
        let session_id = Uuid::new_v4();
        let (token, _) = encode_access_token(
            SECRET,
            Duration::minutes(15),
            Utc::now(),
            user_id,
            session_id,
            AdminRole::Owner,
            true,
            true,
        )
        .unwrap();

        let claims = decode_access_token(&token, SECRET).unwrap();
        assert_eq!(claims.sub, user_id);
        assert_eq!(claims.sid, session_id);
        assert_eq!(claims.role, AdminRole::Owner);
        assert!(claims.mcp);
        assert!(claims.osr);
        assert!(decode_access_token(&token, "another-secret-another-secret-xx").is_err());
    }

    #[test]
    fn expired_access_token_is_rejected() {
        let (token, _) = encode_access_token(
            SECRET,
            Duration::minutes(15),
            Utc::now() - Duration::hours(1),
            Uuid::new_v4(),
            Uuid::new_v4(),
            AdminRole::Editor,
            false,
            false,
        )
        .unwrap();

        assert!(decode_access_token(&token, SECRET).is_err());
    }

    #[test]
    fn refresh_tokens_are_random_hex() {
        let first = generate_refresh_token();
        let second = generate_refresh_token();
        assert_eq!(first.len(), 64);
        assert_ne!(first, second);
        assert_eq!(hash_refresh_token(&first).len(), 32);
    }
}
