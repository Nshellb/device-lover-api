-- iPhone Duo (Apple's first foldable iPhone): announced 2026-09-09, Korean launch 2026-10-23.
-- Sources: Apple Korea tech specs (apple.com/kr/iphone-duo/specs), Apple Newsroom, Macworld,
-- Engadget; Korean launch prices (출고가) from Korean press (Wikitree, MTN, SBS Biz).
--   * Main display = inner foldable 7.6", sub1 = cover 5.4". Dimensions are listed unfolded/folded.
--   * There is no dedicated telephoto lens: the 2x "telephoto" is a 52mm crop of the main sensor.
--   * RAM, battery capacity, panel supplier, contrast ratio are not disclosed by Apple -> 미확인.
--   * Statements are idempotent (ON CONFLICT DO NOTHING) so re-running is harmless.
INSERT INTO device_models (brand_id, category, slug, name, market_code, release_date,
                           summary_variant_label, publication_status, verified_at)
SELECT b.id, 'smartphone', 'iphone-duo', 'iPhone Duo', 'KR', DATE '2026-10-23',
       '2TB', 'published', now()
FROM brands b
WHERE b.slug = 'apple'
ON CONFLICT (slug) DO NOTHING;

INSERT INTO device_aliases (device_id, value, kind, position)
SELECT id, 'a3720', 'model_number', 0 FROM device_models WHERE slug = 'iphone-duo'
ON CONFLICT DO NOTHING;

INSERT INTO device_identifiers (route_key, device_id, search_key)
SELECT v.route_key, d.id, v.search_key
FROM device_models d,
     (VALUES ('iphone-duo', 'iphoneduo'), ('a3720', 'a3720')) AS v(route_key, search_key)
WHERE d.slug = 'iphone-duo'
ON CONFLICT DO NOTHING;

INSERT INTO device_configurations (device_id, label, storage_gb, position, price_krw, price_usd)
SELECT d.id, v.label, v.storage_gb, v.position, v.price_krw, v.price_usd
FROM device_models d,
     (VALUES ('256GB', 256, 0, 3290000, 1999.0),
             ('512GB', 512, 1, 3590000, 2199.0),
             ('1TB', 1024, 2, 4190000, 2599.0),
             ('2TB', 2048, 3, 5090000, 3199.0)) AS v(label, storage_gb, position, price_krw, price_usd)
WHERE d.slug = 'iphone-duo'
ON CONFLICT DO NOTHING;

INSERT INTO device_colors (device_id, name, position)
SELECT d.id, v.name, v.position
FROM device_models d,
     (VALUES ('스타 화이트', 0), ('나이트 스카이', 1)) AS v(name, position)
WHERE d.slug = 'iphone-duo'
ON CONFLICT DO NOTHING;

INSERT INTO device_dimensions (device_id, position, label, width_mm, height_mm, depth_mm)
SELECT d.id, v.position, v.label, v.w, v.h, v.t
FROM device_models d,
     (VALUES (0, '펼친 상태', 164.6, 117.8, 5.2),
             (1, '접은 상태', 84.1, 117.8, 11.3)) AS v(position, label, w, h, t)
WHERE d.slug = 'iphone-duo'
ON CONFLICT DO NOTHING;

INSERT INTO device_power (device_id, battery_mah, battery_note, wired_w, wired_note, wireless_w, wireless_note)
SELECT id, NULL,
       '미확인, Apple 비공개(듀얼 리튬이온 배터리), 비공식 추정 5,000~5,500mAh',
       NULL, '60W 이상 USB-C 어댑터로 약 20분에 최대 50%, 어댑터 미포함',
       25, 'MagSafe 25W, Qi2 25W'
FROM device_models WHERE slug = 'iphone-duo'
ON CONFLICT DO NOTHING;

INSERT INTO device_software (device_id, version_id, position, is_launch)
SELECT d.id, s.id, 0, true
FROM device_models d, software_versions s
WHERE d.slug = 'iphone-duo' AND s.category = 'os' AND s.value = 'iOS 27'
ON CONFLICT DO NOTHING;

INSERT INTO device_sources (device_id, url, title, checked_at, is_primary)
SELECT id, 'https://www.apple.com/kr/iphone-duo/specs/', 'Apple 공식 사양', now(), true
FROM device_models WHERE slug = 'iphone-duo'
ON CONFLICT DO NOTHING;

INSERT INTO device_spec_values (device_id, spec_key, raw_value, display_value, detail)
SELECT d.id, v.spec_key, v.raw_value::jsonb, v.display_value, v.detail
FROM device_models d,
     (VALUES
        ('weight', '254', '254 g', NULL),
        ('storage', '{"optionsGb": [256, 512, 1024, 2048]}', '256GB, 512GB, 1TB, 2TB', NULL),
        ('stylus', NULL, '미확인', '국내 보도에 Apple Pencil 필기 지원 언급, Apple 사양표에는 미표기'),
        ('displayPanel', '"Super Retina XDR OLED"', 'Super Retina XDR OLED', '폴더블 OLED, 나노 텍스처 마감, LTPO ProMotion'),
        ('displaySize', '{"diagonalMm": 193, "marketedInches": 7.6}', '7.6인치', '펼친 상태 내부 디스플레이'),
        ('displayResolution', '{"ppi": 430, "widthPx": 1878, "heightPx": 2670}', '2670 × 1878', '430ppi'),
        ('refreshRate', '{"maxHz": 120}', '120Hz', 'ProMotion'),
        ('displayPeakBrightness', NULL, '3000니트', NULL),
        ('displayLamination', NULL, '미확인', NULL),
        ('displayAntiReflective', NULL, '미확인', NULL),
        ('displayAlwaysOn', NULL, '있음', NULL),
        ('displayColorGamut', NULL, 'P3 광색역', NULL),
        ('displayContrastRatio', NULL, '미확인', NULL),
        ('displaySupplier', NULL, '미확인', NULL),
        ('displayFeatures', '["HDR, True Tone, 나노 텍스처 마감", "일반 최대 1,000니트, 야외 최대 3,000니트"]', 'HDR, True Tone', '나노 텍스처 마감'),
        ('processor', '{"name": "A20 Pro", "vendor": "Apple", "cpuCores": 6, "gpuCores": 7}', 'A20 Pro', '6코어 CPU, 7코어 GPU, 16코어 Neural Engine(듀얼), 2나노 공정'),
        ('memory', NULL, '미확인', '비공식 추정 12GB (공급망 보도, Apple 미확인)'),
        ('wiredConnection', '{"maxGbps": 10, "protocol": "USB 3", "connector": "USB Type-C"}', 'USB Type-C', 'USB 3, 최대 10Gb/s, DisplayPort 지원'),
        ('speakers', '{"layout": "스테레오"}', '스테레오', NULL),
        ('rearCameras', '[{"role": "메인 ƒ/1.6(26mm)", "megapixels": 48}, {"role": "울트라와이드 ƒ/2.2(13mm)", "megapixels": 48}]', '48MP 메인, 48MP 울트라와이드', '메인 ƒ/1.6(26mm), 울트라와이드 ƒ/2.2(13mm·120°), 센서 시프트 OIS'),
        ('telephoto', '{"opticalZoomFactors": [], "opticalQualityZoomFactors": [2]}', '2배 광학 퀄리티(센서 크롭)', '별도 망원 렌즈 없음, 메인 센서 크롭 12MP 52mm ƒ/1.6'),
        ('digitalZoom', '10', '최대 10배', NULL),
        ('frontCamera', '{"aperture": 2.2, "features": ["Center Stage", "Retina Flash"], "megapixels": 12}', '12MP', 'Center Stage, ƒ/2.2(커버 디스플레이), 내부는 언더디스플레이 카메라 ƒ/1.8'),
        ('videoRecording', '{"modes": [{"maxFps": 120, "hdrFormats": ["Dolby Vision"], "resolutionLabel": "4K"}]}', '최대 4K 120fps', 'Dolby Vision, 4K 100/120fps는 메인 카메라만'),
        ('videoPlayback', '44', '최대 44시간', 'Apple 시험 기준 동영상 재생(커버 디스플레이), 내부 디스플레이는 최대 31시간'),
        ('wireless', '{"wifi": ["Wi-Fi 7"], "cellular": ["5G"], "bluetooth": "6"}', '5G, Wi-Fi 7, Bluetooth 6', 'Apple N1 칩(Wi-Fi/BT/Thread), Apple C2 모뎀(5G), UWB 2세대, NFC'),
        ('biometrics', '["Touch ID"]', 'Touch ID', '측면 버튼, Face ID 미탑재'),
        ('waterResistance', '{"rating": "IP68", "maxDepthM": 6, "maxDurationMinutes": 30}', 'IP68', '최대 수심 6m에서 최대 30분(IEC 60529 기준)'),
        ('sim', NULL, 'eSIM 전용', '듀얼 eSIM(2개 동시 활성), 물리 SIM 미지원'),
        ('sub1DisplayName', NULL, '커버', NULL),
        ('sub1DisplayPanel', '"Super Retina XDR OLED"', 'Super Retina XDR OLED', NULL),
        ('sub1DisplaySize', '{"diagonalMm": 136, "marketedInches": 5.4}', '5.4인치', NULL),
        ('sub1DisplayResolution', '{"ppi": 460, "widthPx": 1398, "heightPx": 2034}', '2034 × 1398', '460ppi'),
        ('sub1RefreshRate', '{"maxHz": 120}', '120Hz', 'ProMotion'),
        ('sub1PeakBrightness', NULL, '3000니트', NULL),
        ('sub1DisplayLamination', NULL, '미확인', NULL),
        ('sub1DisplayAntiReflective', NULL, '미확인', NULL),
        ('sub1DisplayAlwaysOn', NULL, '있음', NULL),
        ('sub1DisplayColorGamut', NULL, 'P3 광색역', NULL),
        ('sub1DisplayContrastRatio', NULL, '미확인', NULL),
        ('sub1DisplaySupplier', NULL, '미확인', NULL),
        ('sub1DisplayFeatures', '["HDR, True Tone", "일반 최대 1,000니트, 야외 최대 3,000니트"]', 'HDR, True Tone', NULL)
     ) AS v(spec_key, raw_value, display_value, detail)
WHERE d.slug = 'iphone-duo'
ON CONFLICT DO NOTHING;
