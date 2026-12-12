use axum::Router;

use crate::state::AppState;

pub mod admin_accounts;
pub mod admin_auth;
pub mod brands;
pub mod cameras;
pub mod catalog;
pub mod health;
pub mod popularity;
pub mod route_misses;
pub mod search;
pub mod software_versions;
pub mod wireless_technologies;

pub fn router() -> Router<AppState> {
    Router::new()
        .merge(health::router())
        .merge(brands::router())
        .merge(cameras::router())
        .merge(catalog::router())
        .merge(popularity::router())
        .merge(route_misses::router())
        .merge(search::router())
        .merge(software_versions::router())
        .merge(wireless_technologies::router())
        .merge(admin_auth::router())
        .merge(admin_accounts::router())
}
