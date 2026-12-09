#!/usr/bin/env bash
# rotate-data-keys.sh — the DEK rotation drill (PART-B step 8).
#
# Run the drill on a SCRATCH copy first, every time, before touching production keys. The drill
# proves: (a) every enc:v2:1: row re-encrypts under version 2, (b) the OLD key (V1) becomes inert
# (cannot open a V2 ciphertext), and (c) reads/writes still work.
#
# Usage:
#   rotate-data-keys.sh --scratch <new_dek_hex>    # drill on a scratch copy (run FIRST, every time)
#
# See docs/data-key-rotation.md for the full operator procedure.
set -euo pipefail

cd "$(dirname "$0")/.."   # repo root

PG="swift-postgres"
APP_DB="workflowswift"
SCRATCH_DB="workflowswift_rot_scratch"

usage() { echo "usage: $0 --scratch <new_dek_hex>"; exit 2; }

[ $# -eq 2 ] || usage
MODE="$1"; NEW_DEK="$2"
[ "$MODE" = "--scratch" ] || usage

# The new DEK must be 64 hex chars = 32 bytes.
if ! [[ "$NEW_DEK" =~ ^[0-9a-fA-F]{64}$ ]]; then
    echo "error: new DEK must be 64 hex chars (32 bytes)" >&2
    exit 2
fi

# The CURRENT key (V1) comes from the live env file — it must be present for the scratch copy to
# still decrypt.
CUR_V1=$(grep -E '^DATA_ENC_KEY_V1=' /etc/swift/env/workflowswift.env | cut -d= -f2- | tr -d '\r')
if [ -z "$CUR_V1" ]; then
    echo "error: DATA_ENC_KEY_V1 not found in /etc/swift/env/workflowswift.env" >&2
    exit 2
fi

# The OWNING-role URL (has the real `swift` password) drives the host-side pg tools.
MIGURL=$(grep -E '^MIGRATION_DATABASE_URL=' /etc/swift/env/workflowswift.env | cut -d= -f2- | tr -d '\r')
if [ -z "$MIGURL" ]; then
    echo "error: MIGRATION_DATABASE_URL not found in /etc/swift/env/workflowswift.env" >&2
    exit 2
fi
SCRATCH_URL="${MIGURL%/workflowswift}/$SCRATCH_DB"
# The pg client binaries and the drill both prefer IPv4; `localhost` may resolve to ::1 first,
# which this Postgres does not listen on.
SCRATCH_URL="${SCRATCH_URL/localhost/127.0.0.1}"

echo "==> creating scratch copy $SCRATCH_DB from $APP_DB"
psql "$MIGURL" -c "DROP DATABASE IF EXISTS $SCRATCH_DB" >/dev/null 2>&1 || true
psql "$MIGURL" -c "CREATE DATABASE $SCRATCH_DB"
pg_dump "$MIGURL" | psql -q "$SCRATCH_URL"

echo "==> running the rotation drill (V1 -> V2) against the scratch copy"
set +e
DATA_ENC_KEY_V1="$CUR_V1" \
DATA_ENC_KEY_V2="$NEW_DEK" \
DATA_ENC_KEY_ACTIVE=2 \
DATABASE_URL="$SCRATCH_URL" \
cargo test --quiet -- --ignored rotation_drill_scratch_copy --nocapture
rc=$?
set -e

echo "==> dropping scratch copy $SCRATCH_DB"
psql "$MIGURL" -c "DROP DATABASE IF EXISTS $SCRATCH_DB" >/dev/null 2>&1

if [ "$rc" -eq 0 ]; then
    echo "DRILL PASSED — V2 re-encrypts, old key (V1) is inert, reads/writes work."
else
    echo "DRILL FAILED — see the test output above. Production keys were NOT touched." >&2
fi
exit "$rc"
