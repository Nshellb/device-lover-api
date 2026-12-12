# 배포 가이드

API(`device-lover-api`), FO(`device-lover-web`), BO(`device-lover-bo`)를 운영에 올릴 때 보는 문서다. 값의 의미는 각 README와 [요청 수 제한](rate-limiting.md), [캐싱](caching.md) 문서에 있고, 여기서는 "무엇을 어떤 순서로 넣고 확인하는지"만 다룬다.

## 구성

```
브라우저 ──▶ FO  www.example.com      (Next, 공개)
        ──▶ BO  bo.example.com       (Next, 관리자)
        ──▶ API api.bo.example.com   (Rust, FO 공개 조회 + BO 관리자 API)
FO·BO 서버 ──▶ API (내부 주소, 서버 렌더링)
API ──▶ PostgreSQL 16
```

- 브라우저가 API를 직접 부른다(BFF 없음). 그래서 API 주소는 인터넷에 공개된다.
- BO 세션은 API가 심는 httpOnly 쿠키 `bo_at`·`bo_rt`다. BO 서버도 이 쿠키를 읽어야 하므로 **BO와 API는 같은 상위 도메인 아래**에 둔다.
  - 위 예시처럼 BO `bo.example.com`, API `api.bo.example.com`이면 `ADMIN_COOKIE_DOMAIN=bo.example.com`. FO(`www`)에는 쿠키가 가지 않는다.
  - `*.vercel.app`, `*.fly.dev`, `*.onrender.com` 같은 공용 도메인에서는 상위 도메인 쿠키를 만들 수 없어 BO 로그인이 동작하지 않는다. 자체 도메인을 쓴다.
- 운영 빌드는 필수 값이 빠지면 **시작(또는 빌드) 단계에서 실패**한다. 빠진 채 조용히 localhost를 가리키는 일은 없다.

## 비밀값 만들기

| 이름 | 쓰는 곳 | 만들기 |
|---|---|---|
| `ADMIN_JWT_SECRET` | API | `openssl rand -base64 48` |
| `ADMIN_OTP_ENCRYPTION_KEY` | API | `openssl rand -base64 48` (JWT 비밀값과 다른 값) |
| `INTERNAL_API_KEY` | API·FO·BO **같은 값** | `openssl rand -base64 48` |
| DB 비밀번호 | API `DATABASE_URL` | `openssl rand -base64 32` |

- 모두 비밀 저장소(배포 플랫폼의 secret)에 넣는다. 저장소·이미지·로그에 남기지 않는다.
- **`ADMIN_OTP_ENCRYPTION_KEY`는 한 번 정하면 바꾸지 않는다.** 바뀌거나 잃으면 등록된 OTP를 풀 수 없어 모든 관리자가 다시 등록해야 한다(아래 "OTP 키를 잃었을 때").
- `ADMIN_JWT_SECRET`을 바꾸면 모든 관리자가 로그아웃된다(유출 의심 때 쓰는 방법).

## API 환경변수

Docker 이미지는 release 빌드다. 아래 "필수"가 비면 시작하지 않는다.

