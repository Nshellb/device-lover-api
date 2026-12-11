-- 로그인 시도 제한을 접속기록(admin_login_events) 기반 시간창 집계로 바꾼다.
-- 연속 실패 카운터(failed_login_count)는 IP와 무관하게 쌓여, 아이디만 알면 남이 계정을 잠글 수 있었다.

ALTER TABLE admin_users
    DROP COLUMN failed_login_count,
    -- 이 시각 이전의 실패는 계정 잠금 집계에서 뺀다(로그인 성공·잠금 해제·비번 초기화·재활성화·복구 때 갱신).
    ADD COLUMN failures_reset_at TIMESTAMPTZ;

ALTER TABLE admin_login_events DROP CONSTRAINT admin_login_events_event_check;
ALTER TABLE admin_login_events ADD CONSTRAINT admin_login_events_event_check CHECK (event IN (
    'login_success',
    'login_failure',
    'login_locked',
    'login_throttled',
    'logout',
    'refresh_reuse_detected',
    'password_changed',
    'account_recovered'
));

CREATE INDEX admin_login_events_failure_login_idx
    ON admin_login_events (login_id, created_at)
    WHERE event = 'login_failure';
CREATE INDEX admin_login_events_failure_ip_idx
    ON admin_login_events (ip, created_at)
    WHERE event = 'login_failure';
