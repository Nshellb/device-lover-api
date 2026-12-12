pub mod admin_auth;
pub mod app;
pub mod auth;
pub mod cache_control;
pub mod catalog;
pub mod client_ip;
pub mod config;
pub mod dto;
pub mod error;
pub mod extract;
pub mod models;
pub mod openapi;
pub mod rate_limit;
pub mod routes;
pub mod state;

pub use app::build_app;

/// 서버 시작과 `admin-recover`가 쓰는 마이그레이션.
///
/// DB에 이 바이너리가 모르는(더 새) 마이그레이션이 적용돼 있어도 실패하지 않는다. 롤링 배포 중
/// 구 인스턴스가 재시작하거나, 새 버전을 되돌려 구 버전을 다시 띄울 때 필요하다. 그래서
/// 마이그레이션은 직전 버전 코드가 그대로 돌 수 있게(컬럼·테이블 추가 위주로) 쓴다
/// (docs/deployment.md "호환 규칙").
pub fn migrator() -> sqlx::migrate::Migrator {
    let mut migrator = sqlx::migrate!("./migrations");
    migrator.set_ignore_missing(true);
    migrator
}