| 이름 | 필수 | 예시 / 설명 |
|---|---|---|
| `DATABASE_URL` | ✅ | `postgres://device_lover:<비밀번호>@<db 호스트>:5432/device_lover` |
| `HOST` / `PORT` | | 이미지 기본 `0.0.0.0` / `4040` |
| `ADMIN_JWT_SECRET` | ✅ | 32바이트 이상 |
| `ADMIN_OTP_ENCRYPTION_KEY` | ✅ | 32바이트 이상, 배포 사이에 고정 |
| `CORS_ALLOWED_ORIGINS` | ✅ | `https://www.example.com` (FO 출처, 쉼표로 여러 개) |
| `ADMIN_ALLOWED_ORIGINS` | ✅ | `https://bo.example.com` (BO 출처. FO는 넣지 않는다) |
| `INTERNAL_API_KEY` | ✅ | FO·BO와 같은 값, 32바이트 이상 |
| `ADMIN_COOKIE_DOMAIN` | 사실상 ✅ | `bo.example.com`. BO와 API가 같은 호스트일 때만 비운다 |
| `CLIENT_IP_HEADER` | 프록시 뒤면 ✅ | `x-real-ip` 등. 아래 "클라이언트 IP" 참고. 비우면 시작 로그에 경고 |
| `RATE_LIMIT_MODE` | | 처음엔 비움(`log`). 며칠 본 뒤 `enforce` |
| `ADMIN_BOOTSTRAP_LOGIN_ID` / `ADMIN_BOOTSTRAP_PASSWORD` | 첫 배포만 | 관리자가 한 명도 없을 때 최초 owner 생성. 만든 뒤 지운다 |
| `RUST_LOG` | | 기본 `info` |
| `LOG_FORMAT` | | `text`(기본) 또는 `json`. 운영은 `json`으로 두고 로그 수집기에서 검색·알림을 건다(아래 "운영하면서") |
| `DATABASE_MAX_CONNECTIONS` | | 인스턴스당 DB 연결 수, 기본 10. DB 연결 한도 ÷ (인스턴스 수 × 2)보다 작게 둔다(롤링 중에는 구·새 인스턴스가 함께 뜬다) |

운영에 **넣지 않는** 값: `ADMIN_COOKIE_SECURE`(기본 true), `API_DOCS_ENABLED`(기본 닫힘), `ADMIN_DEV_TOKEN`(release에서 무시). 잘못 넣으면 시작 로그에 경고가 나온다.

시작 로그의 `WARN`은 배포 때마다 확인한다. 정상 운영 설정이면 경고가 없다.

## FO 환경변수

| 이름 | 언제 | 예시 / 설명 |
|---|---|---|
| `NEXT_PUBLIC_API_BASE_URL` | **빌드** | `https://api.bo.example.com` (브라우저 번들에 박힌다) |
| `NEXT_PUBLIC_SITE_URL` | **빌드** | `https://www.example.com` (canonical·OG·sitemap) |
| `API_BASE_URL` | 실행 | API 내부 주소. 예 `http://api:4040`. 빌드는 API를 부르지 않는다(첫 화면도 요청 때 렌더링) |
| `INTERNAL_API_KEY` | 실행 | API와 같은 값 |
| `NEXT_DEPLOYMENT_ID` | 빌드 | 배포마다 다른 값(예: git 커밋 해시). 아래 "무중단 배포" |
| `PORT` | 실행 | 기본 4000. 플랫폼이 주는 값을 그대로 쓴다 |

## BO 환경변수

| 이름 | 언제 | 예시 / 설명 |
|---|---|---|
| `NEXT_PUBLIC_API_BASE_URL` | **빌드** | `https://api.bo.example.com` |
| `NEXT_PUBLIC_FO_BASE_URL` | **빌드** | `https://www.example.com` (이미지 미리보기) |
| `API_BASE_URL` | 실행 | API 내부 주소 |
| `INTERNAL_API_KEY` | 실행 | API와 같은 값 |
| `BO_PUBLIC_URL` | 실행 | `https://bo.example.com` (사용자가 여는 BO 주소, `ADMIN_ALLOWED_ORIGINS`와 같은 출처). 아래 설명 |
| `NEXT_DEPLOYMENT_ID` | 빌드 | FO와 같음 |
| `PORT` | 실행 | 기본 4020 |

- `NEXT_PUBLIC_*`는 빌드할 때 값이 고정된다. 값을 바꾸면 **다시 빌드**해야 한다.
- `next build`는 빌드 값이, `next start`는 실행 값이 없으면 바로 실패한다. 로컬에서 운영 빌드만 확인할 때는 `SKIP_DEPLOY_ENV_CHECK=1`.
- `NEXT_DEPLOYMENT_ID`는 없어도 빌드되지만 경고가 나온다.
- `BO_PUBLIC_URL`: 로그인 토큰(15분)이 끝난 뒤 화면을 이동하면 BO가 브라우저를 API refresh로 보내고, API는 쿠키를 갱신한 뒤 `return_to` 주소로 돌려보낸다. `next start`는 프록시가 넘긴 `Host`를 무시하고 요청 주소를 `localhost:<포트>`로 알기 때문에, 돌아올 주소는 이 값으로 만든다. API는 `return_to`가 `ADMIN_ALLOWED_ORIGINS` 아래가 아니면 400을 준다.

