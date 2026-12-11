-- BO 계정 비활성화(삭제) 기록: 언제, 누가 비활성화했는지.
ALTER TABLE admin_users
    ADD COLUMN disabled_at TIMESTAMPTZ,
    ADD COLUMN disabled_by UUID REFERENCES admin_users (id);
