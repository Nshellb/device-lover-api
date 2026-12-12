use std::net::{AddrParseError, IpAddr, SocketAddr};
use std::num::ParseIntError;

use chrono::Duration;

#[derive(Clone, Debug)]
pub struct Settings {
    pub host: IpAddr,
    pub port: u16,
    pub database_url: String,
    pub admin: AdminAuthSettings,
    /// 공개 API를 부르는 출처(FO). credentials 없이 CORS만 허용한다. `CORS_ALLOWED_ORIGINS`.
    pub public_origins: Vec<String>,
    /// BO 출처. credentials CORS, 쿠키 인증 변경 요청의 Origin 확인(CSRF), refresh 후 돌아갈
    /// 주소 확인에 쓴다. FO와 나눠 FO의 XSS가 관리자 세션으로 이어지지 않게 한다. `ADMIN_ALLOWED_ORIGINS`.
    pub admin_origins: Vec<String>,
    /// 클라이언트 IP·내부 호출·요청 수 제한 설정.
    pub traffic: TrafficSettings,
    /// Swagger UI(`/swagger-ui`)와 OpenAPI 문서(`/api-docs/openapi.json`)를 열지. `API_DOCS_ENABLED`.
    /// 관리자 API 전체 목록이 드러나므로 release 빌드에서는 기본으로 닫는다(개발 빌드는 기본 열림).
    pub api_docs: bool,
}

/// 요청을 보낸 쪽을 가리는 설정. 로그인 시도 제한·접속기록·감사 기록·요청 수 제한이 함께 쓴다.
/// Debug는 내부 키를 가린다(아래 수동 구현).
#[derive(Clone, Default)]
pub struct TrafficSettings {
    /// 클라이언트 IP를 담은 헤더(예: 앞단 프록시가 덮어쓰는 `x-real-ip`). `CLIENT_IP_HEADER`.
    /// 앞단 프록시가 이 헤더를 항상 덮어쓸 때만 설정한다. 없으면 TCP 연결 주소를 쓴다.
    pub client_ip_header: Option<String>,
    /// FO·BO 서버가 서버 렌더링 때 `X-Internal-Key`로 싣는 공유 비밀값. `INTERNAL_API_KEY`.
    /// 맞으면 요청 수 제한에서 뺀다(서버 렌더링은 FO 서버 IP 하나로 모이므로).
    pub internal_api_key: Option<String>,
    /// `RATE_LIMIT_MODE`. 기본 `log`(한도 초과를 기록만 하고 막지 않음).
    pub rate_limit_mode: RateLimitMode,
}

impl std::fmt::Debug for TrafficSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TrafficSettings")
            .field("client_ip_header", &self.client_ip_header)
            .field(
                "internal_api_key",
                &self.internal_api_key.as_ref().map(|_| "<redacted>"),
            )
            .field("rate_limit_mode", &self.rate_limit_mode)
            .finish()
    }
}

/// 요청 수 제한 동작. 운영에서는 `log`로 한도를 맞춘 뒤 `enforce`로 바꾼다.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RateLimitMode {
    Off,
    #[default]
    Log,
    Enforce,
}

impl TrafficSettings {
    const MIN_INTERNAL_KEY_BYTES: usize = 32;

    /// 테스트용: 클라이언트 IP 헤더를 믿도록 한다.
    pub fn with_client_ip_header(mut self, header: &str) -> Self {
        self.client_ip_header = Some(header.to_ascii_lowercase());
        self
    }

    /// 테스트용
    pub fn with_internal_api_key(mut self, key: &str) -> Self {
        self.internal_api_key = Some(key.to_owned());
        self
    }

    /// 테스트용
    pub fn with_rate_limit_mode(mut self, mode: RateLimitMode) -> Self {
        self.rate_limit_mode = mode;
        self
    }

