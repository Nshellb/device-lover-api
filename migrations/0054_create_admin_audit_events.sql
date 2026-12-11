-- BO 계정 관리 감사 기록: 누가(actor) 언제 누구(target)에게 무엇을 했는지.
-- 관리자 계정은 지우지 않으므로(비활성화) FK는 그대로 둔다. 행은 지우거나 고치지 않는다.
CREATE TABLE admin_audit_events (
    id BIGSERIAL PRIMARY KEY,
    -- NULL이면 서버 콘솔(admin-recover)
    actor_id UUID REFERENCES admin_users (id),
    action TEXT NOT NULL CHECK (action IN (
        'account_created',
        'account_updated',
        'password_reset',
        'account_unlocked',
        'account_disabled',
        'account_enabled',
        'account_recovered'
    )),
    target_id UUID NOT NULL REFERENCES admin_users (id),
    -- 바뀐 값 등. 비밀번호·토큰은 넣지 않는다.
    detail JSONB NOT NULL DEFAULT '{}'::jsonb,
    ip TEXT,
    user_agent TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX admin_audit_events_created_idx ON admin_audit_events (id DESC);
CREATE INDEX admin_audit_events_target_idx ON admin_audit_events (target_id, id DESC);
