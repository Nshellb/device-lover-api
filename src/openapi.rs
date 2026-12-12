#[derive(utoipa::OpenApi)]
#[openapi(
    paths(
        crate::routes::health::health,
        crate::routes::admin_auth::login,
        crate::routes::admin_auth::refresh,
        crate::routes::admin_auth::refresh_redirect,
        crate::routes::admin_auth::logout,
        crate::routes::admin_auth::me,
        crate::routes::admin_auth::change_password,
        crate::routes::admin_accounts::list_accounts,
        crate::routes::admin_accounts::create_account,
        crate::routes::admin_accounts::update_account,
        crate::routes::admin_accounts::reset_password,
        crate::routes::admin_accounts::unlock_account,
        crate::routes::admin_accounts::disable_account,
        crate::routes::admin_accounts::enable_account,
        crate::routes::admin_accounts::list_audit_events,
        crate::routes::cameras::list_admin_cameras,
        crate::routes::cameras::create_camera,
        crate::routes::cameras::update_camera,
        crate::routes::cameras::get_admin_camera_by_id,
        crate::routes::brands::list_brands,
        crate::routes::brands::create_brand,
        crate::routes::brands::get_brand,
        crate::routes::brands::update_brand,
        crate::routes::brands::delete_brand,
        crate::routes::software_versions::list_software_versions,
        crate::routes::software_versions::create_software_version,
        crate::routes::software_versions::get_software_version,
        crate::routes::software_versions::update_software_version,
        crate::routes::software_versions::delete_software_version,
        crate::routes::wireless_technologies::list_wireless_technologies,
        crate::routes::wireless_technologies::create_wireless_technology,
        crate::routes::wireless_technologies::get_wireless_technology,
        crate::routes::wireless_technologies::update_wireless_technology,
        crate::routes::wireless_technologies::delete_wireless_technology,
        crate::routes::search::search,
        crate::routes::search::resolve_comparison,
        crate::routes::catalog::get_home,
        crate::routes::catalog::list_admin_devices,
        crate::routes::catalog::list_admin_device_brands,
        crate::routes::catalog::get_admin_device,
        crate::routes::catalog::get_admin_device_by_slug,
        crate::routes::catalog::create_device,
        crate::routes::catalog::update_device,
        crate::routes::route_misses::record_route_miss,
        crate::routes::route_misses::list_route_miss_summaries,
        crate::routes::popularity::record_device_selection,
        crate::routes::popularity::list_popular_devices,
    ),
    components(schemas(
        crate::routes::health::HealthResponse,
        crate::dto::AdminLoginRequest,
        crate::dto::AdminChangePasswordRequest,
        crate::dto::AdminSessionResponse,
        crate::dto::AdminMeResponse,
        crate::admin_auth::AdminRole,
        crate::dto::AdminAccountStatus,
        crate::dto::AdminAccountResponse,
        crate::dto::CreateAdminAccountRequest,
        crate::dto::CreatedAdminAccountResponse,
        crate::dto::UpdateAdminAccountRequest,
        crate::dto::ResetAdminPasswordResponse,
        crate::dto::AdminAuditEventResponse,
        crate::dto::CameraResponse,
        crate::dto::CameraListResponse,
        crate::dto::CameraComparisonResponse,
        crate::dto::CameraWriteRequest,
        crate::dto::AdminBrand,
        crate::dto::BrandInput,
        crate::dto::AdminSoftwareVersion,
        crate::dto::SoftwareVersionInput,
        crate::dto::AdminWirelessTechnology,
        crate::dto::WirelessTechnologyInput,
        crate::error::ErrorEnvelope,
        crate::dto::CatalogBrand,
        crate::dto::DeviceSummary,
        crate::dto::DeviceDetail,
        crate::dto::DeviceConfiguration,
        crate::dto::DeviceDimension,
        crate::dto::DimensionInput,
        crate::dto::DeviceMaterial,
        crate::dto::DevicePower,
        crate::dto::DeviceSoftware,
        crate::dto::SoftwareInput,
        crate::dto::DeviceColor,
        crate::dto::DeviceSource,
        crate::dto::SpecValue,
        crate::dto::Pagination,
        crate::dto::DeviceListResponse,
        crate::dto::ComparisonResponse,
        crate::dto::HomeResponse,
        crate::dto::DeviceWriteRequest,
        crate::dto::SpecInput,
        crate::dto::AliasInput,
        crate::dto::SourceInput,
        crate::dto::ConfigurationInput,
        crate::dto::ColorInput,
        crate::dto::AliasDetail,
        crate::dto::RouteMissCreateRequest,
        crate::dto::RouteMissSummary,
        crate::dto::RouteMissSummaryResponse,
        crate::dto::DeviceSelectionRequest,
        crate::dto::PopularDeviceSummary,
        crate::dto::PopularDevicesResponse,
    )),
    tags(
        (name = "health", description = "Service health"),
        (name = "admin-accounts", description = "BO admin account management (owner only)"),
        (name = "admin-auth", description = "BO admin authentication (access token 15m, rotating refresh token)"),
        (name = "catalog", description = "Public device catalog"),
        (name = "analytics", description = "Privacy-limited product analytics collection"),
        (name = "admin", description = "BO admin API — requires an admin access token (admin_bearer, or the bo_at cookie from a browser)"),
    ),
    modifiers(&AdminBearerScheme)
)]
pub struct ApiDoc;

struct AdminBearerScheme;

impl utoipa::Modify for AdminBearerScheme {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        use utoipa::openapi::security::{
            ApiKey, ApiKeyValue, HttpAuthScheme, HttpBuilder, SecurityScheme,
        };

        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "admin_bearer",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .bearer_format("JWT")
                    .build(),
            ),
        );
        // BO 화면(브라우저)은 로그인 때 API가 심은 httpOnly 쿠키로 인증한다.
        components.add_security_scheme(
            "admin_cookie",
            SecurityScheme::ApiKey(ApiKey::Cookie(ApiKeyValue::new("bo_at"))),
        );
    }
}