## 빌드·CI

- 세 저장소 모두 main에 push할 때마다 GitHub Actions(`.github/workflows/ci.yml`)가 돈다.
  - API: `cargo fmt --check`, PostgreSQL 16을 띄운 `cargo test`. DB가 필요한 테스트가 건너뛰어지면 실패로 본다.
  - FO·BO: `pnpm lint`, `pnpm build`(공개 주소는 예시 값. 빌드는 API를 부르지 않는다).
- 버전 고정: Rust는 Dockerfile의 `rust:1.98-bookworm`과 CI의 `dtolnay/rust-toolchain@1.98`, Node는 FO·BO의 `.nvmrc`(24). 올릴 때 함께 바꾼다.
- API 이미지는 의존성을 따로 층으로 빌드한다. `Cargo.toml`·`Cargo.lock`이 그대로면 소스만 다시 컴파일한다. `--locked`라서 `Cargo.lock`이 `Cargo.toml`과 맞지 않으면 빌드가 실패한다(로컬에서 `cargo check` 후 `Cargo.lock`까지 커밋).
- FO·BO의 배포 형태(Docker 이미지·플랫폼)는 아직 정하지 않았다. 지금은 `pnpm build` 뒤 `pnpm start`로 띄운다(포트는 `PORT`).

## 클라이언트 IP

로그인 시도 제한, 요청 수 제한, 접속 기록이 모두 클라이언트 IP를 기준으로 센다.

- 로드밸런서·리버스 프록시 뒤라면 `CLIENT_IP_HEADER`를 반드시 넣는다. 비우면 모든 요청이 프록시 IP 하나로 잡혀서, 누군가 비밀번호를 20번 틀리면 **관리자 전원이 로그인하지 못한다**.
- 지정하는 헤더는 **프록시가 매 요청 IP 하나로 덮어쓰는** 헤더여야 한다(예: nginx `proxy_set_header X-Real-IP $remote_addr;`).
  - `X-Forwarded-For`는 `client, proxy` 같은 목록이라 쓸 수 없다. 지정하면 읽지 못해 연결 주소로 돌아가고 경고 로그가 한 번 나온다.
  - 프록시가 덮어쓰지 않는 헤더를 지정하면 브라우저가 값을 위조해 제한을 피할 수 있다.
- 클라우드 LB가 자체 헤더를 주면 그것을 쓴다(예: Cloudflare `cf-connecting-ip`, Fly `fly-client-ip`).

## 배포 순서

### 첫 배포

운영 DB는 로컬 개발 DB를 복원해서 시작한다. 빈 DB에서 API를 띄우면 테이블만 생기고 기기 데이터가 없다. 기기를 고치거나 추가하는 데이터 마이그레이션(0030, 0046~0050 등)도 대상 기기가 없어 아무 일을 하지 않는다.

1. PostgreSQL 16을 만들고 `DATABASE_URL`을 준비한다. 백업을 켠다.
2. 로컬에서 덤프를 만든다. 로컬 `docker compose`의 db가 떠 있고, 로컬 API를 최신 코드로 한 번 띄워 마이그레이션이 모두 적용된 상태여야 한다.

   ```bash
   scripts/export-initial-db.sh ~/device-lover-initial.dump
   ```

   - 스키마, 카탈로그 데이터, 마이그레이션 기록(`_sqlx_migrations`)을 담는다. 관리자 계정·세션·로그인/감사 기록, `users`, 접속 통계는 테이블만 만들고 내용은 담지 않는다.
   - 로컬 마이그레이션 기록이 `migrations/`와 다르면(빠진 파일, 적용 뒤 내용이 바뀐 파일) 멈춘다. 그대로 복원하면 API가 체크섬 불일치로 시작하지 않기 때문이다.
   - 실제 카탈로그 데이터가 들어 있다. 저장소(공개) 밖에 두고 커밋하지 않는다.