    fn load() -> Result<Self, ConfigError> {
        let client_ip_header = non_empty_env("CLIENT_IP_HEADER").or_else(|| {
            let legacy = non_empty_env("ADMIN_CLIENT_IP_HEADER");
            if legacy.is_some() {
                tracing::warn!("ADMIN_CLIENT_IP_HEADER is deprecated; use CLIENT_IP_HEADER");
            }
            legacy
        });

        let internal_api_key = non_empty_env("INTERNAL_API_KEY");
        if internal_api_key
            .as_ref()
            .is_some_and(|key| key.len() < Self::MIN_INTERNAL_KEY_BYTES)
        {
            return Err(ConfigError::InternalApiKeyTooShort(
                Self::MIN_INTERNAL_KEY_BYTES,
            ));
        }

        let rate_limit_mode = match non_empty_env("RATE_LIMIT_MODE").as_deref() {
            None | Some("log") => RateLimitMode::Log,
            Some("off") => RateLimitMode::Off,
            Some("enforce") => RateLimitMode::Enforce,
            Some(_) => return Err(ConfigError::InvalidRateLimitMode),
        };

        Ok(Self {
            client_ip_header: client_ip_header.map(|header| header.to_ascii_lowercase()),
            internal_api_key,
            rate_limit_mode,
        })
    }
}

/// BO 관리자 인증 설정. 수명은 env로 조정하고, 나머지 정책은 코드 상수로 둔다.
/// Debug는 비밀값을 가린다(아래 수동 구현).
#[derive(Clone)]
pub struct AdminAuthSettings {
    pub jwt_secret: String,
    pub access_token_ttl: Duration,
    pub refresh_idle_ttl: Duration,
    pub refresh_absolute_ttl: Duration,
    /// 관리자 계정이 하나도 없을 때만 쓰는 최초 owner 계정.
    pub bootstrap: Option<BootstrapAdmin>,
    /// 세션 쿠키(bo_at·bo_rt)의 Domain. BO 서버도 쿠키를 읽어야 하므로 운영에서는 BO와 API의
    /// 공통 상위 도메인(예: `.example.com`)을 준다. 없으면 host-only(로컬 localhost는 포트 무관 공유).
    pub cookie_domain: Option<String>,
    /// 세션 쿠키 Secure 속성. 기본 true, http 로컬 개발에서만 `ADMIN_COOKIE_SECURE=false`.
    pub cookie_secure: bool,
    /// 개발 전용 고정 토큰(`ADMIN_DEV_TOKEN`). 디버그 빌드에서만 읽고, 릴리스 빌드에서는 항상 None.
    /// `POST /api/v1/admin/auth/dev-login`에 Bearer로 실으면 비밀번호 없이 세션을 연다.
    pub dev_token: Option<String>,
    /// OTP 비밀값 암호화 키(AES-256). `ADMIN_OTP_ENCRYPTION_KEY`(32바이트 이상)의 SHA-256.
    /// 바꾸거나 잃으면 등록된 OTP를 풀 수 없다(admin-recover로 해제 후 재등록). 배포 사이에 유지한다.
    pub otp_encryption_key: [u8; 32],
    /// owner에게 OTP 등록을 강제할지. 운영은 항상 true(env로 끄지 않는다). OTP와 무관한
    /// 계정 관리 테스트만 false로 둔다.
    pub owner_otp_required: bool,
}

impl std::fmt::Debug for AdminAuthSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdminAuthSettings")
            .field("jwt_secret", &"<redacted>")
            .field("access_token_ttl", &self.access_token_ttl)
            .field("refresh_idle_ttl", &self.refresh_idle_ttl)
            .field("refresh_absolute_ttl", &self.refresh_absolute_ttl)
            .field("bootstrap", &self.bootstrap)
            .field("cookie_domain", &self.cookie_domain)
            .field("cookie_secure", &self.cookie_secure)
            .field("dev_token", &self.dev_token.as_ref().map(|_| "<redacted>"))
            .field("otp_encryption_key", &"<redacted>")
            .field("owner_otp_required", &self.owner_otp_required)
            .finish()
    }
}

#[derive(Clone)]
pub struct BootstrapAdmin {
    pub login_id: String,
    pub password: String,
}

impl std::fmt::Debug for BootstrapAdmin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BootstrapAdmin")
            .field("login_id", &self.login_id)
            .field("password", &"<redacted>")
            .finish()
    }
}

impl AdminAuthSettings {
    pub const DEFAULT_ACCESS_TOKEN_MINUTES: i64 = 15;
    pub const DEFAULT_REFRESH_IDLE_MINUTES: i64 = 120;
    pub const DEFAULT_REFRESH_ABSOLUTE_HOURS: i64 = 12;
    const MIN_SECRET_BYTES: usize = 32;

