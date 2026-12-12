# 캐싱 정책

API·FO·BO 전체의 캐시 계층과 값, 관리자 수정이 화면에 보이기까지 걸리는 시간을 정리한다.
값을 바꾸면 이 문서와 [반영 시간](#관리자-수정이-보이기까지)을 함께 맞춘다.

## 원칙

- **공개 카탈로그만 캐시한다.** 인증 없이 보고, 응답이 요청자와 무관한 GET만 캐시를 허용한다.
- **관리자·인증·수집(POST)·오류 응답은 어디에도 저장하지 않는다**(`no-store`).
- **틀려도 안전한 쪽으로 정한다.** 캐시 허용은 명시적인 목록이라, 새 공개 조회를 목록에 넣지 않으면 `no-store`가 된다.
- **계층이 겹치면 오래됨도 더해진다.** 계층마다 값을 정할 때 전체 반영 시간을 같이 본다.

## 계층

```
FO 브라우저:  TanStack Query(탭 메모리) → 브라우저 HTTP 캐시 → [CDN] → API → (메모리 캐시) → DB
FO 서버 렌더링: Next fetch 캐시(revalidate 60초) → API(내부 주소) → DB
BO:          캐시 없음(브라우저·서버 모두 no-store) → API → DB
```

| 계층 | 위치 | 대상 | 범위 |
|---|---|---|---|
| TanStack Query | FO `src/features/devices/api/queries.ts` | 검색·인기 목록·비교 기기 | 탭 하나, 새로고침하면 사라짐 |
| 브라우저 HTTP 캐시 | API `Cache-Control`의 `max-age` | 공개 카탈로그 GET | 브라우저 하나, 탭·새로고침과 무관 |
| CDN | API `Cache-Control`의 `s-maxage` | 공개 카탈로그 GET | 모든 사용자 공유(CDN을 둘 때) |
| API 메모리 캐시 | API `src/routes/popularity.rs` | 인기 기기 | API 프로세스 하나 |
| Next fetch 캐시 | FO `src/server/api/client.ts` | FO 서버 렌더링의 GET | FO 서버 |

## 1. API 응답 `Cache-Control`

`src/cache_control.rs`. 핸들러가 직접 `Cache-Control`을 정하면 그 값을 쓴다.
성공(2xx)한 GET·HEAD이면서 경로 템플릿이 아래 목록에 있을 때만 캐시를 허용한다.

| 정책 | 경로 | 값 |
|---|---|---|
| `CATALOG` | `search`, `comparisons/resolved`, `home` | `public, max-age=60, s-maxage=300, stale-while-revalidate=60` |
| `POPULAR` | `popular-devices` | `public, max-age=300, s-maxage=300, stale-while-revalidate=60` |
| `NO_STORE` | 그 밖의 모든 응답(관리자·인증·POST·오류·404·408·Swagger) | `no-store` |

- `max-age`: 브라우저가 다시 묻지 않는 시간. `s-maxage`: CDN이 저장하는 시간.
- `stale-while-revalidate=60`: 만료 뒤 1분까지는 저장된 응답을 먼저 주고 뒤에서 새로 받는다.
  - 이 값을 길게 두면 한산한 경로에서 그만큼 오래된 응답이 나간다. 예를 들어 600이면 CDN에서 최대 15분 된 응답이 나갈 수 있다.
- CORS 레이어가 `Vary: Origin`을 붙인다. CDN은 FO 브라우저 요청과 출처가 없는 요청을 따로 저장한다.
- 공개 404는 캐시하지 않는다. 효과가 작고, 일시적인 오류와 섞일 수 있다.
- CDN은 응답에 `Age` 헤더를 붙여야 한다. 그래야 브라우저가 CDN에서 이미 오래된 응답을 다시 `max-age`만큼 쓰지 않는다. 주요 CDN은 기본으로 붙인다.

## 2. API 메모리 캐시

| 대상 | TTL | 무효화 |
|---|---|---|
| `popular-devices` | 5분 | TTL만(일 단위 집계라 즉시 반영 불필요) |

검색·비교는 메모리 캐시를 두지 않는다. 검색어 종류가 무한해 크기 제한과 관리자 수정 시 무효화가 필요하다. CDN 없이 운영하면서 DB 부하가 문제가 될 때 검토한다.

## 3. FO 브라우저: TanStack Query

`src/shared/api/query-client.tsx`(기본값), `src/features/devices/api/queries.ts`(조회별 값).

| 조회 | 쿼리 키 | `staleTime` | `gcTime` |
|---|---|---|---|
| 인기 목록 `GET /api/v1/popular-devices` | `["devices", "search", ""]` | 5분 | 30분 |
| 검색 `GET /api/v1/search?q=` | `["devices", "search", 검색어(trim)]` | 5분 | 10분 |
| 비교 기기 `GET /api/v1/comparisons/resolved` | `["comparisons", "resolved", ...식별자]` | 5분 | 30분 |

- `staleTime`: 이 시간 안에는 같은 키를 다시 요청하지 않는다. `gcTime`: 화면에서 안 쓰는 결과를 메모리에 남겨 두는 시간.
- `staleTime`은 HTTP 캐시 위에 더해지므로 5분을 넘기지 않는다.
- 기본값:
  - 창 포커스 때 다시 요청하지 않는다.
  - 재시도는 네트워크 오류·5xx만 1회 한다. 4xx는 재시도하지 않는다(요청 수 제한의 429에서 요청이 불어나지 않게).
- 검색은 300ms debounce 뒤의 정규화한 검색어만 키로 쓴다. 정규화는 대소문자·연속 공백을 합치고, 끝에 붙은 조합 중인 한글 자모를 뗀다(`갤ㄹ` → `갤`, `ㄱ` → 인기 목록). 새 검색어를 받는 동안에는 이전 결과를 보여준다.
- 비교 기기에서 404(한 카테고리로 해석되지 않음)는 빈 결과로 캐시한다. 그 밖의 실패는 캐시하지 않는다.
- 선택 기록·404 경로 기록(POST)은 `keepalive` 단발 전송이라 쿼리 캐시를 쓰지 않는다.

## 4. FO 서버 렌더링: Next fetch 캐시

`src/server/api/client.ts`. 서버 GET은 `next: { revalidate: 60 }`이고, 내부 주소(`API_BASE_URL`)로 API를 부른다.

- 60초가 지난 뒤 첫 요청은 저장된 결과를 받고, 뒤에서 새로 받는다. 한산한 페이지는 첫 방문 한 번만 오래된 내용을 볼 수 있다.
- API의 `Cache-Control`은 이 캐시에 영향을 주지 않는다. Next가 `revalidate` 값을 따른다.

페이지 HTML은 페이지마다 다르다.

- **홈(`/`)**: 요청 때마다 렌더링한다(`page.tsx`의 `connection()`). 빌드 때 미리 만들면 `next build`가 API를 불러서, 빌드 환경이 API에 닿아야 하고 API보다 먼저 배포할 수 없기 때문이다. API 응답은 위 fetch 캐시(60초)를 쓰므로 요청마다 API를 부르지는 않는다. 대신 다음을 감수한다.
  - 요청마다 서버가 React 렌더링을 한다(CPU·응답 시간이 조금 늘어난다).
  - HTML에 `Cache-Control: private, no-store`가 붙어 FO 앞에 CDN을 둬도 홈 HTML은 캐시되지 않는다.
  - 새로 뜬 FO 인스턴스는 fetch 캐시가 비어 있다. 그때 API가 죽어 있으면 홈이 오류 화면이 된다(이미 떠 있던 인스턴스는 저장된 응답을 계속 쓴다).
- **비교 페이지(`/[comparison]`)**: 경로별로 첫 요청 때 만들어 저장하고 60초가 지나면 다시 만든다(ISR). 빌드 때는 만들지 않는다.

트래픽이 커지거나 FO 앞에 CDN을 두어 홈 HTML도 캐시하고 싶어지면, `connection()`을 빼서 빌드 때 미리 만들게 되돌린다. 그러면 FO 빌드 환경에 운영 API 주소(`API_BASE_URL`)와 `INTERNAL_API_KEY`를 넣고, API가 먼저 배포돼 있어야 한다.

## 5. BO: 캐시 없음

- 브라우저: `lib/api/browser.ts`의 `adminFetch`가 모든 요청을 `cache: "no-store"`로 보낸다.
- 서버 렌더링: `lib/api/client.ts`의 `apiFetch`가 모든 조회를 `cache: "no-store"`로 보낸다.
- API: 관리자 응답은 `no-store`다.
- 방금 저장한 내용이 바로 보여야 하고, 관리자 데이터가 공유 캐시에 남으면 안 되기 때문이다.

## 관리자 수정이 보이기까지

BO에서 사양을 고친 뒤 FO에 보이기까지의 최악값이다. 보통은 이보다 훨씬 짧다.

| 화면 | CDN 없음 | CDN 있음 | 내역 |
|---|---|---|---|
| FO 홈 | 약 1분 | 약 1분 | Next fetch 60초(HTML은 요청 때 렌더링, CDN이 캐시하지 않음) |
| FO 비교 페이지 첫 화면 | 약 1분 | 페이지 HTML 캐시에 따라 다름 | Next fetch·ISR 60초 |
| FO 검색·비교 바(새 탭·새로고침) | 약 2분 | 약 6분 | 브라우저 1분 + swr 1분 / CDN 5분 + swr 1분 |
| FO 검색·비교 바(같은 탭을 계속 쓰는 중) | 약 7분 | 약 11분 | 위 값 + TanStack Query 5분 |
| 인기 목록 | 약 16분 | 약 16분 | API 메모리 5분 + HTTP 캐시 5분 + swr 1분 + TanStack Query 5분 |

더 빨라야 하면 다음 순서로 줄인다.

1. CDN 캐시 비우기(purge)를 관리자 저장에 연결한다.
2. TanStack Query `staleTime`을 줄인다.
3. `s-maxage`를 줄인다.

## 값을 바꾸거나 경로를 추가할 때

- **새 공개 GET:** 인증 없이 보고 응답이 요청자와 무관할 때만 `src/cache_control.rs`의 `CATALOG_PATHS`·`POPULAR_PATHS`에 넣는다. `tests/cache_control.rs`에도 추가한다.
- **응답이 요청자에 따라 달라지는 조회**(로그인 상태, 쿠키, 지역 등): 목록에 넣지 않는다.
- **계층 하나의 값을 바꿀 때:** [반영 시간](#관리자-수정이-보이기까지) 표를 다시 계산한다.
- **FO에 새 브라우저 조회를 추가할 때:** `queries.ts`에 키와 `staleTime`을 정한다. 기본값(1분)을 그대로 쓰지 않는다.

## 아직 하지 않은 것

- **CDN 구성:** 지금은 API 앞에 CDN이 없다. 붙이면 `s-maxage`가 효과를 낸다.
  - BO가 브라우저에서 공개 조회 경로를 부르게 되면 CDN 캐시를 받을 수 있다. 지금 BO 조회는 모두 관리자 경로라 `no-store`다.
- **FO 페이지 HTML의 CDN 캐시:** Next는 정적 재생성(ISR) 페이지의 `stale-while-revalidate`를 `expireTime`(기본 1년)으로 계산한다. FO 앞에 직접 CDN을 둔다면 `next.config`의 `expireTime`을 짧게 정한다. 비교 페이지가 해당하고, 홈은 요청 때 렌더링이라 CDN이 캐시하지 않는다([4절](#4-fo-서버-렌더링-next-fetch-캐시)).
- **`stale-if-error`:** API·DB 장애 때 CDN이 저장된 응답을 주게 하는 지시. CDN을 정한 뒤 지원 여부를 보고 추가한다.
- **요청 수 제한:** [요청 수 제한 정책](rate-limiting.md). 캐시가 응답한 요청은 API에 오지 않으므로 API의 제한은 캐시를 비껴가는 요청(새 검색어·쿼리 파라미터, 수집 POST)에 걸린다.
