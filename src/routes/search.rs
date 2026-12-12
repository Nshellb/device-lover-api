//! 스마트폰·카메라를 함께 다루는 카탈로그 조회. 둘은 저장·조회가 따로라서 합치거나
//! 어느 쪽인지 가리는 일을 여기서 한다.

use axum::extract::{RawQuery, State};
use axum::routing::get;
use axum::{Json, Router};
use chrono::NaiveDate;
use serde::Serialize;

use crate::dto::{
    CameraComparisonResponse, CameraResponse, ComparisonResponse, DeviceListResponse,
    DeviceSummary, Pagination,
};
use crate::error::{ApiResult, AppError};
use crate::routes::{cameras, catalog};
use crate::state::AppState;

const DEFAULT_PAGE_SIZE: u32 = 30;
/// 공개 검색 한 번에 줄 수 있는 최대 개수. 카탈로그를 몇 번의 호출로 통째로 받아 가지 못하게
/// FO 기본값(30)에 맞춘다.
const MAX_PAGE_SIZE: u32 = 30;
const CAMERA_MARKET_CODE: &str = "JP";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/search", get(search))
        .route("/api/v1/comparisons/resolved", get(resolve_comparison))
}

/// 스마트폰·카메라 통합 검색(헤더 검색창). 각 목록 첫 페이지를 받아 합친 뒤 `page_size`개로 자른다.
/// 검색어가 있으면 각 목록의 관련도 순서를 지켜 스마트폰 다음 카메라, 없으면 출시일 내림차순.
/// 두 목록을 관련도로 섞을 기준이 없어 페이지 이동은 지원하지 않는다(항상 1페이지).
#[utoipa::path(
    get,
    path = "/api/v1/search",
    tag = "catalog",
    params(
        ("q" = Option<String>, Query, description = "Model, brand, alias, or model number"),
        ("page_size" = Option<u32>, Query, description = "1–30; defaults to 30")
    ),
    responses(
        (status = 200, body = DeviceListResponse),
        (status = 400, body = crate::error::ErrorEnvelope),
        (status = 500, body = crate::error::ErrorEnvelope),
        (status = 503, body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn search(
    State(state): State<AppState>,
    RawQuery(raw_query): RawQuery,
) -> ApiResult<Json<DeviceListResponse>> {
    let (query, page_size) = parse_search_query(raw_query.as_deref())?;

    let forwarded = forwarded_query(query.as_deref(), page_size);
    let (Json(smartphones), Json(cameras)) = tokio::try_join!(
        catalog::list_devices(State(state.clone()), RawQuery(Some(forwarded.clone()))),
        cameras::list_cameras(State(state.clone()), RawQuery(Some(forwarded))),
    )?;

    let mut items = smartphones.items;
    for camera in cameras.items {
        items.push(camera_summary(camera)?);
    }
    if query.is_none() {
        items.sort_by(|left, right| right.release_date.cmp(&left.release_date));
    }
    items.truncate(page_size as usize);

    let total = smartphones.pagination.total + cameras.pagination.total;
    Ok(Json(DeviceListResponse {
        items,
        pagination: Pagination {
            page: 1,
            page_size,
            total,
            total_pages: total.div_ceil(u64::from(page_size)),
        },
    }))
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(untagged)]
pub(crate) enum ResolvedComparison {
    Smartphone(ComparisonResponse),
    Camera(CameraComparisonResponse),
}

/// 비교 URL의 식별자가 스마트폰인지 카메라인지 API가 가려서 해당 비교를 준다.
/// 카메라 기기는 `releaseMonth` 필드로 구분된다.
#[utoipa::path(
    get,
    path = "/api/v1/comparisons/resolved",
    tag = "catalog",
    params(("identifiers" = Vec<String>, Query, max_items = 3, min_items = 1)),
    responses(
        (status = 200, body = ResolvedComparison),
        (status = 400, body = crate::error::ErrorEnvelope),
        (status = 404, description = "Not all identifiers resolve within one category", body = crate::error::ErrorEnvelope),
        (status = 500, body = crate::error::ErrorEnvelope),
        (status = 503, body = crate::error::ErrorEnvelope)
    )
)]
pub(crate) async fn resolve_comparison(
    State(state): State<AppState>,
    RawQuery(raw_query): RawQuery,
) -> ApiResult<Json<ResolvedComparison>> {
    match catalog::get_comparison(State(state.clone()), RawQuery(raw_query.clone())).await {
        Ok(Json(comparison)) => Ok(Json(ResolvedComparison::Smartphone(comparison))),
        Err(AppError::NotFound) => {
            let Json(comparison) =
                cameras::compare_cameras(State(state), RawQuery(raw_query)).await?;
            Ok(Json(ResolvedComparison::Camera(comparison)))
        }
        Err(error) => Err(error),
    }
}

fn forwarded_query(query: Option<&str>, page_size: u32) -> String {
    let mut forwarded = url::form_urlencoded::Serializer::new(String::new());
    if let Some(query) = query {
        forwarded.append_pair("q", query);
    }
    forwarded.append_pair("page_size", &page_size.to_string());
    forwarded.finish()
}

fn parse_search_query(raw_query: Option<&str>) -> Result<(Option<String>, u32), AppError> {
    let mut query = None;
    let mut page_size = DEFAULT_PAGE_SIZE;
    let pairs = url::form_urlencoded::parse(raw_query.unwrap_or_default().as_bytes());
    for (key, value) in pairs {
        match key.as_ref() {
            "q" => {
                let value = value.trim();
                query = (!value.is_empty()).then(|| value.to_owned());
            }
            "page_size" => {
                page_size = value
                    .parse::<u32>()
                    .ok()
                    .filter(|size| (1..=MAX_PAGE_SIZE).contains(size))
                    .ok_or_else(|| {
                        AppError::Validation(format!("page_size must be 1 to {MAX_PAGE_SIZE}"))
                    })?;
            }
            _ => {
                return Err(AppError::Validation(format!(
                    "unknown query parameter: {key}"
                )));
            }
        }
    }
    Ok((query, page_size))
}

fn camera_summary(camera: CameraResponse) -> Result<DeviceSummary, AppError> {
    let release_date =
        NaiveDate::parse_from_str(&format!("{}-01", camera.release_month), "%Y-%m-%d")
            .map_err(|_| AppError::Internal)?;
    Ok(DeviceSummary {
        id: camera.id,
        slug: camera.slug,
        category: camera.category.to_owned(),
        brand: camera.brand,
        brand_slug: camera.brand_slug,
        name: camera.name,
        release_date,
        market_code: CAMERA_MARKET_CODE.to_owned(),
        aliases: Vec::new(),
        model_numbers: Vec::new(),
        image_url: None,
        image_alt: None,
        publication_status: "published".to_owned(),
    })
}
