# device-lover-api

Rust/Axum + PostgreSQL 기반 API. health, 공개 기기 카탈로그 조회 API와 BO 관리자 API를 제공한다.

운영 배포(API·FO·BO 환경변수, 호환 규칙, 무중단 배포, 되돌리기, 배포 후 확인)는 [배포 가이드](docs/deployment.md)를 본다. 시작할 때의 마이그레이션은 DB에 더 새 마이그레이션이 있어도 실패하지 않아 이전 이미지로 되돌릴 수 있다. release 빌드(Docker 이미지)는 `CORS_ALLOWED_ORIGINS`·`ADMIN_ALLOWED_ORIGINS`·`INTERNAL_API_KEY`·`ADMIN_OTP_ENCRYPTION_KEY`가 비면 시작하지 않는다.

## Docker로 실행

Docker Desktop을 실행한 뒤 이 디렉터리에서 실행한다.

```bash
docker compose up --build
```

API는 `http://localhost:4040`에서 실행된다. 앱 시작 시 PostgreSQL 연결과 SQLx migration이 자동으로 수행된다. 종료는 `Ctrl-C`, 백그라운드 컨테이너 정리는 다음 명령으로 한다.

```bash
docker compose down
```

개발 DB까지 초기화해야 할 때만 다음 명령을 사용한다. 기존 사용자와 카탈로그 데이터가 삭제된다.

```bash
docker compose down -v
```

## Rust를 직접 실행

