//! 롤링 배포·되돌리기: 구 바이너리가 더 새 마이그레이션이 적용된 DB에서도 시작할 수 있어야 한다.

use std::time::Duration;

use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection};

#[tokio::test]
async fn older_binary_starts_against_a_newer_schema() {
    let Ok(database_url) = std::env::var("DATABASE_URL") else {
        eprintln!("skipping migration test: DATABASE_URL is not set");
        return;
    };
    let Ok(mut admin) = PgConnection::connect(&database_url).await else {
        eprintln!("skipping migration test: database is unreachable");
        return;
    };

    // 공유 개발 DB의 _sqlx_migrations를 건드리지 않도록 일회용 DB에서 확인한다.
    let name = format!("migrate_test_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE DATABASE {name}"))
        .execute(&mut admin)
        .await
        .expect("create scratch database");
    let mut scratch_url = url::Url::parse(&database_url).unwrap();
    scratch_url.set_path(&name);

    let pool = PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(5))
        .connect(scratch_url.as_str())
        .await
        .expect("connect scratch database");
    let result = async {
        device_lover_api::migrator().run(&pool).await?;
        // 다음 릴리스가 적용한 마이그레이션이 이미 있는 상황
        sqlx::query(
            "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
             VALUES (99999999, 'from a newer release', true, '\\x00'::bytea, 0)",
        )
        .execute(&pool)
        .await?;
        let tolerant = device_lover_api::migrator().run(&pool).await;
        let strict = sqlx::migrate!("./migrations").run(&pool).await;
        Ok::<_, Box<dyn std::error::Error>>((tolerant, strict))
    }
    .await;
    pool.close().await;
    sqlx::query(&format!("DROP DATABASE {name}"))
        .execute(&mut admin)
        .await
        .expect("drop scratch database");

    let (tolerant, strict) = result.expect("setup should succeed");
    assert!(tolerant.is_ok(), "{tolerant:?}");
    // 기본 설정이었다면 시작이 막혔을 것(이 테스트가 무엇을 지키는지)
    assert!(strict.is_err());
}
