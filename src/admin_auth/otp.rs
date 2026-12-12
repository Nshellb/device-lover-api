//! 관리자 2단계 인증(TOTP, RFC 6238). Google Authenticator 등 인증 앱과 호환된다.
//!
//! - 비밀값 20바이트, HMAC-SHA1, 6자리, 30초. 앞뒤 한 구간(±30초)까지 받는다.
//! - 비밀값은 `ADMIN_OTP_ENCRYPTION_KEY`로 AES-256-GCM 암호화해 DB에 둔다. 계정 id를 AAD로 묶어
//!   다른 계정 행으로 옮겨 붙여도 풀리지 않는다.
//! - 받은 코드의 30초 구간 번호를 남겨 같은 코드를 두 번 쓰지 못하게 한다.
//! - 복구 코드 10개는 등록할 때 한 번만 보여주고 SHA-256 해시만 저장한다. 각각 1회용이다.
//! - owner는 등록이 강제된다(등록 전에는 AdminAuth가 403 `otp_setup_required`).

use aes_gcm::aead::{Aead, AeadCore, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::password_hash::rand_core::{OsRng, RngCore};
use chrono::{DateTime, Duration, Utc};
use hmac::{Hmac, Mac};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use sqlx::{Executor, Postgres};
use uuid::Uuid;

use crate::error::AppError;
use crate::models::AdminUserRow;

/// 인증 앱에 보이는 발급자 이름
pub const OTP_ISSUER: &str = "Device Lover BO";
const SECRET_BYTES: usize = 20;
const NONCE_BYTES: usize = 12;
const STEP_SECONDS: i64 = 30;
const DIGITS_MODULO: u32 = 1_000_000;
pub const RECOVERY_CODE_COUNT: usize = 10;
/// 복구 코드 문자 집합. 옮겨 적을 때 헷갈리는 0/o, 1/l/i는 뺐다.
const RECOVERY_ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
const RECOVERY_HALF_CHARS: usize = 5;
/// QR을 보여준 뒤 첫 코드를 이 시간 안에 확인해야 등록된다.
pub const PENDING_SETUP_MINUTES: i64 = 10;

type HmacSha1 = Hmac<Sha1>;

/// 로그인·해제 때 받은 코드가 무엇으로 맞았는지
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeMatch {
    Totp,
    RecoveryCode,
}

pub fn generate_secret() -> [u8; SECRET_BYTES] {
    let mut secret = [0u8; SECRET_BYTES];
    OsRng.fill_bytes(&mut secret);
    secret
}

pub fn encrypt_secret(key: &[u8; 32], user_id: Uuid, secret: &[u8]) -> Result<Vec<u8>, AppError> {
    let cipher = Aes256Gcm::new(key.into());
    let nonce = Aes256Gcm::generate_nonce(&mut aes_gcm::aead::OsRng);
    let ciphertext = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: secret,
                aad: user_id.as_bytes(),
            },
        )
        .map_err(|_| AppError::Internal)?;
    let mut stored = nonce.to_vec();
    stored.extend_from_slice(&ciphertext);
    Ok(stored)
}

/// 키가 바뀌었거나 값이 손상됐으면 None. 호출 측은 "코드 불일치"로 다룬다(복구는 admin-recover).
pub fn decrypt_secret(key: &[u8; 32], user_id: Uuid, stored: &[u8]) -> Option<Vec<u8>> {
    if stored.len() <= NONCE_BYTES {
        return None;
    }
    let (nonce, ciphertext) = stored.split_at(NONCE_BYTES);
    let cipher = Aes256Gcm::new(key.into());
    let decrypted = cipher
        .decrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: ciphertext,
                aad: user_id.as_bytes(),
            },
        )
        .ok();
    if decrypted.is_none() {
        tracing::error!(%user_id, "admin otp secret could not be decrypted; check ADMIN_OTP_ENCRYPTION_KEY");
    }
    decrypted
}

fn hotp(secret: &[u8], counter: u64) -> u32 {
    let mut mac =
        <HmacSha1 as Mac>::new_from_slice(secret).expect("HMAC accepts keys of any length");
    mac.update(&counter.to_be_bytes());
    let hash = mac.finalize().into_bytes();
    let offset = usize::from(hash[19] & 0x0f);
    let binary = u32::from_be_bytes([
        hash[offset] & 0x7f,
        hash[offset + 1],
        hash[offset + 2],
        hash[offset + 3],
    ]);
    binary % DIGITS_MODULO
}

pub fn current_step(now: DateTime<Utc>) -> i64 {
    now.timestamp().div_euclid(STEP_SECONDS)
}

