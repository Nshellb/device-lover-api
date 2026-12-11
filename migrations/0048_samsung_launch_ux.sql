-- Launch UX for the Samsung phones that had none, from 나무위키:
--   Galaxy S ~ S5: TouchWiz generations, S6 / S7: TouchWiz Zero UX / Hero UX,
--   S8 / S9: Samsung Experience 8.1 / 9.0 (the TouchWiz name was dropped with S8),
--   S20: One UI 2.1, S25: One UI 7, Z Fold7: One UI 8, Z Fold8: One UI 9.
-- 나무위키 does not list a UX for the Z Fold8 Ultra; it gets the Z Fold8's.
INSERT INTO software_versions (category, value, label, sort_order) VALUES
    ('ux', 'TouchWiz 3.0', 'TouchWiz 3.0', 10),
    ('ux', 'TouchWiz 4.0', 'TouchWiz 4.0', 20),
    ('ux', 'TouchWiz Nature UX 1.0', 'TouchWiz Nature UX 1.0', 30),
    ('ux', 'TouchWiz Nature UX 2.0', 'TouchWiz Nature UX 2.0', 40),
    ('ux', 'TouchWiz Nature UX 3.0', 'TouchWiz Nature UX 3.0', 50),
    ('ux', 'TouchWiz Zero UX', 'TouchWiz Zero UX', 60),
    ('ux', 'TouchWiz Hero UX', 'TouchWiz Hero UX', 70),
    ('ux', 'Samsung Experience 8.1', 'Samsung Experience 8.1', 80),
    ('ux', 'Samsung Experience 9.0', 'Samsung Experience 9.0', 90)
ON CONFLICT (category, value) DO NOTHING;

INSERT INTO device_software (device_id, version_id, position, is_launch, note)
SELECT m.id, v.id,
       coalesce((SELECT max(s.position) + 1 FROM device_software s WHERE s.device_id = m.id), 0),
       true,
       CASE WHEN m.slug = 'galaxy-z-fold8-ultra'
            THEN '나무위키에 Ultra 별도 기재 없음, Z 폴드8과 동일'
            ELSE '나무위키 기준' END
FROM (VALUES
    ('galaxy-s', 'TouchWiz 3.0'),
    ('galaxy-s2', 'TouchWiz 4.0'),
    ('galaxy-s3', 'TouchWiz Nature UX 1.0'),
    ('galaxy-s4', 'TouchWiz Nature UX 2.0'),
    ('galaxy-s5', 'TouchWiz Nature UX 3.0'),
    ('galaxy-s6', 'TouchWiz Zero UX'),
    ('galaxy-s6-edge', 'TouchWiz Zero UX'),
    ('galaxy-s7', 'TouchWiz Hero UX'),
    ('galaxy-s7-edge', 'TouchWiz Hero UX'),
    ('galaxy-s8', 'Samsung Experience 8.1'),
    ('galaxy-s8-plus', 'Samsung Experience 8.1'),
    ('galaxy-s9', 'Samsung Experience 9.0'),
    ('galaxy-s9-plus', 'Samsung Experience 9.0'),
    ('galaxy-s20', 'One UI 2.1'),
    ('galaxy-s20-plus', 'One UI 2.1'),
    ('galaxy-s20-ultra', 'One UI 2.1'),
    ('galaxy-s25', 'One UI 7'),
    ('galaxy-s25-plus', 'One UI 7'),
    ('galaxy-s25-ultra', 'One UI 7'),
    ('galaxy-z-fold7', 'One UI 8'),
    ('galaxy-z-fold8', 'One UI 9'),
    ('galaxy-z-fold8-ultra', 'One UI 9')
) AS t(slug, ux)
JOIN device_models m ON m.slug = t.slug
JOIN software_versions v ON v.category = 'ux' AND v.value = t.ux
WHERE NOT EXISTS (
    SELECT 1 FROM device_software s JOIN software_versions sv ON sv.id = s.version_id
     WHERE s.device_id = m.id AND sv.category = 'ux'
);
