//! 공개 API·관리자 로그인의 요청 수 제한(IP별 토큰 버킷).
//!
//! - 경로 그룹마다 따로 센다. 검색을 많이 했다고 비교가 막히지 않는다.
//! - `burst`만큼 한꺼번에 받고, 그 뒤로는 분당 `per_minute` 속도로 채워진다.
//! - FO·BO 서버의 서버 렌더링 요청(`X-Internal-Key`가 맞음)은 세지 않는다. FO 서버 IP 하나로
//!   모이므로 포함하면 사이트 전체가 막힌다.
//! - `RATE_LIMIT_MODE`: `off`(안 셈), `log`(기본, 초과를 기록만), `enforce`(429 + Retry-After).
//! - 카운트는 프로세스 메모리에 둔다. API를 여러 대 띄우면 실제 한도는 대수만큼 늘어난다.
//!
//! 정책과 수치의 근거는 docs/rate-limiting.md.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::{MatchedPath, Request, State};
use axum::http::header::RETRY_AFTER;
use axum::http::{HeaderMap, HeaderValue, Method};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};

use crate::client_ip::{client_ip, limit_key};
use crate::config::RateLimitMode;
use crate::error::AppError;
use crate::state::AppState;

/// FO·BO 서버가 싣는 내부 호출 헤더(`INTERNAL_API_KEY`).
pub const INTERNAL_KEY_HEADER: &str = "x-internal-key";

/// 버킷이 가득 찬 뒤로 이만큼 지나면 메모리에서 지운다(가득 찬 버킷은 없는 것과 같다).
const SWEEP_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LimitGroup {
    /// 헤더 검색. 처음 치는 검색어만 온다(FO가 5분 캐시). 한글 조합 중간 상태를 고려해 burst를 넉넉히.
    Search,
    /// 비교 URL의 기기 해석. 처음 여는 비교만 온다.
    Comparison,
    /// 인기 목록. 브라우저·FO 캐시로 사용자당 약 5분에 1회.
    Popular,
    /// FO 브라우저가 쓰지 않는 공개 조회. 카탈로그를 통째로 받아 가는 통로라 엄격하게.
    Catalog,
    /// 선택 기록(POST). 캐시되지 않고, 인기 순위 조작을 막는다.
    DeviceSelection,
    /// 404 경로 기록(POST).
    RouteMiss,
    /// 관리자 로그인. 실패 횟수 제한(admin_auth::service)과 별도로 빠른 대입을 막는다.
    AdminLogin,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quota {
    pub per_minute: f64,
    pub burst: f64,
}

impl LimitGroup {
    /// 경로 템플릿(MatchedPath)과 메서드로 그룹을 고른다. 목록에 없으면 제한하지 않는다.
    pub fn of(method: &Method, matched_path: &str) -> Option<Self> {
        let read = matches!(*method, Method::GET | Method::HEAD);
        let group = match (read, *method == Method::POST, matched_path) {
            (true, _, "/api/v1/search") => Self::Search,
            (true, _, "/api/v1/comparisons/resolved") => Self::Comparison,
            (true, _, "/api/v1/popular-devices") => Self::Popular,
            (
                true,
                _,
                "/api/v1/devices"
                | "/api/v1/devices/{identifier}"
                | "/api/v1/comparisons"
                | "/api/v1/cameras"
                | "/api/v1/cameras/comparisons"
                | "/api/v1/catalog/schema"
                | "/api/v1/home",
            ) => Self::Catalog,
            (_, true, "/api/v1/device-selections") => Self::DeviceSelection,
            (_, true, "/api/v1/route-misses") => Self::RouteMiss,
            (_, true, "/api/v1/admin/auth/login") => Self::AdminLogin,
            _ => return None,
        };
        Some(group)
    }

    pub const fn quota(self) -> Quota {
        let (per_minute, burst) = match self {
            Self::Search => (20.0, 20.0),
            Self::Comparison => (20.0, 10.0),
            Self::Popular => (10.0, 5.0),
            Self::Catalog => (10.0, 5.0),
            Self::DeviceSelection => (10.0, 5.0),
            Self::RouteMiss => (5.0, 3.0),
            Self::AdminLogin => (10.0, 5.0),
        };
        Quota { per_minute, burst }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Search => "search",
            Self::Comparison => "comparison",
            Self::Popular => "popular",
            Self::Catalog => "catalog",
            Self::DeviceSelection => "device_selection",
            Self::RouteMiss => "route_miss",
            Self::AdminLogin => "admin_login",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Allowed,
    /// 다음 요청이 허용되기까지 남은 초(올림).
    Limited {
        retry_after_secs: u64,
    },
}

struct Bucket {
    tokens: f64,
    updated: Instant,
}

struct Buckets {
    by_key: HashMap<(LimitGroup, IpAddr), Bucket>,
    last_sweep: Instant,
}

pub struct RateLimiter {
    buckets: Mutex<Buckets>,
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self {
            buckets: Mutex::new(Buckets {
                by_key: HashMap::new(),
                last_sweep: Instant::now(),
            }),
        }
    }
}

impl RateLimiter {
    /// 토큰 하나를 쓴다. `key`는 client_ip::limit_key로 묶은 IP.
    pub fn check(&self, group: LimitGroup, key: IpAddr, now: Instant) -> Decision {
        let Quota { per_minute, burst } = group.quota();
        let per_second = per_minute / 60.0;
        let mut buckets = self
            .buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if now.saturating_duration_since(buckets.last_sweep) >= SWEEP_INTERVAL {
            buckets.by_key.retain(|(group, _), bucket| {
                let Quota { per_minute, burst } = group.quota();
                let full_after = Duration::from_secs_f64(burst / (per_minute / 60.0));
                now.saturating_duration_since(bucket.updated) < full_after
            });
            buckets.last_sweep = now;
        }

        let bucket = buckets.by_key.entry((group, key)).or_insert(Bucket {
            tokens: burst,
            updated: now,
        });
        let elapsed = now.saturating_duration_since(bucket.updated).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * per_second).min(burst);
        bucket.updated = now;

        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            Decision::Allowed
        } else {
            let retry_after_secs = ((1.0 - bucket.tokens) / per_second).ceil().max(1.0) as u64;
            Decision::Limited { retry_after_secs }
        }
    }
}