/// 6자리 코드가 맞는 30초 구간 번호. 현재 구간을 먼저, 그다음 앞뒤 구간을 본다.
pub fn matching_step(secret: &[u8], code: &str, now: DateTime<Utc>) -> Option<i64> {
    let code = normalize_totp_code(code)?;
    let step = current_step(now);
    [step, step - 1, step + 1]
        .into_iter()
        .filter(|step| *step >= 0)
        .find(|step| hotp(secret, *step as u64) == code)
}

/// 공백·하이픈을 무시한 6자리 숫자만 TOTP 코드로 본다.
fn normalize_totp_code(code: &str) -> Option<u32> {
    let digits: String = code
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    if digits.len() != 6 || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

pub fn looks_like_totp_code(code: &str) -> bool {
    normalize_totp_code(code).is_some()
}

/// RFC 4648 base32(패딩 없음). 인증 앱에 직접 입력하는 비밀값 표기.
pub fn base32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = String::with_capacity(bytes.len().div_ceil(5) * 8);
    let mut buffer: u64 = 0;
    let mut bits = 0;
    for &byte in bytes {
        buffer = (buffer << 8) | u64::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((buffer >> bits) & 0x1f) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((buffer << (5 - bits)) & 0x1f) as usize] as char);
    }
    out
}

/// 인증 앱 등록 URI(QR 내용). login_id는 [a-z0-9]라 따로 인코딩하지 않는다.
pub fn otpauth_uri(login_id: &str, secret: &[u8]) -> String {
    let issuer = OTP_ISSUER.replace(' ', "%20");
    format!(
        "otpauth://totp/{issuer}:{login_id}?secret={}&issuer={issuer}&algorithm=SHA1&digits=6&period={STEP_SECONDS}",
        base32(secret)
    )
}

pub fn qr_svg(content: &str) -> Result<String, AppError> {
    let code = qrcode::QrCode::new(content.as_bytes()).map_err(|_| AppError::Internal)?;
    Ok(code
        .render::<qrcode::render::svg::Color<'_>>()
        .min_dimensions(200, 200)
        .quiet_zone(true)
        .build())
}

/// `abcde-fghjk` 모양 10자. 문자당 약 5비트라 코드 하나가 약 49비트다.
pub fn generate_recovery_codes() -> Vec<String> {
    (0..RECOVERY_CODE_COUNT)
        .map(|_| {
            let mut chars = String::with_capacity(RECOVERY_HALF_CHARS * 2 + 1);
            for index in 0..RECOVERY_HALF_CHARS * 2 {
                if index == RECOVERY_HALF_CHARS {
                    chars.push('-');
                }
                chars.push(random_alphabet_char());
            }
            chars
        })
        .collect()
}

fn random_alphabet_char() -> char {
    // 거부 표본추출로 치우침 없이 고른다.
    let limit = (256 / RECOVERY_ALPHABET.len() * RECOVERY_ALPHABET.len()) as u32;
    loop {
        let mut byte = [0u8; 1];
        OsRng.fill_bytes(&mut byte);
        if u32::from(byte[0]) < limit {
            return RECOVERY_ALPHABET[usize::from(byte[0]) % RECOVERY_ALPHABET.len()] as char;
        }
    }
}

/// 대소문자·하이픈·공백을 무시하고 해시한다.
pub fn hash_recovery_code(code: &str) -> Vec<u8> {
    let normalized: String = code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    Sha256::digest(normalized.as_bytes()).to_vec()
}

pub fn pending_setup_is_fresh(created_at: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    created_at
        .is_some_and(|created_at| now - created_at <= Duration::minutes(PENDING_SETUP_MINUTES))
}

/// 등록된 OTP로 코드를 확인하고 쓴 것으로 표시한다(TOTP는 구간 번호, 복구 코드는 used_at).
/// 같은 코드를 동시에 두 번 보내도 한 번만 맞는다(조건부 UPDATE).
pub async fn consume_code(
    executor: impl Executor<'_, Database = Postgres> + Copy,
    key: &[u8; 32],
    user: &AdminUserRow,
    code: &str,
    now: DateTime<Utc>,
) -> Result<Option<CodeMatch>, AppError> {
    let Some(stored) = user.otp_secret.as_deref() else {
        return Ok(None);
    };

    if looks_like_totp_code(code) {
        let Some(secret) = decrypt_secret(key, user.id, stored) else {
            return Ok(None);
        };
        let Some(step) = matching_step(&secret, code, now) else {
            return Ok(None);
        };
        let accepted = sqlx::query(
            "UPDATE admin_users SET otp_last_step = $2
             WHERE id = $1 AND (otp_last_step IS NULL OR otp_last_step < $2)",
        )
        .bind(user.id)
        .bind(step)
        .execute(executor)
        .await?
        .rows_affected();
        return Ok((accepted == 1).then_some(CodeMatch::Totp));
    }

    let used = sqlx::query(
        "UPDATE admin_otp_recovery_codes SET used_at = $3
         WHERE admin_user_id = $1 AND code_hash = $2 AND used_at IS NULL",
    )
    .bind(user.id)
    .bind(hash_recovery_code(code))
    .bind(now)
    .execute(executor)
    .await?
    .rows_affected();
    Ok((used == 1).then_some(CodeMatch::RecoveryCode))
}

