use std::time::Duration;

use axum::Router;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE};
use axum::http::{HeaderValue, Method, StatusCode};
use tower::ServiceBuilder;
use tower_http::cors::{AllowCredentials, AllowOrigin, CorsLayer};
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::TraceLayer;
use utoipa::OpenApi;
use utoipa_swagger_ui::SwaggerUi;

use crate::error::fallback;
use crate::routes;
use crate::state::AppState;

pub fn build_app(state: AppState, request_timeout: Duration) -> Router {
    let cors = cors_layer(
        &state.settings.public_origins,
        &state.settings.admin_origins,
    );
    routes::router()
        .merge(
            SwaggerUi::new("/swagger-ui")
                .url("/api-docs/openapi.json", crate::openapi::ApiDoc::openapi()),
        )
        .fallback(fallback)
        .layer(
            ServiceBuilder::new()
                .layer(TraceLayer::new_for_http())
                .layer(cors)
                .layer(TimeoutLayer::with_status_code(
                    StatusCode::REQUEST_TIMEOUT,
                    request_timeout,
                )),
        )
        .with_state(state)
}

/// FO·BO 브라우저가 API를 직접 부른다. 쿠키(credentials)는 BO 출처에만 허용한다.
fn cors_layer(public_origins: &[String], admin_origins: &[String]) -> CorsLayer {
    let header_values = |origins: &[String]| {
        origins
            .iter()
            .filter_map(|origin| HeaderValue::from_str(origin).ok())
            .collect::<Vec<_>>()
    };
    let admin = header_values(admin_origins);
    let mut all = header_values(public_origins);
    all.extend(admin.iter().cloned());

    CorsLayer::new()
        .allow_origin(AllowOrigin::list(all))
        .allow_credentials(AllowCredentials::predicate(move |origin, _| {
            admin.contains(origin)
        }))
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
        ])
        .allow_headers([CONTENT_TYPE, AUTHORIZATION])
        .max_age(Duration::from_secs(600))
}