pub async fn limit_requests(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let traffic = &state.settings.traffic;
    if traffic.rate_limit_mode == RateLimitMode::Off {
        return next.run(request).await;
    }
    let Some(group) = request
        .extensions()
        .get::<MatchedPath>()
        .and_then(|path| LimitGroup::of(request.method(), path.as_str()))
    else {
        return next.run(request).await;
    };
    if is_internal(request.headers(), traffic.internal_api_key.as_deref()) {
        return next.run(request).await;
    }
    let Some(ip) = client_ip(
        request.headers(),
        request.extensions(),
        traffic.client_ip_header.as_deref(),
    ) else {
        // 연결 주소조차 없으면(테스트의 oneshot 등) 누구인지 몰라 세지 않는다.
        return next.run(request).await;
    };

    let key = limit_key(ip);
    let Decision::Limited { retry_after_secs } =
        state.rate_limiter.check(group, key, Instant::now())
    else {
        return next.run(request).await;
    };

    if traffic.rate_limit_mode == RateLimitMode::Log {
        tracing::warn!(group = group.name(), client = %key, "rate limit exceeded (log only)");
        return next.run(request).await;
    }
    tracing::warn!(group = group.name(), client = %key, retry_after_secs, "rate limited");
    let mut response = AppError::RateLimited.into_response();
    response
        .headers_mut()
        .insert(RETRY_AFTER, HeaderValue::from(retry_after_secs));
    response
}

/// 비교 시간으로 키가 드러나지 않게 해시끼리 비교한다.
fn is_internal(headers: &HeaderMap, expected: Option<&str>) -> bool {
    let Some(expected) = expected else {
        return false;
    };
    headers
        .get(INTERNAL_KEY_HEADER)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|given| Sha256::digest(given) == Sha256::digest(expected))
}