/// OTP·등록 중 비밀값·복구 코드를 모두 지운다(해제·owner 초기화·admin-recover 공통).
pub async fn clear_otp(
    tx: &mut sqlx::Transaction<'_, Postgres>,
    user_id: Uuid,
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE admin_users
         SET otp_secret = NULL, otp_enabled_at = NULL, otp_last_step = NULL,
             otp_pending_secret = NULL, otp_pending_created_at = NULL, updated_at = now()
         WHERE id = $1",
    )
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query("DELETE FROM admin_otp_recovery_codes WHERE admin_user_id = $1")
        .bind(user_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    const RFC_SECRET: &[u8] = b"12345678901234567890";

    #[test]
    fn hotp_matches_rfc_6238_vectors() {
        // RFC 6238 부록 B(SHA1, 8자리)의 끝 6자리
        for (time, expected) in [
            (59, 287_082),
            (1_111_111_109, 81_804),
            (2_000_000_000, 279_037),
        ] {
            assert_eq!(hotp(RFC_SECRET, (time / 30) as u64), expected, "{time}");
        }
    }

    #[test]
    fn matching_step_accepts_one_step_of_clock_skew() {
        let now = Utc.timestamp_opt(1_111_111_109, 0).unwrap();
        let step = current_step(now);
        assert_eq!(matching_step(RFC_SECRET, "081804", now), Some(step));
        assert_eq!(matching_step(RFC_SECRET, "081 804", now), Some(step));
        let earlier = format!("{:06}", hotp(RFC_SECRET, (step - 1) as u64));
        assert_eq!(matching_step(RFC_SECRET, &earlier, now), Some(step - 1));
        let too_old = format!("{:06}", hotp(RFC_SECRET, (step - 2) as u64));
        assert_eq!(matching_step(RFC_SECRET, &too_old, now), None);
        assert_eq!(matching_step(RFC_SECRET, "12345", now), None);
        assert_eq!(matching_step(RFC_SECRET, "abcdef", now), None);
    }

    #[test]
    fn base32_matches_rfc_4648() {
        assert_eq!(base32(b""), "");
        assert_eq!(base32(b"f"), "MY");
        assert_eq!(base32(b"foobar"), "MZXW6YTBOI");
        assert_eq!(base32(RFC_SECRET), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
    }

    #[test]
    fn secret_round_trips_only_for_the_same_key_and_user() {
        let key = [7u8; 32];
        let user = Uuid::new_v4();
        let secret = generate_secret();
        let stored = encrypt_secret(&key, user, &secret).unwrap();
        assert_eq!(decrypt_secret(&key, user, &stored).unwrap(), secret);
        assert!(decrypt_secret(&[8u8; 32], user, &stored).is_none());
        assert!(decrypt_secret(&key, Uuid::new_v4(), &stored).is_none());
    }

    #[test]
    fn recovery_codes_are_unique_and_hash_loosely() {
        let codes = generate_recovery_codes();
        assert_eq!(codes.len(), RECOVERY_CODE_COUNT);
        assert!(
            codes
                .iter()
                .all(|code| code.len() == 11 && code.as_bytes()[5] == b'-')
        );
        let unique: std::collections::HashSet<_> = codes.iter().collect();
        assert_eq!(unique.len(), codes.len());
        assert_eq!(
            hash_recovery_code(&codes[0]),
            hash_recovery_code(&format!(" {} ", codes[0].to_uppercase().replace('-', "")))
        );
        assert!(!looks_like_totp_code(&codes[0]));
    }

    #[test]
    fn otpauth_uri_names_issuer_and_account() {
        let uri = otpauth_uri("owner01", RFC_SECRET);
        assert_eq!(
            uri,
            "otpauth://totp/Device%20Lover%20BO:owner01?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=Device%20Lover%20BO&algorithm=SHA1&digits=6&period=30"
        );
        assert!(qr_svg(&uri).unwrap().starts_with("<?xml"));
    }
}
