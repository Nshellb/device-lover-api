-- 회전 응답을 브라우저가 못 받은 경우(요청 취소 등) 직전 RT로 다시 회전할 수 있게 한다.
-- 그때 버려지는 "못 받은 RT"의 해시를 남겨, 나중에 그 RT가 나타나면 재사용(탈취)으로 본다.
-- recovered_at = 마지막 복구 회전 시각. rotated_at과 같으면 직전 회전이 복구였다는 뜻이라
-- 정상 회전이 한 번 있기 전까지 다시 복구하지 않는다(abandoned 기록을 덮어쓰지 못하게).
ALTER TABLE admin_sessions
    ADD COLUMN abandoned_token_hash BYTEA,
    ADD COLUMN recovered_at TIMESTAMPTZ;

CREATE INDEX admin_sessions_abandoned_token_hash_idx
    ON admin_sessions (abandoned_token_hash)
    WHERE abandoned_token_hash IS NOT NULL;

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
    'account_recovered'
));