Rust가 없다면 먼저 [rustup](https://rustup.rs)을 설치하고 새 터미널을 열거나 현재 셸에 다음을 적용한다.

```bash
source "$HOME/.cargo/env"
```

PostgreSQL 16을 먼저 실행하고 `device_lover` 데이터베이스와 사용자를 만든다. 기본 설정은 다음 환경변수와 일치해야 한다.

```bash
export DATABASE_URL='postgres://device_lover:device_lover@127.0.0.1:5432/device_lover'
export ADMIN_JWT_SECRET='local-dev-admin-secret-change-me-32b'
# OTP 비밀값 암호화 키. 디버그 빌드는 없어도 개발용 키로 뜬다(경고 로그)
export ADMIN_OTP_ENCRYPTION_KEY='local-dev-otp-encryption-key-change-me'
export HOST='127.0.0.1'
export PORT='4040'
# 브라우저가 API를 직접 부르는 FO(4000)·BO(4020) 출처. BO 쿠키가 실리려면 BO와 같은 호스트명(localhost)으로 연다
export CORS_ALLOWED_ORIGINS='http://localhost:4000,http://127.0.0.1:4000'
export ADMIN_ALLOWED_ORIGINS='http://localhost:4020'
export ADMIN_COOKIE_SECURE='false'
# 개발 전용 고정 토큰(디버그 빌드에서만 동작). 아래 "BO 관리자 인증" 참고
export ADMIN_DEV_TOKEN='dev-only-static-admin-token'
cargo run
```

앱이 시작할 때 `migrations/`의 모든 migration을 자동으로 실행한다. PostgreSQL을 Homebrew로 설치한 경우 예시는 다음과 같다.

```bash
brew install postgresql@16
brew services start postgresql@16
createuser device_lover
psql -d postgres -c "ALTER USER device_lover WITH PASSWORD 'device_lover';"
createdb -O device_lover device_lover
cargo run
```

`device_lover` 사용자가 이미 있으면 `createuser`는 건너뛴다. 로컬 PostgreSQL의 인증 설정에 따라 `DATABASE_URL`의 사용자·비밀번호를 맞춘다.

## 확인

```bash
curl http://localhost:4040/health
curl http://localhost:4040/api/v1/home
curl 'http://localhost:4040/api/v1/search?q=eos'
open http://localhost:4040/swagger-ui
```

스마트폰 카탈로그에는 초기 제품 seed가 없다. 카메라는 `0005_create_cameras.sql`에서 별도 `camera_models` 테이블을 만들고, `0006` migration에서 캐논 EOS 5D 시리즈 6종(5DS / 5DS R 포함), 6D 시리즈 2종, 10D~90D 9종을 입력한다.

BO와 FO 카메라 목록은 각각 `GET /api/v1/admin/cameras`, `GET /api/v1/cameras`에서 조회한다. `q`(최대 100자, 모델명·Canon·캐논 검색), `series`(`EOS 5D`, `EOS 6D`, `EOS x0D`), `page`(기본 1, 최대 10000), `page_size`(기본 30, 최대 100)를 지원한다. 카메라끼리의 비교는 `GET /api/v1/cameras/comparisons`를 사용한다. 스마트폰은 `device_models`, 카메라는 `camera_models`에 저장하며 두 카테고리를 한 비교 응답에 섞지 않는다.

카메라 정보는 브랜드 FK, 모델명·시리즈, 출시 월(`releaseMonth`, `YYYY-MM`), 센서 형식·유효 화소·이미지 프로세서·렌즈 마운트·최대 연사와 조건·동영상 사양·본체 무게를 저장한다. 출시 월은 Canon Camera Museum의 출시 월이며 한국 출시일을 뜻하지 않는다. 무게는 배터리·메모리 카드·렌즈를 제외한 본체 기준이다. 출처 URL·제목·확인 시각을 함께 보관하며, BO에서 공식 출처 링크를 확인할 수 있다. [캐논 카메라 데이터와 출처](docs/canon-cameras.md)에 모델별 값과 기준을 정리했다.

FO의 잘못된 기기 경로는 `POST /api/v1/route-misses`로 수집해 `route_miss_events`에 저장한다. 요청 경로, 쿼리·프래그먼트를 제거한 유입 경로, 브라우저 언어, 화면 크기 구간과 발생 시각만 기록하며 IP나 사용자 식별자는 저장하지 않는다. `GET /api/v1/admin/route-misses?days=30&limit=50`에서 경로별 발생 횟수와 최초·최근 발생 시각을 조회할 수 있다.

검색 결과의 `기기 보기`와 `비교에 추가` 선택은 `POST /api/v1/device-selections`에서 일별 누적으로 기록한다. `GET /api/v1/popular-devices`는 최근 30일 선택 횟수를 기준으로 스마트폰 5개와 카메라 5개를 반환하며, 데이터가 부족한 자리는 카테고리별 최신 기기로 채운다. 이 응답은 API 프로세스 메모리에 5분간 캐싱한다. 검색어와 IP, 사용자 식별자는 저장하지 않는다.

- [설계 문서 · ERD · 프론트 매핑](docs/catalog-design.md)
- [PostgreSQL DDL 초안](docs/catalog-schema.sql)
- [OpenAPI 3.1 계약 초안](docs/catalog-openapi.yaml)
- [캐싱 정책(API·FO·BO 계층별 값과 수정 반영 시간)](docs/caching.md)
- [요청 수 제한 정책(그룹별 한도, 운영 전환 절차)](docs/rate-limiting.md)

현재 구현된 계약은 `/api-docs/openapi.json`, Swagger UI는 `/swagger-ui`에서 확인한다. 관리자 API 목록이 드러나므로 release 빌드(Docker 포함)에서는 기본으로 닫혀 404다. `API_DOCS_ENABLED=true`로 연다(docker-compose는 로컬용으로 열어 둠). 카탈로그 설계와 seed 준비 사항은 [설계 문서](docs/catalog-design.md)에서 확인한다.

## API 문서 공개

| 환경변수 | 필수 | 기본값 | 설명 |
|---|---|---|---|
| `API_DOCS_ENABLED` | | 개발 빌드 `true`, release 빌드 `false` | `/swagger-ui`, `/api-docs/openapi.json`을 열지. 운영에서는 비워 둔다 |

## 클라이언트 IP·요청 수 제한

| 환경변수 | 필수 | 기본값 | 설명 |
|---|---|---|---|
| `CLIENT_IP_HEADER` | 운영 ✅ | - | 클라이언트 IP 헤더(예: `x-real-ip`). 앞단 프록시가 항상 덮어쓰는 헤더만 지정한다. 헤더가 없거나 IP 형식이 아니면 TCP 연결 주소를 쓰고 경고 로그를 한 번 남긴다. `X-Forwarded-For`는 보지 않는다. release 빌드에서 비우면 시작 로그에 경고 로그인 시도 제한·접속기록·감사 기록·요청 수 제한이 함께 쓴다. 예전 이름 `ADMIN_CLIENT_IP_HEADER`도 읽는다(경고 로그) |
| `INTERNAL_API_KEY` | 운영 ✅(release 빌드는 없으면 시작 안 함) | - | FO·BO 서버가 서버 렌더링 때 `X-Internal-Key`로 싣는 값. 맞으면 요청 수 제한에서 뺀다. 32바이트 이상, FO·BO 서버의 `INTERNAL_API_KEY`와 같은 값 |
| `RATE_LIMIT_MODE` | | `log` | `off`·`log`(초과를 기록만)·`enforce`(429 + `Retry-After`). 그룹별 한도와 전환 절차는 [요청 수 제한 정책](docs/rate-limiting.md) |

## BO 관리자 인증

BO 계정은 `admin_users`를 쓴다(FO 회원 기능은 아직 없다. `users` 테이블만 남아 있다). API는 `/api/v1/admin/auth/*`, `/api/v1/admin/me`, 계정 관리(owner 전용) `/api/v1/admin/accounts/*`이며 Swagger의 `admin-auth`·`admin-accounts` 태그에서 확인한다.

| 환경변수 | 필수 | 기본값 | 설명 |
|---|---|---|---|
| `ADMIN_JWT_SECRET` | ✅ | - | AT 서명 키. 32바이트 이상 |
| `ADMIN_OTP_ENCRYPTION_KEY` | 운영 ✅ | 디버그 빌드만 개발용 키 | 2단계 인증(OTP) 비밀값 암호화 키. 32바이트 이상. release 빌드는 없으면 시작하지 않는다. **배포 사이에 바꾸지 않는다**: 바뀌거나 잃으면 등록된 OTP가 모두 풀리지 않아 `admin-recover`로 해제 후 재등록해야 한다. `ADMIN_JWT_SECRET`과 다른 값으로 둔다 |
| `ADMIN_AT_TTL_MIN` | | 15 | AT 수명(분) |
| `ADMIN_RT_IDLE_MIN` | | 120 | RT 무활동 만료(분). refresh할 때마다 연장 |
| `ADMIN_RT_ABSOLUTE_HOURS` | | 12 | RT 절대 만료(시간). 로그인 시점 기준, 연장 안 됨 |
| `ADMIN_BOOTSTRAP_LOGIN_ID` / `ADMIN_BOOTSTRAP_PASSWORD` | | - | 최초 owner 계정. 관리자가 한 명도 없을 때만 생성되고, 첫 로그인 때 비밀번호 변경이 강제된다. 생성 후에는 지운다 |
| `CORS_ALLOWED_ORIGINS` | ✅ | - | 공개 API를 부르는 FO 출처(쉼표 구분). credentials 없이 CORS만 허용 |
| `ADMIN_ALLOWED_ORIGINS` | ✅ | - | BO 출처(쉼표 구분). credentials CORS, 쿠키 인증 변경 요청의 Origin 확인(CSRF), refresh 후 돌아갈 주소 확인에 쓴다. FO 출처는 넣지 않는다 |
| `ADMIN_COOKIE_DOMAIN` | 운영 ✅ | - | 세션 쿠키 Domain. BO 서버도 쿠키를 받아야 하므로 BO와 API를 모두 덮는 가장 좁은 도메인(예: BO `bo.example.com`, API `api.bo.example.com`이면 `bo.example.com`). FO 호스트까지 덮지 않게 한다. 없으면 host-only(로컬은 둘 다 `localhost`로 열면 공유된다) |
| `ADMIN_COOKIE_SECURE` | | true | 세션 쿠키 Secure. http 로컬 개발에서만 `false` |
| `ADMIN_DEV_TOKEN` | | - | 개발 전용 고정 토큰. 디버그 빌드에서만 읽고 릴리스 빌드(Docker 포함)는 무시한다 |

세션은 API가 직접 심는 httpOnly 쿠키 `bo_at`(AT)·`bo_rt`(RT)로 유지한다(SameSite=Lax, 토큰은 응답 본문에 없음). BO 브라우저는 `credentials: "include"`로 API를 직접 부르고, BO 서버는 `bo_at`를 Bearer로 실어 서버 렌더링용 조회를 한다.

- `POST /auth/login`: 쿠키 발급. `POST /auth/refresh`: `bo_rt` 쿠키로 회전(실패하면 쿠키 삭제 후 401). `POST /auth/logout`: 세션 폐기·쿠키 삭제
- `GET /auth/refresh?return_to=<BO URL>`: 화면 이동 중 AT가 만료됐을 때 BO가 브라우저를 보내는 곳. 회전(실패하면 삭제) 후 `return_to`로 303
- 쿠키로 인증하는 변경 요청(POST·PUT·PATCH·DELETE)은 `Origin`이 `ADMIN_ALLOWED_ORIGINS`에 있어야 한다(없거나 다르면 403). `Authorization: Bearer`도 계속 받는다(스크립트·테스트용)
- `POST /auth/dev-login`(개발 전용): `Authorization: Bearer <ADMIN_DEV_TOKEN>`과 `{"loginId": "..."}`를 보내면 비밀번호 없이 그 활성 계정의 세션 쿠키를 준다. 토큰이 없으면 404. 브라우저에서는 BO 화면 콘솔에서 `fetch("http://localhost:4040/api/v1/admin/auth/dev-login", {method: "POST", credentials: "include", headers: {"content-type": "application/json", authorization: "Bearer dev-only-static-admin-token"}, body: JSON.stringify({loginId: "<아이디>"})})` 후 새로고침

정책(코드 상수): 비밀번호 10자 이상·영문/숫자/특수문자 중 2종 이상, 계정당 활성 세션 5개, 동시 refresh 유예 10초.

로그인 시도 제한(실패는 `admin_login_events`에서 시간창으로 센다):

- 같은 IP·같은 계정 15분에 5회 실패 → 그 IP만 15분간 429(`too_many_attempts`). 다른 IP의 사용자는 영향 없음
- 같은 IP 전체 15분에 20회 실패(없는 아이디 포함) → 그 IP 429
- 모든 IP를 합쳐 한 계정 1시간에 30회 실패 → 계정 15분 잠금 423(`account_locked`). owner가 BO에서 잠금 해제 가능
- 로그인 성공·잠금 해제·비밀번호 초기화·재활성화 이전의 실패는 세지 않는다

### 2단계 인증(OTP)

Google Authenticator 등 TOTP 앱(6자리, 30초). **owner는 등록이 강제**되고 editor는 선택이다.

- 등록: `POST /me/otp/setup`(비밀값·QR 발급, 10분 안에 확인) → `POST /me/otp/enable {code}`(복구 코드 10개를 이 응답에서만 준다. 다른 세션은 종료) → refresh
- owner가 등록하기 전: 로그인은 되지만 `otpSetupRequired: true`이고, 내 정보·비밀번호·OTP API 외에는 403 `otp_setup_required`. BO는 `/account/otp`로 보낸다. 비밀번호 변경이 필요하면 그게 먼저다
- 로그인: 등록한 계정은 `{"loginId", "password", "otp"}`. 비밀번호가 맞고 `otp`가 없으면 401 `otp_required`(실패로 세지 않음), 틀리면 401 `invalid_otp`(비밀번호 실패와 같이 세어 위 시도 제한·잠금이 걸린다). 같은 코드는 두 번 쓸 수 없다. `otp`에 복구 코드를 넣어도 되고 각 1회용이다
- 해제(휴대폰 교체): `POST /me/otp/disable {currentPassword, code}`. owner는 해제 즉시 다시 등록 상태가 된다
- 휴대폰 분실: 복구 코드로 로그인 → 해제 후 재등록. 복구 코드도 없으면 다른 owner가 BO 계정 관리의 "OTP 초기화"(`POST /accounts/{id}/otp/reset`, 대상 세션 종료·감사 기록), owner가 아무도 못 들어오면 아래 `admin-recover`
- 비밀값은 `ADMIN_OTP_ENCRYPTION_KEY`로 AES-256-GCM 암호화(계정 id를 AAD로 묶음), 복구 코드는 SHA-256 해시만 저장한다
- DB가 비어 있을 때: `ADMIN_BOOTSTRAP_*`로 만든 최초 owner는 첫 로그인 → 비밀번호 변경 → OTP 등록 순서로 들어온다. 관리자가 한 명도 없고 bootstrap 값도 없으면 아무도 로그인할 수 없으니 bootstrap 값을 넣고 재시작한다

### 오너 복구

BO에 들어갈 수 있는 오너가 없을 때(유일한 오너가 비밀번호를 잊었거나 잠겼거나 OTP 휴대폰·복구 코드를 모두 잃었을 때) 서버 콘솔에서 복구한다. 계정을 활성화하고 잠금을 풀고 OTP를 지우고 새 임시 비밀번호를 출력한다(기존 로그인은 모두 종료, 첫 로그인 때 비밀번호 변경 → OTP 재등록). `--make-owner`는 오너로 올린다. `DATABASE_URL`만 있으면 된다.

```bash
# 로컬
cargo run -- admin-recover nshellb
# 컨테이너
docker compose exec api ./device-lover-api admin-recover nshellb --make-owner
```

- AT: JWT(`aud=bo`). 폐기할 수 없으므로 수명을 짧게 둔다.
- RT: 랜덤 256비트. DB에는 SHA-256 해시만 저장하고 refresh마다 회전한다. 회전된 RT가 10초 뒤 다시 오면 탈취로 보고 세션을 폐기한다.
- 로그인·로그아웃·잠금·시도 제한·재사용 감지·비밀번호 변경·콘솔 복구·OTP 등록/해제/복구 코드 사용은 `admin_login_events`에 남는다.
