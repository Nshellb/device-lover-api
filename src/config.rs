use std::net::{AddrParseError, IpAddr, SocketAddr};
use std::num::ParseIntError;

use chrono::Duration;

#[derive(Clone, Debug)]
pub struct Settings {
    pub host: IpAddr,
    pub port: u16,
    pub database_url: String,
    pub jwt_secret: String,
    pub admin: AdminAuthSettings,
}

/// BO 관리자 인증 설정. 수명은 env로 조정하고, 나머지 정책은 코드 상수로 둔다.
#[derive(Clone, Debug)]
pub struct AdminAuthSettings {
    /// FO용 `JWT_SECRET`과 반드시 달라야 한다(FO 토큰으로 admin API 접근 차단).
    pub jwt_secret: String,
    pub access_token_ttl: Duration,
    pub refresh_idle_ttl: Duration,
    pub refresh_absolute_ttl: Duration,
    /// 관리자 계정이 하나도 없을 때만 쓰는 최초 owner 계정.
    pub bootstrap: Option<BootstrapAdmin>,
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
    pub fn new(jwt_secret: String) -> Self {
        Self {
            jwt_secret,
            access_token_ttl: Duration::minutes(Self::DEFAULT_ACCESS_TOKEN_MINUTES),
            refresh_idle_ttl: Duration::minutes(Self::DEFAULT_REFRESH_IDLE_MINUTES),
            refresh_absolute_ttl: Duration::hours(Self::DEFAULT_REFRESH_ABSOLUTE_HOURS),
            bootstrap: None,
        }
    }

    fn load(fo_jwt_secret: &str) -> Result<Self, ConfigError> {
        let jwt_secret =
            std::env::var("ADMIN_JWT_SECRET").map_err(|_| ConfigError::AdminJwtSecretNotSet)?;
        if jwt_secret.len() < Self::MIN_SECRET_BYTES {
            return Err(ConfigError::AdminJwtSecretTooShort(Self::MIN_SECRET_BYTES));
        }
        if jwt_secret == fo_jwt_secret {
            return Err(ConfigError::AdminJwtSecretReused);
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

        Ok(settings)
    }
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
    #[error("JWT_SECRET not set")]
    JwtSecretNotSet,
    #[error("ADMIN_JWT_SECRET not set")]
    AdminJwtSecretNotSet,
    #[error("ADMIN_JWT_SECRET must be at least {0} bytes")]
    AdminJwtSecretTooShort(usize),
    #[error("ADMIN_JWT_SECRET must differ from JWT_SECRET")]
    AdminJwtSecretReused,
    #[error("{0} must be a positive integer")]
    InvalidPositiveNumber(&'static str),
    #[error("ADMIN_BOOTSTRAP_LOGIN_ID and ADMIN_BOOTSTRAP_PASSWORD must be set together")]
    AdminBootstrapIncomplete,
}

impl Settings {
    pub fn load() -> Result<Self, ConfigError> {
        let database_url =
            std::env::var("DATABASE_URL").map_err(|_| ConfigError::DatabaseUrlNotSet)?;
        let jwt_secret = std::env::var("JWT_SECRET").map_err(|_| ConfigError::JwtSecretNotSet)?;
        let admin = AdminAuthSettings::load(&jwt_secret)?;

        let host = match std::env::var("HOST") {
            Ok(value) => value.parse()?,
            Err(_) => IpAddr::from([0, 0, 0, 0]),
        };

        let port = match std::env::var("PORT") {
            Ok(value) => value.parse()?,
            Err(_) => 3000,
        };

        Ok(Self {
            host,
            port,
            database_url,
            jwt_secret,
            admin,
        })
    }

    pub fn socket_addr(&self) -> SocketAddr {
        SocketAddr::new(self.host, self.port)
    }
}
