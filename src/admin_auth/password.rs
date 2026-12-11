use crate::error::AppError;

/// 국내 개인정보 안전성 확보조치 해설서 권고(2종 조합 10자 이상)에 맞춘다.
pub const MIN_PASSWORD_CHARS: usize = 10;
pub const MAX_PASSWORD_CHARS: usize = 128;
/// 영문자 / 숫자 / 특수문자 중 최소 종류 수.
pub const MIN_CHARACTER_KINDS: usize = 2;

const LOGIN_ID_MIN_CHARS: usize = 4;
const LOGIN_ID_MAX_CHARS: usize = 32;

pub fn normalize_login_id(login_id: &str) -> String {
    login_id.trim().to_lowercase()
}

/// 정규화(`normalize_login_id`)된 값을 검사한다. DB CHECK 제약과 같은 규칙이다.
pub fn validate_login_id(login_id: &str) -> Result<(), AppError> {
    let length = login_id.chars().count();
    let valid_chars = login_id
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());

    if !(LOGIN_ID_MIN_CHARS..=LOGIN_ID_MAX_CHARS).contains(&length) || !valid_chars {
        return Err(AppError::Validation(format!(
            "loginId must be {LOGIN_ID_MIN_CHARS}-{LOGIN_ID_MAX_CHARS} lowercase letters or digits"
        )));
    }

    Ok(())
}

pub fn validate_password(password: &str) -> Result<(), AppError> {
    let length = password.chars().count();
    if !(MIN_PASSWORD_CHARS..=MAX_PASSWORD_CHARS).contains(&length) {
        return Err(AppError::Validation(format!(
            "password must be {MIN_PASSWORD_CHARS}-{MAX_PASSWORD_CHARS} characters"
        )));
    }

    if password.chars().any(char::is_whitespace) {
        return Err(AppError::Validation(
            "password must not contain whitespace".into(),
        ));
    }

    let has_letter = password.chars().any(|c| c.is_ascii_alphabetic());
    let has_digit = password.chars().any(|c| c.is_ascii_digit());
    let has_special = password.chars().any(|c| !c.is_ascii_alphanumeric());
    let kinds = [has_letter, has_digit, has_special]
        .into_iter()
        .filter(|present| *present)
        .count();

    if kinds < MIN_CHARACTER_KINDS {
        return Err(AppError::Validation(format!(
            "password must combine at least {MIN_CHARACTER_KINDS} of letters, digits, and special characters"
        )));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_policy() {
        assert!(validate_password("admin12345").is_ok());
        assert!(validate_password("abcdefghi!").is_ok());
        assert!(validate_password("1234567890!").is_ok());
        assert!(validate_password("admin1234").is_err(), "9 chars");
        assert!(validate_password("abcdefghij").is_err(), "letters only");
        assert!(validate_password("1234567890").is_err(), "digits only");
        assert!(validate_password("admin 12345").is_err(), "whitespace");
        assert!(validate_password(&"a1".repeat(65)).is_err(), "too long");
    }

    #[test]
    fn login_id_rules() {
        assert_eq!(normalize_login_id("  NShellB "), "nshellb");
        assert!(validate_login_id("nshellb").is_ok());
        assert!(validate_login_id("abc").is_err());
        assert!(validate_login_id("n_shell").is_err());
        assert!(validate_login_id("NShell").is_err());
    }
}