3. **API를 띄우기 전에** 빈 운영 DB에 복원한다. `--single-transaction`이라 실패하면 아무것도 남지 않으므로 원인을 고친 뒤 다시 실행하면 된다.

   ```bash
   pg_restore --no-owner --no-privileges --single-transaction \
     -d "$DATABASE_URL" ~/device-lover-initial.dump

   # pg_restore가 없으면(운영 DB 주소가 컨테이너에서 닿아야 한다)
   docker run --rm -i postgres:16-alpine pg_restore --no-owner --no-privileges \
     --single-transaction -d "$DATABASE_URL" < ~/device-lover-initial.dump
   ```

   - 덤프에 `CREATE EXTENSION pgcrypto`가 들어 있다. 복원하는 DB 사용자가 확장을 만들 수 있어야 한다(관리형 DB의 기본 관리자 계정은 대개 된다).
   - API를 먼저 띄워 테이블이 이미 있으면 복원이 실패한다. 새 DB를 만들거나, 데이터가 없는 것을 확인하고 `DROP SCHEMA public CASCADE; CREATE SCHEMA public;` 후 다시 복원한다.
   - `SELECT count(*) FROM device_models;`가 스크립트가 출력한 기기 수와 같은지 본다.
4. API 환경변수와 `ADMIN_BOOTSTRAP_*`를 넣고 배포한다. 적용할 마이그레이션이 없으니 바로 시작하고, 관리자가 없으므로 최초 owner가 만들어진다.
5. FO·BO를 빌드·배포한다. 빌드는 API를 부르지 않으므로 API보다 먼저 해도 된다.
6. BO에서 bootstrap 계정으로 로그인 → 비밀번호 변경 → OTP 등록(인증 앱이 있는 휴대폰 준비) → 복구 코드 보관.
7. API에서 `ADMIN_BOOTSTRAP_*`를 지우고 다시 배포한다.
8. 아래 "배포 후 확인"을 한다.

첫 배포 뒤로는 운영 DB가 원본이다. 카탈로그는 운영 BO에서 고치고, 이 덤프를 다시 복원하지 않는다.

관리자가 한 명도 없고 bootstrap 값도 없으면 아무도 로그인할 수 없다. 그때는 bootstrap 값을 넣고 재시작한다.

### 업데이트 배포

1. 배포할 커밋의 CI(각 저장소 GitHub Actions)가 통과했는지 본다.
2. DB 백업(또는 스냅샷)을 뜬다.
3. API·BO·FO를 **각자, 순서 상관없이** 배포한다. 아래 "호환 규칙"을 지킨 변경이면 어느 쪽이 먼저 바뀌어도 동작한다.
4. 규칙을 지킬 수 없는 변경(예: 새 BO가 있어야만 쓸 수 있는 강제 정책)은 릴리스를 둘로 나눈다. 먼저 클라이언트 지원을 배포하고, 다음 릴리스에서 API가 강제한다.

### 되돌리기

- API는 시작할 때 마이그레이션을 적용하지만, DB에 자기가 모르는(더 새) 마이그레이션이 있어도 실패하지 않는다(`device_lover_api::migrator()`). 그래서 **이전 이미지로 그냥 되돌리면 된다.** 새 버전이 추가한 컬럼·테이블은 남고, 이전 버전은 그것을 쓰지 않는다.
- 마이그레이션이 호환 규칙(추가만)을 지켰다는 전제다. 규칙을 깬 마이그레이션이 들어간 릴리스는 배포 전에 뜬 DB 백업으로 함께 되돌려야 한다(그 사이 데이터는 잃는다).
- FO·BO는 이전 빌드로 자유롭게 되돌릴 수 있다.
- 기능 차이 예: OTP가 들어간 버전에서 그 이전 버전으로 되돌리면, 등록된 OTP는 DB에 남지만 이전 API는 확인하지 않아 비밀번호만으로 로그인된다. 다시 올리면 원래대로 돌아온다.