#[cfg(test)]
mod tests {
    use super::*;

    const IP: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(203, 0, 113, 7));
    const OTHER_IP: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(203, 0, 113, 8));

    #[test]
    fn burst_then_refill_at_the_per_minute_rate() {
        let limiter = RateLimiter::default();
        let start = Instant::now();
        // Search: 순간 20, 분당 20(3초에 1개)
        for _ in 0..20 {
            assert_eq!(
                limiter.check(LimitGroup::Search, IP, start),
                Decision::Allowed
            );
        }
        assert_eq!(
            limiter.check(LimitGroup::Search, IP, start),
            Decision::Limited {
                retry_after_secs: 3
            }
        );
        // 3초 뒤 1개 채워짐
        let later = start + Duration::from_secs(3);
        assert_eq!(
            limiter.check(LimitGroup::Search, IP, later),
            Decision::Allowed
        );
        assert!(matches!(
            limiter.check(LimitGroup::Search, IP, later),
            Decision::Limited { .. }
        ));
    }

    #[test]
    fn groups_and_clients_are_counted_separately() {
        let limiter = RateLimiter::default();
        let now = Instant::now();
        for _ in 0..5 {
            assert_eq!(
                limiter.check(LimitGroup::Catalog, IP, now),
                Decision::Allowed
            );
        }
        assert!(matches!(
            limiter.check(LimitGroup::Catalog, IP, now),
            Decision::Limited { .. }
        ));
        // 다른 그룹, 다른 클라이언트는 영향 없음
        assert_eq!(
            limiter.check(LimitGroup::Search, IP, now),
            Decision::Allowed
        );
        assert_eq!(
            limiter.check(LimitGroup::Catalog, OTHER_IP, now),
            Decision::Allowed
        );
    }

    #[test]
    fn full_buckets_are_swept() {
        let limiter = RateLimiter::default();
        let start = Instant::now();
        limiter.check(LimitGroup::Catalog, IP, start);
        // Catalog는 5개를 분당 10개로 채우므로 30초면 가득 참. 정리 주기(60초) 뒤 확인.
        limiter.check(
            LimitGroup::Search,
            OTHER_IP,
            start + Duration::from_secs(61),
        );
        let buckets = limiter.buckets.lock().unwrap();
        assert!(!buckets.by_key.contains_key(&(LimitGroup::Catalog, IP)));
        assert!(buckets.by_key.contains_key(&(LimitGroup::Search, OTHER_IP)));
    }

    #[test]
    fn groups_follow_method_and_path_template() {
        assert_eq!(
            LimitGroup::of(&Method::GET, "/api/v1/search"),
            Some(LimitGroup::Search)
        );
        assert_eq!(
            LimitGroup::of(&Method::GET, "/api/v1/devices/{identifier}"),
            Some(LimitGroup::Catalog)
        );
        assert_eq!(
            LimitGroup::of(&Method::POST, "/api/v1/admin/auth/login"),
            Some(LimitGroup::AdminLogin)
        );
        // 같은 경로라도 관리자 변경(POST)은 제한하지 않음
        assert_eq!(LimitGroup::of(&Method::POST, "/api/v1/devices"), None);
        assert_eq!(LimitGroup::of(&Method::GET, "/api/v1/admin/devices"), None);
        assert_eq!(LimitGroup::of(&Method::GET, "/health"), None);
    }

    #[test]
    fn internal_key_must_match_exactly() {
        let mut headers = HeaderMap::new();
        assert!(!is_internal(&headers, Some("secret")));
        headers.insert(INTERNAL_KEY_HEADER, HeaderValue::from_static("secret"));
        assert!(is_internal(&headers, Some("secret")));
        assert!(!is_internal(&headers, Some("other")));
        // 키를 설정하지 않았으면 아무도 내부 호출이 아니다
        assert!(!is_internal(&headers, None));
    }
}
