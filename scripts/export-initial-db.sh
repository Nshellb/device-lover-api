#!/usr/bin/env bash
# 로컬 개발 DB(docker compose의 db)를 운영 첫 배포용 덤프로 내보낸다. docs/deployment.md "첫 배포".
#
#   scripts/export-initial-db.sh <출력 파일>     예: scripts/export-initial-db.sh ~/device-lover-initial.dump
#
# - 스키마, 카탈로그 데이터, 마이그레이션 기록(_sqlx_migrations)을 그대로 담는다. 빈 운영 DB에 복원하면
#   API가 시작할 때 적용할 마이그레이션이 없다. 빈 DB에서 마이그레이션부터 돌리면 기기를 고치거나
#   추가하는 데이터 마이그레이션(0030, 0046~0050 등)이 아무 일도 하지 않아 카탈로그가 어긋난다.
# - 관리자 계정·세션·로그인/감사 기록, users, 접속 통계(route_miss_events, device_popularity_daily)는
#   테이블만 만들고 내용은 담지 않는다. 운영 관리자는 ADMIN_BOOTSTRAP_*로 새로 만든다.
# - 로컬 DB의 마이그레이션 기록이 이 저장소의 migrations/와 다르면(빠진 파일, 내용이 바뀐 파일) 멈춘다.
#   그대로 복원하면 운영 API가 체크섬 불일치로 시작하지 않는다.
#
# 출력 파일에는 실제 카탈로그 데이터가 들어 있다. 이 저장소(공개) 밖에 두고 커밋하지 않는다.
set -euo pipefail

if [ $# -ne 1 ]; then
  sed -n '2,4p' "$0" | sed 's/^# \{0,1\}//'
  exit 2
fi

OUT="$1"
case "$OUT" in
  /*) ;;
  *) OUT="$PWD/$OUT" ;;
esac

API_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
case "$OUT" in
  "$API_DIR"/*)
    echo "출력 파일을 저장소 밖에 두세요(공개 저장소): $OUT" >&2
    exit 2
    ;;
esac

cd "$API_DIR"
psql_db() {
  docker compose exec -T db psql -U device_lover -d device_lover -v ON_ERROR_STOP=1 -At "$@"
}

# sqlx와 같은 방식(버전 = 파일 앞 숫자, 체크섬 = 파일 내용의 SHA-384)으로 기대값을 만든다.
expected="$(
  for file in migrations/*.sql; do
    version="$(basename "$file" | sed -E 's/^0*([0-9]+)_.*/\1/')"
    checksum="$(shasum -a 384 "$file" | cut -d' ' -f1)"
    echo "$version $checksum"
  done | sort -n
)"
applied="$(psql_db -c "SELECT version || ' ' || encode(checksum, 'hex') FROM _sqlx_migrations WHERE success ORDER BY version")"

if [ "$expected" != "$applied" ]; then
  echo "로컬 DB의 마이그레이션 기록이 migrations/와 다릅니다. 로컬 API를 최신 코드로 한 번 띄운 뒤 다시 실행하세요." >&2
  diff <(echo "$expected") <(echo "$applied") >&2 || true
  exit 1
fi

docker compose exec -T db pg_dump -U device_lover -d device_lover \
  --format=custom --no-owner --no-privileges --no-comments \
  --exclude-table-data='admin_*' \
  --exclude-table-data=users \
  --exclude-table-data=route_miss_events \
  --exclude-table-data=device_popularity_daily \
  > "$OUT"

echo "내보냈습니다: $OUT"
psql_db -c "SELECT 'devices ' || count(*) FROM device_models UNION ALL SELECT 'cameras ' || count(*) FROM camera_models UNION ALL SELECT 'latest migration ' || max(version) FROM _sqlx_migrations"