## 호환 규칙

API·BO·FO를 순서 없이, 끊김 없이 배포하기 위한 약속이다. 변경을 설계할 때와 리뷰할 때 확인한다.

| 바꾸는 것 | 이렇게 한다 | 이유 |
|---|---|---|
| API 응답 | 필드 **추가**만. 이름 변경·삭제·타입 변경은 새 필드를 추가하고 클라이언트가 옮겨 간 다음 릴리스에서 지운다 | 구 BO·FO가 새 API를 받는다 |
| API 요청 | 새 필드는 **선택**(`#[serde(default)]`). 필수로 바꾸는 건 클라이언트가 보내기 시작한 다음 릴리스 | 구 클라이언트는 새 필드를 안 보낸다 |
| API 경로 삭제 | 클라이언트에서 먼저 호출을 지우고 배포한 뒤, 다음 릴리스에서 API 경로 삭제 | 구 클라이언트가 그 경로를 부른다 |
| 새 오류·강제 정책 | 구 클라이언트가 처리할 수 없는 응답(새 403 코드 등)은 클라이언트 지원을 먼저 배포한 뒤 켠다 | OTP 등록 강제가 이 경우였다(첫 배포라 문제없었음) |
| BO·FO | API 새 필드가 없어도(구 API) 동작하게 쓴다. 새 경로가 404면 기능을 숨기거나 안내 | 클라이언트가 먼저 배포될 수 있다 |
| 마이그레이션 | 테이블·nullable 컬럼·인덱스 **추가**, CHECK 허용값 **추가**만. 컬럼 삭제·이름 변경·NOT NULL 추가는 코드가 안 쓰게 된 다음 릴리스에서 | 롤링 배포 중·되돌린 뒤 이전 코드가 같은 DB를 쓴다 |
| 비밀값·세션 | `ADMIN_JWT_SECRET`·`ADMIN_OTP_ENCRYPTION_KEY`는 배포 사이에 그대로 | 바꾸면 로그인·OTP가 풀린다 |

## 무중단 배포

서비스마다 "새 인스턴스를 띄우고 준비되면 옛 인스턴스를 내리는" 방식(롤링·블루그린)으로 배포한다. 배포 플랫폼 기능으로 하고, 앱이 지켜야 할 것은 아래와 같다.

**API**
- 준비 확인(readiness, 트래픽을 보낼지)은 `GET /health`. DB 연결까지 확인한다.
- 살아 있는지 확인(liveness, 재시작할지)은 `GET /livez`. DB를 보지 않는다. `/health`를 liveness로 쓰면 DB가 잠깐 끊길 때 모든 인스턴스가 재시작을 반복한다.
- 종료 신호(SIGTERM)를 받으면 새 연결을 받지 않고 처리 중인 요청을 마친 뒤 내려간다. 플랫폼의 종료 유예 시간을 요청 타임아웃(30초)보다 길게 둔다.
- 새 인스턴스 여러 개가 동시에 떠도 마이그레이션은 DB 잠금으로 한 번만 적용된다.
- 로그인 세션은 DB에 있고 JWT 비밀값이 같으므로 배포해도 로그아웃되지 않는다.
- 요청 수 제한 카운터는 인스턴스 메모리에 있다. 배포하면 초기화되고, 인스턴스가 여러 대면 대수만큼 한도가 늘어난다(필요해지면 Redis 등으로 옮긴다).