    /// 기본 수명으로 만든다. 테스트와 `load` 양쪽에서 쓴다.
    /// OTP 암호화 키는 JWT 비밀값에서 파생한 개발용 값이다(`load`가 운영 값으로 바꾼다).
    pub fn new(jwt_secret: String) -> Self {
        let otp_encryption_key = derive_key(&format!("dev-otp-key:{jwt_secret}"));
        Self {
            otp_encryption_key,
            owner_otp_required: true,
            jwt_secret,
            access_token_ttl: Duration::minutes(Self::DEFAULT_ACCESS_TOKEN_MINUTES),
            refresh_idle_ttl: Duration::minutes(Self::DEFAULT_REFRESH_IDLE_MINUTES),
            refresh_absolute_ttl: Duration::hours(Self::DEFAULT_REFRESH_ABSOLUTE_HOURS),
            bootstrap: None,
            cookie_domain: None,
            cookie_secure: true,
            dev_token: None,
        }
    }

    /// owner OTP 강제를 끈다. OTP와 무관한 계정 관리 테스트용.
    pub fn without_owner_otp(mut self) -> Self {
        self.owner_otp_required = false;
        self
    }

    fn load() -> Result<Self, ConfigError> {
        let jwt_secret =
            std::env::var("ADMIN_JWT_SECRET").map_err(|_| ConfigError::AdminJwtSecretNotSet)?;
        if jwt_secret.len() < Self::MIN_SECRET_BYTES {
            return Err(ConfigError::AdminJwtSecretTooShort(Self::MIN_SECRET_BYTES));
        }

        let mut settings = Self::new(jwt_secret);
        settings.access_token_ttl = Duration::minutes(positive_env(
            "ADMIN_AT_TTL_MIN",
            Self::DEFAULT_ACCESS_TOKEN_MINUTES,
        )?);
        settings.refresh_idle_ttl = Duration::minutes(positive_env(
            "ADMIN_RT_IDLE_MIN",
            Self::DEFAULT_REFRESH_IDLE_MINUTES,
        )?);
        settings.refresh_absolute_ttl = Duration::hours(positive_env(
            "ADMIN_RT_ABSOLUTE_HOURS",
            Self::DEFAULT_REFRESH_ABSOLUTE_HOURS,
        )?);

        let login_id = non_empty_env("ADMIN_BOOTSTRAP_LOGIN_ID");
        let password = non_empty_env("ADMIN_BOOTSTRAP_PASSWORD");
        settings.bootstrap = match (login_id, password) {
            (Some(login_id), Some(password)) => Some(BootstrapAdmin { login_id, password }),
            (None, None) => None,
            _ => return Err(ConfigError::AdminBootstrapIncomplete),
        };

        settings.cookie_domain = non_empty_env("ADMIN_COOKIE_DOMAIN");
        settings.cookie_secure = match non_empty_env("ADMIN_COOKIE_SECURE").as_deref() {
            None | Some("true") => true,
            Some("false") => false,
            Some(_) => return Err(ConfigError::InvalidBool("ADMIN_COOKIE_SECURE")),
        };
        match non_empty_env("ADMIN_OTP_ENCRYPTION_KEY") {
            Some(key) if key.len() >= Self::MIN_SECRET_BYTES => {
                settings.otp_encryption_key = derive_key(&key);
            }
            Some(_) => {
                return Err(ConfigError::AdminOtpKeyTooShort(Self::MIN_SECRET_BYTES));
            }
            // 개발 빌드만 JWT 비밀값에서 파생한 키로 띄운다. 운영은 키를 따로 둬야 JWT 비밀값을
            // 바꿀 때(세션 강제 종료) OTP까지 풀리지 않는다.
            None if cfg!(debug_assertions) => {
                tracing::warn!("ADMIN_OTP_ENCRYPTION_KEY is not set; using a development key");
            }
            None => return Err(ConfigError::AdminOtpKeyNotSet),
        }

        if cfg!(debug_assertions) {
            settings.dev_token = non_empty_env("ADMIN_DEV_TOKEN");
        } else if non_empty_env("ADMIN_DEV_TOKEN").is_some() {
            tracing::warn!("ADMIN_DEV_TOKEN is ignored in release builds");
        }

        Ok(settings)
    }
}

