use std::time::Duration;

use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, RETRY_AFTER};
use axum::http::{HeaderValue, Method, StatusCode};
use axum::{Router, middleware};
use tower::ServiceBuilder;
use tower_http::cors::{AllowCredentials, AllowOrigin, CorsLayer};
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::TraceLayer;
use utoipa::OpenApi;
use utoipa_swagger_ui::SwaggerUi;

use crate::cache_control;
use crate::error::fallback;
use crate::rate_limit;
use crate::routes;
use crate::state::AppState;

pub fn build_app(state: AppState, request_timeout: Duration) -> Router {
    let cors = cors_layer(
        &state.settings.public_origins,
        &state.settings.admin_origins,
    );
    let rate_limit = middleware::from_fn_with_state(state.clone(), rate_limit::limit_requests);
    let mut router = routes::router();
    // 닫혀 있으면 두 경로 모두 다른 없는 경로처럼 404
    if state.settings.api_docs {
        router = router.merge(
            SwaggerUi::new("/swagger-ui")
                .url("/api-docs/openapi.json", crate::openapi::ApiDoc::openapi()),
        );
    }
    router
        .fallback(fallback)
        .layer(
            ServiceBuilder::new()
                .layer(TraceLayer::new_for_http())
                .layer(cors)
                // 타임아웃(408)을 포함한 모든 응답에 Cache-Control
                .layer(middleware::from_fn(cache_control::set_cache_control))
                // 429도 CORS·no-store가 붙도록 그 안쪽. 타임아웃보다 바깥이라 거절은 즉시.
                .layer(rate_limit)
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
        // 429를 받은 FO가 다시 시도할 시각을 읽을 수 있게
        .expose_headers([RETRY_AFTER])
        .max_age(Duration::from_secs(600))
}