**FO·BO**
- `NEXT_DEPLOYMENT_ID`를 배포마다 다르게(예: git 커밋 해시) 넣고 빌드한다. 롤링 중에 구 화면이 새 서버를 만나면 화면 이동 대신 새로고침해서 깨진 JS·CSS를 받지 않는다.
- 같은 배포의 인스턴스는 같은 값을 쓴다(한 번 빌드한 결과물을 여러 대에 배포).
- 새로 뜬 FO 인스턴스는 API 응답 캐시가 비어 있다. API 장애 중에 FO를 배포하면 새 인스턴스의 홈이 오류 화면이 되므로, API가 정상일 때 배포한다.
- 가능하면 이전 배포의 정적 파일(`/_next/static`)을 CDN에 잠시 남겨 둔다. 배포 직전에 페이지를 연 사용자가 다음 JS를 받을 수 있다.
- 서버 한 대를 통째로 바꾸는 배포라면 `NEXT_DEPLOYMENT_ID`가 없어도 되지만, 배포 순간에 열려 있던 탭은 다음 이동에서 오류가 날 수 있다.

## 2단계 인증(OTP) 운영

- owner는 OTP 등록이 강제된다. 배포 직후 기존 owner는 다음 로그인에서 등록 화면으로 간다.
- 휴대폰 교체: BO 상단 "2단계 인증"에서 해제(비밀번호 + 코드) 후 다시 등록.
- 휴대폰 분실: 복구 코드로 로그인 → 해제 → 재등록. 복구 코드도 없으면 다른 owner가 BO 계정 관리에서 "OTP 초기화".
- owner가 아무도 들어올 수 없을 때: API 서버 콘솔에서

  ```bash
  ./device-lover-api admin-recover <아이디> [--make-owner]
  ```

  잠금 해제, OTP 삭제, 임시 비밀번호 발급(첫 로그인 때 변경 → OTP 재등록). `DATABASE_URL`만 있으면 된다.
- 서버 시계가 30초 넘게 틀어지면 코드가 맞지 않는다. 호스트·컨테이너 NTP 동기화를 확인한다.

### OTP 키를 잃었을 때

`ADMIN_OTP_ENCRYPTION_KEY`가 바뀌면 등록된 OTP가 모두 "코드가 틀림"이 되고, API 로그에 복호화 실패가 남는다.

1. 원래 키를 찾을 수 있으면 되돌린다(가장 좋음).
2. 못 찾으면 새 키로 배포한 뒤 owner 한 명을 `admin-recover`로 복구하고, 그 owner가 BO에서 나머지 계정의 OTP를 초기화한다.

## 네트워크·노출

- API 공개 경로는 FO 공개 조회와 BO 관리자 API뿐이다. Swagger(`/swagger-ui`)는 release 빌드에서 404.
- `/health`는 매번 DB를 조회한다. 로드밸런서 헬스체크에 쓰고, 외부 공개는 막는 걸 권한다. `/livez`는 DB를 보지 않아 공개돼도 부담이 없다.
- DB 포트는 인터넷에 열지 않는다. API만 접속하게 한다.
- BO는 가능하면 사무실 IP 허용 목록이나 VPN 뒤에 둔다(선택).
- `docker-compose.yml`은 로컬 개발용이다. 운영에 그대로 쓰지 않는다(개발용 비밀값·http 쿠키·Swagger 열림).

## 배포 후 확인

```bash
API=https://api.bo.example.com
FO=https://www.example.com
BO=https://bo.example.com

curl -s $API/health                                   # {"status":"ok","database":"ok"}
curl -s $API/livez                                    # {"status":"ok"}
curl -s -o /dev/null -w "%{http_code}\n" $API/swagger-ui      # 404
curl -s -o /dev/null -w "%{http_code}\n" $FO/test/logo        # 404
curl -sI $FO | grep -i x-powered-by                            # 출력 없음
curl -sI $BO/login | grep -i x-robots-tag                      # noindex
curl -s -o /dev/null -w "%{http_code}\n" \
  -H "Origin: $FO" "$API/api/v1/search?q=galaxy"               # 200
```

브라우저에서:

