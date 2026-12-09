-- fleet_audit.sql — WorkflowSwift mechanical conformance pack for ARCHITECTURE.md §1 rules 1-17
-- Fleet standard: /opt/swift/docs/ARCHITECTURE.md v1 (2026-12-07).
-- READ-ONLY. Emits findings (check_id | severity | object | detail) then a per-rule summary.
-- Usage:  psql -d workflowswift -f scripts/arch/fleet_audit.sql
-- Safe on live: no writes to app schema or data, no PII values read back (jsonb scan reads KEY NAMES
-- only). One session-local TEMP VIEW (`_audit_findings`) is created in pg_temp and auto-dropped on
-- disconnect; it never touches persistent storage.
--
-- Tenant-scoped table := carries a scoping column (tenant_id | aid | account_id) OR an FK to `accounts`.
-- Rule map (fleet standard §1):
--   R1  uuid PK, no sequential ints          R7  RLS ENABLE + FORCE + non-owner role
--   R2  tenant_id uuid NOT NULL              R8  published versions immutable
--   R3  timestamptz everywhere               R9  definition JSON schema_version + node uuid (write-path)
--   R4  status text + CHECK, no lifecycle    R10 JSON Schema validation at write        (write-path)
--   R5  tenant-leading indexes               R11 JSONB legal in 2 places + no secret/PII keys
--   R6  FK covering index + RESTRICT         R12 soft-delete partial index              (model: hard-delete+erasure)
--                                             R13 erasure tombstone erased_at
--                                             R14 migration ledger checksum
--                                             R15 no destructive DDL                    (migration lint)
--                                             R16 money numeric + no pg_enum
--                                             R17 this pack present + green
--
-- JSONB legal places (this pack's exemption list): a version body (`%version%.body` / `%version%.definition`),
-- `integration_config.*`, and the outbox envelope `outbound_delivery.payload` (sanctioned by §2(b) delivery_job).
-- Everything else is "JSONB creep" (trap #1) and is reported.

CREATE TEMP VIEW _audit_findings (rule, sev, obj, detail) AS
WITH t AS (
  SELECT c.oid, c.relname
  FROM pg_class c
  WHERE c.relnamespace = 'public'::regnamespace AND c.relkind = 'r'
),
tenant_tables AS (
  SELECT DISTINCT t.oid, t.relname FROM t
  WHERE EXISTS (
    SELECT 1 FROM information_schema.columns col
    WHERE col.table_schema = 'public' AND col.table_name = t.relname
      AND col.column_name IN ('tenant_id','aid','account_id'))
     OR EXISTS (
    SELECT 1 FROM pg_constraint con JOIN pg_class p ON p.oid = con.confrelid
    WHERE con.contype = 'f' AND con.conrelid = t.oid AND p.relname = 'accounts')
),
findings AS (
  -- R1: sequential integer PK (rule 1). `_migrations` is the bookkeeping ledger, excluded.
  SELECT 'R1' AS rule, 'HIGH' AS sev, t.relname AS obj,
         'integer primary key (sequential int, not a Rust uuid)' AS detail
  FROM t
  JOIN pg_index x ON x.indrelid = t.oid AND x.indisprimary
  JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = x.indkey[0]
  WHERE a.atttypid IN ('int2'::regtype,'int4'::regtype,'int8'::regtype)
    AND t.relname NOT LIKE '\_%'

  UNION ALL
  -- R2a: tenant-scoped table whose scoping column is not the literal `tenant_id` (rule 2)
  SELECT 'R2', 'HIGH', t.relname, 'scoping column is not tenant_id: '||col.column_name
  FROM t
  JOIN information_schema.columns col ON col.table_schema='public' AND col.table_name = t.relname
  WHERE col.column_name IN ('aid','account_id')
    AND NOT EXISTS (SELECT 1 FROM information_schema.columns c2
                    WHERE c2.table_schema='public' AND c2.table_name = t.relname
                      AND c2.column_name = 'tenant_id')

  UNION ALL
  -- R2b: scoping column nullable (rule 2 requires NOT NULL)
  SELECT 'R2', 'HIGH', col.table_name, 'scoping column '||col.column_name||' is nullable'
  FROM information_schema.columns col
  WHERE col.table_schema='public'
    AND col.column_name IN ('tenant_id','aid','account_id')
    AND col.is_nullable = 'YES'

  UNION ALL
  -- R3: timestamp without time zone (rule 3)
  SELECT 'R3', 'MEDIUM', table_name, column_name||' is timestamp WITHOUT time zone'
  FROM information_schema.columns
  WHERE table_schema='public' AND data_type = 'timestamp without time zone'

  UNION ALL
  -- R4a: text status column with no CHECK (rule 4)
  SELECT 'R4', 'MEDIUM', col.table_name, 'status column with no CHECK constraint'
  FROM information_schema.columns col
  WHERE col.table_schema='public' AND col.data_type='text'
    AND (col.column_name = 'status' OR col.column_name LIKE '%\_status')
    AND NOT EXISTS (SELECT 1 FROM pg_constraint k
                    WHERE k.contype='c' AND k.conrelid = ('public.'||quote_ident(col.table_name))::regclass
                      AND pg_get_constraintdef(k.oid) LIKE '%'||col.column_name||'%')

  UNION ALL
  -- R4b: lifecycle booleans (rule 4; aggregated per boolean name, informational)
  SELECT 'R4', 'LOW', column_name, count(*)||' tables use a lifecycle boolean (rule 4: status text + CHECK preferred)'
  FROM information_schema.columns
  WHERE table_schema='public' AND column_name IN ('is_active','is_archived','is_deleted','is_enabled','active')
  GROUP BY column_name

  UNION ALL
  -- R5: index on a tenant_id-table that does not lead with tenant_id (rule 5)
  SELECT 'R5', 'MEDIUM', c.relname, 'index does not lead with tenant_id: '||ic.relname
  FROM pg_index x
  JOIN pg_class c ON c.oid = x.indrelid
  JOIN pg_class ic ON ic.oid = x.indexrelid
  JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = x.indkey[0]
  WHERE c.relnamespace = 'public'::regnamespace AND c.relkind = 'r'
    AND NOT x.indisprimary AND x.indnatts > 0 AND a.attname <> 'tenant_id'
    AND EXISTS (SELECT 1 FROM information_schema.columns col
                WHERE col.table_schema='public' AND col.table_name = c.relname
                  AND col.column_name = 'tenant_id')

  UNION ALL
  -- R6a: FK with no covering (leading-column) index (rule 6)
  SELECT 'R6', 'MEDIUM', c.relname, 'FK without a leading-column index: '||con.conname
  FROM pg_constraint con
  JOIN pg_class c ON c.oid = con.conrelid
  WHERE con.contype='f' AND con.connamespace='public'::regnamespace
    AND NOT EXISTS (SELECT 1 FROM pg_index x WHERE x.indrelid = con.conrelid AND x.indkey[0] = con.conkey[1])

  UNION ALL
  -- R6b: FK delete rule not RESTRICT (rule 6; aggregated, informational — erasure cascade is deliberate)
  SELECT 'R6', 'LOW',
         CASE con.confdeltype WHEN 'c' THEN '(cascade)' ELSE '(set-null)' END,
         count(*)||' FK(s) are ON DELETE '
           ||CASE con.confdeltype WHEN 'c' THEN 'CASCADE' ELSE 'SET NULL' END
           ||' (rule 6 wants RESTRICT)'
  FROM pg_constraint con
  WHERE con.contype='f' AND con.connamespace='public'::regnamespace AND con.confdeltype IN ('c','n')
  GROUP BY con.confdeltype

  UNION ALL
  -- R7a: tenant table without RLS ENABLE (rule 7)
  SELECT 'R7', 'HIGH', tt.relname, 'tenant table without ROW LEVEL SECURITY'
  FROM tenant_tables tt JOIN pg_class c ON c.oid = tt.oid
  WHERE NOT c.relrowsecurity

  UNION ALL
  -- R7b: RLS enabled but not FORCED (rule 7)
  SELECT 'R7', 'HIGH', tt.relname, 'RLS enabled but not FORCED (owner would bypass silently)'
  FROM tenant_tables tt JOIN pg_class c ON c.oid = tt.oid
  WHERE c.relrowsecurity AND NOT c.relforcerowsecurity

  UNION ALL
  -- R7c: app role is superuser / bypassrls (rule 7 — RLS backstop inert)
  SELECT 'R7', 'HIGH', r.rolname,
         'app role rolsuper='||r.rolsuper||' rolbypassrls='||r.rolbypassrls||' — RLS backstop is inert until a non-owner role lands'
  FROM pg_roles r
  WHERE r.rolname = 'swift' AND (r.rolsuper OR r.rolbypassrls)

  UNION ALL
  -- R8: versioned table without an immutability guard (rule 8)
  SELECT 'R8', 'MEDIUM', t.relname, 'versioned table has no immutability guard (no UPDATE/DELETE-blocking trigger)'
  FROM t
  WHERE t.relname LIKE '%version%'
    AND NOT EXISTS (
      SELECT 1 FROM pg_trigger tg
      JOIN pg_proc p ON p.oid = tg.tgfoid
      WHERE tg.tgrelid = t.oid AND NOT tg.tgisinternal
        AND (p.proname ~ 'immut|protect|no_mutate' OR p.prosrc ILIKE '%RAISE EXCEPTION%immutable%'))

  UNION ALL
  -- R11a: jsonb outside the legal places (JSONB placement)
  SELECT 'R11', 'MEDIUM', col.table_name, 'jsonb outside the legal places: '||col.column_name
  FROM information_schema.columns col
  WHERE col.table_schema='public' AND col.udt_name='jsonb'
    AND NOT (col.table_name LIKE '%version%' AND col.column_name IN ('body','definition'))
    AND NOT (col.table_name = 'integration_config')
    AND NOT (col.table_name = 'outbound_delivery' AND col.column_name = 'payload')

  UNION ALL
  -- R11b: jsonb column whose NAME suggests secret/PII content (rule 11)
  SELECT 'R11', 'HIGH', col.table_name, 'jsonb column may carry secret/PII keys: '||col.column_name
  FROM information_schema.columns col
  WHERE col.table_schema='public' AND col.udt_name='jsonb'
    AND (col.column_name IN ('secrets','credentials','tokens','api_keys','passwords')
         OR col.column_name ~ '(api_key|password|secret_value|access_token|refresh_token|card_number)')

  UNION ALL
  -- R13: no erasure tombstone column anywhere (rule 13)
  SELECT 'R13', 'HIGH', '(schema)', 'no erased_at tombstone column found (rule 13)'
  WHERE NOT EXISTS (SELECT 1 FROM information_schema.columns
                    WHERE table_schema='public' AND column_name = 'erased_at')

  UNION ALL
  -- R14: migration ledger has no checksum column (rule 14)
  SELECT 'R14', 'HIGH', '_migrations', 'ledger has no checksum column — an edited applied migration is undetected drift'
  WHERE NOT EXISTS (SELECT 1 FROM information_schema.columns
                    WHERE table_schema='public' AND table_name='_migrations'
                      AND column_name IN ('checksum','sha256','file_hash'))

  UNION ALL
  -- R16a: float money (rule 16)
  SELECT 'R16', 'MEDIUM', table_name, 'floating-point money column: '||column_name||' '||udt_name
  FROM information_schema.columns
  WHERE table_schema='public' AND udt_name IN ('float4','float8')
    AND column_name ~ '(amount|price|cost|total|balance|revenue|fee|rate)'

  UNION ALL
  -- R16b: PG enum (rule 16)
  SELECT 'R16', 'LOW', ty.typname, 'PostgreSQL enum type (rule 16: text + CHECK)'
  FROM pg_type ty JOIN pg_namespace n ON n.oid = ty.typnamespace
  WHERE n.nspname='public' AND ty.typtype='e'
)
SELECT rule, sev, obj, detail FROM findings;

-- ─── FINDINGS (detail) ─────────────────────────────────────────────────────────
SELECT rule AS check_id, sev AS severity, obj AS object, detail
FROM _audit_findings
ORDER BY CASE sev WHEN 'HIGH' THEN 1 WHEN 'MEDIUM' THEN 2 WHEN 'LOW' THEN 3 ELSE 4 END, rule, obj;

-- ─── SUMMARY (one row per rule) ────────────────────────────────────────────────
WITH rule_names(rule, name, catalog_measurable) AS (
  VALUES
    ('R1','uuid PK, no sequential ints', true),
    ('R2','tenant_id uuid NOT NULL on tenant tables', true),
    ('R3','timestamptz everywhere', true),
    ('R4','status text + CHECK, no lifecycle booleans', true),
    ('R5','tenant-leading indexes', true),
    ('R6','FK covering index + RESTRICT', true),
    ('R7','RLS ENABLE + FORCE + non-owner role', true),
    ('R8','published versions immutable', true),
    ('R9','definition JSON schema_version + node uuid', false),
    ('R10','JSON Schema validation at write', false),
    ('R11','JSONB legal in 2 places + no secret/PII keys', true),
    ('R12','soft-delete partial index', false),
    ('R13','erasure tombstone erased_at', true),
    ('R14','migration ledger checksum', true),
    ('R15','no destructive DDL', false),
    ('R16','money numeric + no pg_enum', true),
    ('R17','fleet_audit.sql present + green', false)
)
SELECT rn.rule AS rule,
       rn.name AS rule_name,
       CASE
         WHEN rn.rule = 'R17' THEN
           CASE WHEN (SELECT count(*) FROM _audit_findings) = 0
                THEN 'PRESENT — all green'
                ELSE 'PRESENT — '||(SELECT count(*) FROM _audit_findings)||' finding(s) outstanding' END
         WHEN NOT rn.catalog_measurable THEN 'N/A'
         WHEN coalesce(f.n, 0) = 0 THEN 'PASS'
         ELSE 'FAIL' END AS status,
       coalesce(f.n, 0) AS findings
FROM rule_names rn
LEFT JOIN (SELECT rule, count(*) AS n FROM _audit_findings GROUP BY rule) f ON f.rule = rn.rule
ORDER BY substring(rn.rule from 2)::int;
