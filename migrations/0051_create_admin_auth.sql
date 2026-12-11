-- BO(백오피스) 관리자 계정·세션·로그인 이력.
-- FO 회원(users)과 권한·수명주기·비밀번호 정책이 달라 테이블을 분리한다.

CREATE TABLE admin_users (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    login_id TEXT NOT NULL UNIQUE CHECK (login_id ~ '^[a-z0-9]{4,32}$'),
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    email TEXT,
    password_hash TEXT NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('owner', 'editor')),
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'disabled')),
    must_change_password BOOLEAN NOT NULL DEFAULT false,
    failed_login_count INTEGER NOT NULL DEFAULT 0,
    locked_until TIMESTAMPTZ,
    password_changed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_login_at TIMESTAMPTZ,
    created_by UUID REFERENCES admin_users (id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- 세션 1행 = 로그인 1회. id가 AT의 sid 클레임이다.
-- RT 원문은 저장하지 않고 SHA-256 해시만 둔다. 회전 시 직전 해시를 prev_token_hash로
-- 옮겨 두고, 동시 refresh(grace)와 재사용(탈취) 감지에 쓴다.
CREATE TABLE admin_sessions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    admin_user_id UUID NOT NULL REFERENCES admin_users (id) ON DELETE CASCADE,
    token_hash BYTEA NOT NULL UNIQUE,
    prev_token_hash BYTEA,
    rotated_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_used_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    idle_expires_at TIMESTAMPTZ NOT NULL,
    absolute_expires_at TIMESTAMPTZ NOT NULL,
    revoked_at TIMESTAMPTZ,
    revoked_reason TEXT,
    ip TEXT,
    user_agent TEXT
);

CREATE INDEX admin_sessions_user_active_idx
    ON admin_sessions (admin_user_id, last_used_at DESC)
    WHERE revoked_at IS NULL;

CREATE INDEX admin_sessions_prev_token_hash_idx
    ON admin_sessions (prev_token_hash)
    WHERE prev_token_hash IS NOT NULL;

-- 접속기록. 계정이 지워져도 남도록 admin_user_id는 SET NULL, login_id는 원문 보관.
CREATE TABLE admin_login_events (
    id BIGSERIAL PRIMARY KEY,
    admin_user_id UUID REFERENCES admin_users (id) ON DELETE SET NULL,
    login_id TEXT NOT NULL,
    event TEXT NOT NULL CHECK (event IN (
        'login_success',
        'login_failure',
        'login_locked',
        'logout',
        'refresh_reuse_detected',
        'password_changed'
    )),
    ip TEXT,
    user_agent TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX admin_login_events_created_at_idx ON admin_login_events (created_at DESC);
CREATE INDEX admin_login_events_user_idx ON admin_login_events (admin_user_id, created_at DESC);
