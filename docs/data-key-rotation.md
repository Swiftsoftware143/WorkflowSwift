# Data-encryption key rotation — operator procedure

This is the runbook for WorkflowSwift's credential-at-rest envelope (`enc:v2:<version>:<base64>`),
owned by PART-B step 8. Load it before rotating, or before touching any `DATA_ENC_KEY_V*` variable.

## The model (one paragraph)

Every credential column is sealed with **AES-256-GCM in the app**, under a **versioned data-encryption
key (DEK)** that lives only in the process environment — `DATA_ENC_KEY_V1`, `DATA_ENC_KEY_V2`, …,
each 64 hex chars (32 bytes). The key used to encrypt a row is recorded in the row's `key_version`
column **and** in the value's own prefix (`enc:v2:<version>:…`), so a read is self-describing and a
rotation is a version bump + re-encrypt, never a re-derive. `DATA_ENC_KEY_ACTIVE` names the version
new writes seal under (defaults to the highest `V<n>` present). The tenant-scoped derivation
`SHA256(dek || ":" || tenant_id)` means a row copied into another tenant's row cannot be opened.

## Where the keys live

* `/etc/swift/env/workflowswift.env` (0600, root-only) — the env file the container loads.
* Backup policy (fleet rule S11): newest **two** env-vault backups per app, nothing older than 90
  days. A DEK is a credential: back it up, never echo it into a log, a card, or chat.

## Pre-flight (do NOT skip)

1. **Only after a scratch drill is recorded.** The card (t_46a4e780) is explicit: never rotate
   production keys without the scratch-copy drill recorded first.
2. The app is healthy: `curl -s http://127.0.0.1:8085/api/v1/health` → 200.
3. You have a database backup from *before* the rotation (a rollback target that still decrypts
   under the current key).

## The drill (scratch copy — run first, every time)

```bash
cd /opt/swift/apps/WorkflowSwift
# 1. generate the NEW DEK (version N+1), never reuse an old one
NEW=$(openssl rand -hex 32)
# 2. take a scratch copy of the live DB
bash scripts/rotate-data-keys.sh --scratch "$NEW"   # creates workflowswift_rot_scratch, runs the drill, reports
```

The script: dumps `workflowswift` into a scratch database, runs the in-crate rotation drill
(`cargo test -- --ignored rotation_drill_scratch_copy` with `DATA_ENC_KEY_V1` + `DATA_ENC_KEY_V2`
set), and reports pass/fail. **Pass means** every `enc:v2:1:` row became `enc:v2:2:`, a read under
V2 round-trips, and a read under V1 alone fails (the old key is inert).

## Rotating production (after the drill passes)

1. Add the new key and flip the active version in the env file, then redeploy so the running
   container sees them:

   ```bash
   # in /etc/swift/env/workflowswift.env:
   #   DATA_ENC_KEY_V2=<new 64-hex>      (the NEW key)
   #   DATA_ENC_KEY_ACTIVE=2             (new writes now seal under V2)
   # KEEP DATA_ENC_KEY_V1 present so existing V1 rows still decrypt during the transition.
   ```

2. Run the rotation against production (idempotent — only rows whose embedded version != active are
   re-sealed, round-trip-verified per row):

   ```bash
   bash scripts/rotate-data-keys.sh --live
   ```

3. Prove it live: a credential read path still returns the decrypted value (the send/mask path), and
   the `key_version` histogram shows every row at `2`:

   ```sql
   SELECT key_version, count(*) FROM api_keys GROUP BY 1;   -- expect one row: 2, N
   ```

4. **Soak, then retire V1.** Keep `DATA_ENC_KEY_V1` for one deploy cycle so a rolling restore never
   hits a row it cannot open. Once the histogram is fully at `2`, remove `DATA_ENC_KEY_V1` and
   `DATA_ENC_KEY_ACTIVE` (or set it to the new default) and redeploy. A row still sealed under a
   retired key reads as empty (the caller reports "no credential") — that is the correct fail-safe,
   not a crash.

## Rollback

* **Schema**: delete the migration row `DELETE FROM _migrations WHERE filename LIKE '155_%'`, drop
  the `key_version` columns, and re-apply the pre-step-8 `enc:v1:` guard DDL. The boot re-wrap is
  the data-transform half; with the old keys still in the env it converges back on the next boot.
* **Data**: restore the pre-rotation dump (taken in pre-flight step 3), then redeploy with the old
  `DATA_ENC_KEY_ACTIVE` so the app seals under the key that dump expects.

## Failure modes

* `enc:v2:<version>:` with a version whose `DATA_ENC_KEY_V<n>` is missing → read returns empty
  (the caller reports "no credential"), write still works. Add the missing key or rotate.
* A row that fails the round-trip during rotation is left untouched and counted as a failure — it is
  never overwritten with an unverifiable value.
* A non-`enc:v2:` / non-`enc:v1:` value is a legacy plaintext row; the boot re-wrap seals it.
