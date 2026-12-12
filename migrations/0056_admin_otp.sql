-- BO 관리자 2단계 인증(TOTP, Google Authenticator 등). owner는 등록이 강제되고 editor는 선택이다.
-- 비밀값은 ADMIN_OTP_ENCRYPTION_KEY로 AES-256-GCM 암호화해 넣는다(nonce 12바이트 || 암호문).
ALTER TABLE admin_users
    ADD COLUMN otp_secret BYTEA,
    ADD COLUMN otp_enabled_at TIMESTAMPTZ,
    -- 마지막으로 받은 코드의 30초 구간 번호. 같은 코드를 다시 쓰지 못하게 한다.
    ADD COLUMN otp_last_step BIGINT,
    -- 등록 중(QR을 보여줬지만 첫 코드를 아직 확인하지 않은) 비밀값
    ADD COLUMN otp_pending_secret BYTEA,
    ADD COLUMN otp_pending_created_at TIMESTAMPTZ,
    ADD CONSTRAINT admin_users_otp_enabled_check
        CHECK ((otp_secret IS NULL) = (otp_enabled_at IS NULL));

-- 휴대폰을 잃었을 때 쓰는 1회용 복구 코드. 등록할 때 한 번만 보여주고 SHA-256 해시만 둔다.
CREATE TABLE admin_otp_recovery_codes (
    id BIGSERIAL PRIMARY KEY,
    admin_user_id UUID NOT NULL REFERENCES admin_users (id) ON DELETE CASCADE,
    code_hash BYTEA NOT NULL,
    used_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (admin_user_id, code_hash)
);

ALTER TABLE admin_login_events DROP CONSTRAINT admin_login_events_event_check;
ALTER TABLE admin_login_events ADD CONSTRAINT admin_login_events_event_check CHECK (event IN (
    'login_success',
    'login_failure',
    'login_locked',
    'login_throttled',
    'logout',
    'refresh_reuse_detected',
    'refresh_recovered',
    'password_changed',
    'account_recovered',
    'otp_enabled',
    'otp_disabled',
    'otp_recovery_code_used'
));

ALTER TABLE admin_audit_events DROP CONSTRAINT admin_audit_events_action_check;
ALTER TABLE admin_audit_events ADD CONSTRAINT admin_audit_events_action_check CHECK (action IN (
    'account_created',
    'account_updated',
    'password_reset',
    'account_unlocked',
    'account_disabled',
    'account_enabled',
    'account_recovered',
    'otp_reset'
));