- [ ] FO 검색·비교·기기 상세가 뜬다(개발자 도구에 CORS 오류 없음).
- [ ] BO 로그인 → OTP 코드 → 콘솔 화면. 새로고침해도 로그인 유지.
- [ ] BO에서 15분 넘게 둔 뒤 다른 메뉴로 이동해도 로그인 화면이나 400 화면으로 튕기지 않는다(BO의 `BO_PUBLIC_URL`과 API의 `ADMIN_ALLOWED_ORIGINS`가 http/https까지 같은 출처인지 확인하는 것).
- [ ] API 시작 로그에 `WARN`이 없다.
- [ ] 로그인 기록의 IP가 실제 내 IP다(프록시 IP면 `CLIENT_IP_HEADER`가 틀린 것):
  `SELECT created_at, login_id, event, ip FROM admin_login_events ORDER BY created_at DESC LIMIT 5;`

## 운영하면서

1. **요청 수 제한 켜기:** 처음 며칠은 `RATE_LIMIT_MODE=log`로 두고 `rate limit exceeded` 로그에 정상 사용자가 걸리는지 본다. 괜찮으면 `enforce`로 바꾼다([요청 수 제한](rate-limiting.md)).
2. **CDN·WAF:** 붙이면 API의 `s-maxage` 캐시가 실제로 효과를 내고, 봇 차단도 맡길 수 있다([캐싱](caching.md)). FO 홈 HTML은 요청 때 렌더링이라 CDN이 캐시하지 않는다. 홈까지 CDN에 맡기려면 [캐싱](caching.md) 4절에 적은 대로 빌드 때 미리 만들게 되돌린다(그러면 FO 빌드에 API가 필요하다).
3. **백업과 복원 연습:** 카탈로그, 관리자 계정·OTP, 로그인 기록이 모두 DB에 있다.
   - 관리형 DB의 자동 백업(시점 복구)을 켠다. 없으면 매일 `pg_dump`를 DB와 다른 곳에 보관한다.
   - 분기마다 한 번 새 DB에 복원해 본다. 복원이 끝까지 되고 기기 수·마지막 마이그레이션이 운영과 같으면 된다.

     ```bash
     pg_dump --format=custom --no-owner --no-privileges -d "$DATABASE_URL" -f device-lover-$(date +%F).dump
     # 빈 새 DB(RESTORE_URL)에
     pg_restore --no-owner --no-privileges --single-transaction -d "$RESTORE_URL" device-lover-<날짜>.dump
     psql "$RESTORE_URL" -c "SELECT count(*) FROM device_models" -c "SELECT max(version) FROM _sqlx_migrations"
     ```

   - 복원한 DB의 OTP는 같은 `ADMIN_OTP_ENCRYPTION_KEY`가 있어야 풀린다. 비밀값도 DB와 따로 보관돼 있는지 함께 확인한다.
4. **기기 이미지 추가:** 이미지 파일은 FO 저장소 `public/asset`에 있고, DB에는 `/asset/<파일명>` 경로만 들어간다.
   - 추가: 파일을 FO에 커밋 → FO 배포 → BO에서 기기 이미지 주소 입력. 순서를 바꾸면 FO 배포 전까지 이미지가 깨진다.
   - 삭제: BO에서 주소를 먼저 바꾸고, 그다음 FO에서 파일을 지운다.
   - 외부 이미지(https)는 FO·BO `next.config.ts`의 `images.remotePatterns`에 있는 경로만 쓸 수 있다(삼성·애플 공식 이미지).
5. **로그와 알림:** 에러 추적 서비스는 아직 없다. API는 `LOG_FORMAT=json`으로 두고, 호스팅의 로그 기능에서 다음에 알림을 건다.
   - `"level":"ERROR"`: 처리 중 오류(500), 시작 실패(`application failed`)
   - `rate limit exceeded`: 요청 수 제한에 걸린 요청(`log` 모드에서 한도를 맞출 때)
   - FO·BO는 Next 서버 로그(stdout)의 오류를 같은 방식으로 본다.