/// 인스턴스 하나가 여는 DB 연결 수 상한. `DATABASE_MAX_CONNECTIONS`(기본 10).
/// DB의 연결 한도(관리형 DB 작은 등급은 25~100)를 인스턴스 수로 나눈 값보다 작게 둔다
/// (롤링 배포 중에는 구·새 인스턴스가 함께 떠 있다).
pub fn database_max_connections() -> Result<u32, ConfigError> {
    const DEFAULT: i64 = 10;
    let value = positive_env("DATABASE_MAX_CONNECTIONS", DEFAULT)?;
    u32::try_from(value).map_err(|_| ConfigError::InvalidPositiveNumber("DATABASE_MAX_CONNECTIONS"))
}

fn positive_env(name: &'static str, default: i64) -> Result<i64, ConfigError> {
    match std::env::var(name) {
        Ok(value) => match value.trim().parse::<i64>() {
            Ok(parsed) if parsed > 0 => Ok(parsed),
            _ => Err(ConfigError::InvalidPositiveNumber(name)),
        },
        Err(_) => Ok(default),
    }
}

fn derive_key(value: &str) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(value.as_bytes()).into()
}

fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("invalid HOST value: {0}")]
    InvalidHost(#[from] AddrParseError),
    #[error("invalid PORT value: {0}")]
    InvalidPort(#[from] ParseIntError),
    #[error("DATABASE_URL not set")]
    DatabaseUrlNotSet,
    #[error("ADMIN_JWT_SECRET not set")]
    AdminJwtSecretNotSet,
    #[error("ADMIN_JWT_SECRET must be at least {0} bytes")]
    AdminJwtSecretTooShort(usize),
    #[error("{0} must be a positive integer")]
    InvalidPositiveNumber(&'static str),
    #[error("ADMIN_BOOTSTRAP_LOGIN_ID and ADMIN_BOOTSTRAP_PASSWORD must be set together")]
    AdminBootstrapIncomplete,
    #[error("{0} must be true or false")]
    InvalidBool(&'static str),
    #[error("{0} has an invalid origin: {1}")]
    InvalidOrigin(&'static str, String),
    #[error("INTERNAL_API_KEY must be at least {0} bytes")]
    InternalApiKeyTooShort(usize),
    #[error("RATE_LIMIT_MODE must be off, log, or enforce")]
    InvalidRateLimitMode,
    #[error("ADMIN_OTP_ENCRYPTION_KEY not set")]
    AdminOtpKeyNotSet,
    #[error("ADMIN_OTP_ENCRYPTION_KEY must be at least {0} bytes")]
    AdminOtpKeyTooShort(usize),
    #[error("{0} must be set in release builds (see docs/deployment.md)")]
    RequiredInRelease(&'static str),
}

impl Settings {
    pub fn load() -> Result<Self, ConfigError> {
        let database_url =
            std::env::var("DATABASE_URL").map_err(|_| ConfigError::DatabaseUrlNotSet)?;
        let admin = AdminAuthSettings::load()?;

        let host = match std::env::var("HOST") {
            Ok(value) => value.parse()?,
            Err(_) => IpAddr::from([0, 0, 0, 0]),
        };

        let port = match std::env::var("PORT") {
            Ok(value) => value.parse()?,
            Err(_) => 3000,
        };

        let settings = Self {
            host,
            port,
            database_url,
            admin,
            public_origins: origins_env("CORS_ALLOWED_ORIGINS")?,
            admin_origins: origins_env("ADMIN_ALLOWED_ORIGINS")?,
            traffic: TrafficSettings::load()?,
            api_docs: match non_empty_env("API_DOCS_ENABLED").as_deref() {
                None => cfg!(debug_assertions),
                Some("true") => true,
                Some("false") => false,
                Some(_) => return Err(ConfigError::InvalidBool("API_DOCS_ENABLED")),
            },
        };
        // release 빌드(Docker 포함)는 운영으로 보고, 빠지면 오류 없이 기동해 나중에야 드러나는
        // 값을 시작 단계에서 막는다. 개발 빌드는 로컬 편의를 위해 검사하지 않는다.
        if !cfg!(debug_assertions) {
            for warning in settings.check_release()? {
                tracing::warn!("{warning}");
            }
        }
        Ok(settings)
    }

    /// 운영 필수값 검사. 빠지면 기동을 막을 값은 Err, 상황에 따라 맞을 수도 있는 값은 경고로 돌려준다.
    ///
    /// - 출처 목록이 비면 FO 검색은 CORS 오류, BO 로그인은 403(Origin 확인)으로 조용히 실패한다.
    /// - INTERNAL_API_KEY가 없으면 FO·BO 서버 렌더링이 서버 IP 하나로 묶여 요청 수 제한에 걸린다.
    pub fn check_release(&self) -> Result<Vec<String>, ConfigError> {
        if self.public_origins.is_empty() {
            return Err(ConfigError::RequiredInRelease("CORS_ALLOWED_ORIGINS"));
        }
        if self.admin_origins.is_empty() {
            return Err(ConfigError::RequiredInRelease("ADMIN_ALLOWED_ORIGINS"));
        }
        if self.traffic.internal_api_key.is_none() {
            return Err(ConfigError::RequiredInRelease("INTERNAL_API_KEY"));
        }

        let mut warnings = Vec::new();
        if self.traffic.client_ip_header.is_none() {
            warnings.push(
                "CLIENT_IP_HEADER is not set; using the TCP peer address as the client IP. \
                 Behind a load balancer or reverse proxy every request then shares one IP \
                 (login throttling and rate limits break)"
                    .to_owned(),
            );
        }
        if !self.admin.cookie_secure {
            warnings.push(
                "ADMIN_COOKIE_SECURE=false in a release build; session cookies are sent over http"
                    .to_owned(),
            );
        }
        for origin in self
            .public_origins
            .iter()
            .chain(&self.admin_origins)
            .filter(|origin| !origin.starts_with("https://"))
        {
            warnings.push(format!("allowed origin is not https: {origin}"));
        }
        if self.api_docs {
            warnings.push(
                "API_DOCS_ENABLED=true; Swagger UI and the OpenAPI document are public".to_owned(),
            );
        }
        Ok(warnings)
    }

    pub fn socket_addr(&self) -> SocketAddr {
        SocketAddr::new(self.host, self.port)
    }
}

/// 쉼표로 구분한 출처 목록. 브라우저 Origin 헤더와 같은 표기(`https://bo.example.com`)로 맞춘다.
fn origins_env(name: &'static str) -> Result<Vec<String>, ConfigError> {
    std::env::var(name)
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|origin| !origin.is_empty())
        .map(|origin| {
            let invalid = || ConfigError::InvalidOrigin(name, origin.to_owned());
            let normalized = url::Url::parse(origin)
                .map_err(|_| invalid())?
                .origin()
                .ascii_serialization();
            if normalized == "null" {
                return Err(invalid());
            }
            Ok(normalized)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release_like() -> Settings {
        let mut admin = AdminAuthSettings::new("x".repeat(32));
        admin.cookie_secure = true;
        Settings {
            host: IpAddr::from([0, 0, 0, 0]),
            port: 4040,
            database_url: "postgres://unused".to_owned(),
            admin,
            public_origins: vec!["https://www.example.com".to_owned()],
            admin_origins: vec!["https://bo.example.com".to_owned()],
            traffic: TrafficSettings {
                client_ip_header: Some("x-real-ip".to_owned()),
                internal_api_key: Some("k".repeat(32)),
                rate_limit_mode: RateLimitMode::Log,
            },
            api_docs: false,
        }
    }

    #[test]
    fn complete_release_settings_pass_without_warnings() {
        assert!(release_like().check_release().unwrap().is_empty());
    }

    #[test]
    fn missing_required_values_stop_a_release_start() {
        let mut settings = release_like();
        settings.public_origins.clear();
        assert!(matches!(
            settings.check_release(),
            Err(ConfigError::RequiredInRelease("CORS_ALLOWED_ORIGINS"))
        ));

        let mut settings = release_like();
        settings.admin_origins.clear();
        assert!(matches!(
            settings.check_release(),
            Err(ConfigError::RequiredInRelease("ADMIN_ALLOWED_ORIGINS"))
        ));

        let mut settings = release_like();
        settings.traffic.internal_api_key = None;
        assert!(matches!(
            settings.check_release(),
            Err(ConfigError::RequiredInRelease("INTERNAL_API_KEY"))
        ));
    }

    #[test]
    fn risky_but_possible_values_only_warn() {
        let mut settings = release_like();
        settings.traffic.client_ip_header = None;
        settings.admin.cookie_secure = false;
        settings.admin_origins = vec!["http://bo.example.com".to_owned()];
        settings.api_docs = true;
        let warnings = settings.check_release().unwrap();
        assert_eq!(warnings.len(), 4, "{warnings:?}");
    }
}
