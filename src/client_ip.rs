//! 요청을 보낸 클라이언트의 IP. 로그인 시도 제한·접속기록·감사 기록·요청 수 제한이 같은 규칙을 쓴다.
//!
//! - `CLIENT_IP_HEADER`가 설정돼 있으면 그 헤더(앞단 프록시가 항상 덮어쓰는 헤더)를 믿는다.
//!   값이 IP 형식이 아니면 버린다(집계 키가 오염되지 않게).
//! - 없으면 TCP 연결 주소.
//! - 브라우저가 넣을 수 있는 `X-Forwarded-For`는 보지 않는다.

use std::net::{IpAddr, Ipv6Addr, SocketAddr};

use axum::extract::ConnectInfo;
use axum::http::{Extensions, HeaderMap};

pub fn client_ip(
    headers: &HeaderMap,
    extensions: &Extensions,
    trusted_header: Option<&str>,
) -> Option<IpAddr> {
    trusted_header
        .and_then(|name| headers.get(name))
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<IpAddr>().ok())
        .or_else(|| {
            extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|ConnectInfo(addr)| addr.ip())
        })
        .map(|ip| ip.to_canonical())
}

/// 요청 수 제한의 집계 단위. IPv4는 주소 하나, IPv6는 /64 대역.
/// IPv6는 사용자 하나가 /64 안의 주소를 마음대로 바꿀 수 있어 주소 단위로 세면 쉽게 우회된다.
pub fn limit_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) => {
            let prefix = u128::from(v6) & (u128::MAX << 64);
            IpAddr::V6(Ipv6Addr::from(prefix))
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    #[test]
    fn trusted_header_wins_over_connection_address() {
        let mut headers = HeaderMap::new();
        headers.insert("x-real-ip", HeaderValue::from_static("203.0.113.7"));
        let mut extensions = Extensions::new();
        extensions.insert(ConnectInfo(SocketAddr::from(([10, 0, 0, 1], 9000))));

        assert_eq!(
            client_ip(&headers, &extensions, Some("x-real-ip")),
            Some(IpAddr::from([203, 0, 113, 7]))
        );
        // 헤더를 믿도록 설정하지 않았으면 연결 주소
        assert_eq!(
            client_ip(&headers, &extensions, None),
            Some(IpAddr::from([10, 0, 0, 1]))
        );
    }

    #[test]
    fn malformed_header_falls_back_to_connection_address() {
        let mut headers = HeaderMap::new();
        // X-Forwarded-For 형식(목록)은 IP가 아니다
        headers.insert(
            "x-real-ip",
            HeaderValue::from_static("203.0.113.7, 10.0.0.2"),
        );
        let mut extensions = Extensions::new();
        extensions.insert(ConnectInfo(SocketAddr::from(([10, 0, 0, 1], 9000))));

        assert_eq!(
            client_ip(&headers, &extensions, Some("x-real-ip")),
            Some(IpAddr::from([10, 0, 0, 1]))
        );
    }

    #[test]
    fn ipv4_mapped_ipv6_is_treated_as_ipv4() {
        let mut headers = HeaderMap::new();
        headers.insert("x-real-ip", HeaderValue::from_static("::ffff:203.0.113.7"));
        assert_eq!(
            client_ip(&headers, &Extensions::new(), Some("x-real-ip")),
            Some(IpAddr::from([203, 0, 113, 7]))
        );
    }

    #[test]
    fn ipv6_is_grouped_by_64_prefix() {
        let a: IpAddr = "2001:db8:1:2:aaaa::1".parse().unwrap();
        let b: IpAddr = "2001:db8:1:2:ffff::9".parse().unwrap();
        let other: IpAddr = "2001:db8:1:3::1".parse().unwrap();
        assert_eq!(limit_key(a), limit_key(b));
        assert_ne!(limit_key(a), limit_key(other));
        assert_eq!(limit_key(a), "2001:db8:1:2::".parse::<IpAddr>().unwrap());

        let v4 = IpAddr::from([203, 0, 113, 7]);
        assert_eq!(limit_key(v4), v4);
    }
}
