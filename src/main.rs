use std::time::Duration;

use device_lover_api::admin_auth::{bootstrap_admin, recover_account};
use device_lover_api::build_app;
use device_lover_api::config::Settings;
use device_lover_api::error::AppError;
use device_lover_api::state::AppState;
use sqlx::postgres::PgPoolOptions;
use tracing_subscriber::EnvFilter;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

#[tokio::main]
async fn main() {
    init_logging();

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("admin-recover") {
        std::process::exit(admin_recover(&args[1..]).await);
    }

    if let Err(error) = run().await {
        tracing::error!(error = ?error, "application failed");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let settings = Settings::load()?;
    let pool = PgPoolOptions::new()
        .max_connections(device_lover_api::config::database_max_connections()?)
        .connect(&settings.database_url)
        .await?;

    device_lover_api::migrator().run(&pool).await?;
    bootstrap_admin(&pool, &settings.admin).await?;

    let state = AppState::new(settings.clone(), pool);
    let app = build_app(state, REQUEST_TIMEOUT);

    let listener = tokio::net::TcpListener::bind(settings.socket_addr()).await?;
    tracing::info!(address = %listener.local_addr()?, "listening");

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;

    Ok(())
}

const ADMIN_RECOVER_USAGE: &str = "\
사용법: device-lover-api admin-recover <아이디> [--make-owner]

BO에 들어갈 수 있는 오너가 없을 때 서버 콘솔에서 계정을 복구한다.
계정을 활성화하고 잠금을 풀고 2단계 인증(OTP)을 지우고 새 임시 비밀번호를 발급한다
(기존 로그인은 모두 종료. 오너는 다음 로그인 때 OTP를 다시 등록한다).
--make-owner를 주면 오너 권한으로 올린다. DATABASE_URL만 있으면 된다.";

/// `admin-recover` 하위 명령. 종료 코드를 돌려준다.
async fn admin_recover(args: &[String]) -> i32 {
    let make_owner = args.iter().any(|arg| arg == "--make-owner");
    let positional: Vec<&String> = args.iter().filter(|arg| !arg.starts_with("--")).collect();
    let unknown_flag = args
        .iter()
        .any(|arg| arg.starts_with("--") && arg != "--make-owner");
    let [login_id] = positional.as_slice() else {
        eprintln!("{ADMIN_RECOVER_USAGE}");
        return 2;
    };
    if unknown_flag {
        eprintln!("{ADMIN_RECOVER_USAGE}");
        return 2;
    }

    let Ok(database_url) = std::env::var("DATABASE_URL") else {
        eprintln!("DATABASE_URL이 설정돼 있지 않습니다.");
        return 1;
    };
    let pool = match PgPoolOptions::new()
        .max_connections(1)
        .connect(&database_url)
        .await
    {
        Ok(pool) => pool,
        Err(error) => {
            eprintln!("DB에 연결하지 못했습니다: {error}");
            return 1;
        }
    };
    if let Err(error) = device_lover_api::migrator().run(&pool).await {
        eprintln!("마이그레이션에 실패했습니다: {error}");
        return 1;
    }

    match recover_account(&pool, login_id, make_owner).await {
        Ok(recovered) => {
            println!(
                "복구했습니다: {} ({})",
                recovered.login_id,
                recovered.role.as_str()
            );
            println!("임시 비밀번호: {}", recovered.temporary_password);
            println!("첫 로그인 때 비밀번호 변경이 강제됩니다. 이 값은 다시 볼 수 없습니다.");
            0
        }
        Err(AppError::NotFound) => {
            eprintln!("'{login_id}' 계정이 없습니다.");
            1
        }
        Err(error) => {
            eprintln!("복구하지 못했습니다: {error}");
            1
        }
    }
}

/// `LOG_FORMAT=json`이면 한 줄에 JSON 하나로 남긴다(로그 수집기가 필드로 검색·알림하게).
/// 기본은 사람이 읽는 text.
fn init_logging() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let builder = tracing_subscriber::fmt().with_env_filter(filter);
    let format = std::env::var("LOG_FORMAT").unwrap_or_default();
    match format.trim() {
        "json" => builder.json().flatten_event(true).init(),
        "" | "text" => builder.init(),
        other => {
            builder.init();
            tracing::warn!(value = other, "LOG_FORMAT must be text or json; using text");
        }
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c().await?;
        Ok::<_, std::io::Error>("Ctrl+C")
    };

    #[cfg(unix)]
    let terminate = async {
        let mut signal = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        signal.recv().await;
        Ok::<_, std::io::Error>("SIGTERM")
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<Result<&'static str, std::io::Error>>();

    let signal = tokio::select! {
        result = ctrl_c => result,
        result = terminate => result,
    };

    match signal {
        Ok(signal) => tracing::info!(signal, "received shutdown signal"),
        Err(error) => tracing::error!(error = ?error, "failed to install shutdown signal handler"),
    }
}
