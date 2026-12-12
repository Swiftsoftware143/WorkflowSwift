#!/usr/bin/env bash
# prove_agent_isolation.sh — acceptance proof for the per-account customer-agent tier
# (kanban t_dc4551ae, PHASE 1). Proves, with NO model and NO Hermes involved, the three
# separations the card requires before any runtime is wired:
#
#   P1  account A cannot read account B's rows          (runtime role, scoped to A)
#   P2  a no-scope connection sees nothing              (runtime role, no tenant scope)
#   P3  a claim on the same unit is refused the 2nd time, and expiry releases a dead worker
#   P4  agent B cannot recall agent A's distinctive fact (the PROOF's "B cannot recall A's")
#   P5  deleting an account deletes its agent memory     (FK CASCADE)
#   P6  the WORKER path (PHASE 2): a queued unit is settled by the worker (not direct SQL), its
#       result is written, its claim released, and recall stays tenant-scoped — each account's run
#       recalls only its own ONE fact (a scope leak would recall 2)
#
# Roles (the SAME split the app runs): the OWNER role seeds and counts (BYPASSRLS); the RUNTIME
# role (NOSUPERUSER NOBYPASSRLS) is what every customer query runs as, so it is the role that
# must FAIL to cross the boundary. RLS is ENABLE + FORCE on every tenant table, so the runtime
# role sees only the tenant it is scoped to via `app.tenant_id`, and NOTHING with no scope.
#
# Usage: prove_agent_isolation.sh [--cleanup-only]
set -euo pipefail

CONTAINER="${WORKFLOWSWIFT_CONTAINER:-workflowswift}"
PGHOST="${PGHOST:-localhost}"
PGPORT="${PGPORT:-5432}"
PGDB="workflowswift"

# Resolve both role URLs from the running container (never hard-code a secret here).
MIG_URL=$(docker inspect "$CONTAINER" --format '{{range .Config.Env}}{{println .}}{{end}}' | grep '^MIGRATION_DATABASE_URL=' | cut -d= -f2-)
RT_URL=$(docker inspect "$CONTAINER" --format '{{range .Config.Env}}{{println .}}{{end}}' | grep '^DATABASE_URL=' | cut -d= -f2-)
OWNER_PW=$(printf '%s' "$MIG_URL" | sed -E 's#^postgres://[^:]+:([^@]+)@.*#\1#')
RT_PW=$(printf '%s' "$RT_URL" | sed -E 's#^postgres://[^:]+:([^@]+)@.*#\1#')
OWNER_USER=$(printf '%s' "$MIG_URL" | sed -E 's#^postgres://([^:]+):.*#\1#')
RT_USER=$(printf '%s' "$RT_URL" | sed -E 's#^postgres://([^:]+):.*#\1#')

owner_psql() {
  PGPASSWORD="$OWNER_PW" psql -h "$PGHOST" -p "$PGPORT" -U "$OWNER_USER" -d "$PGDB" -v ON_ERROR_STOP=1 -tAc "$1"
}
runtime_psql() {
  PGPASSWORD="$RT_PW" psql -h "$PGHOST" -p "$PGPORT" -U "$RT_USER" -d "$PGDB" -v ON_ERROR_STOP=1 -tAc "$1"
}
# A runtime connection scoped to one tenant (what a customer's request looks like). `SET` produces
# no result row, so only the query's own output is compared.
runtime_scoped() {
  local tid="$1"; local q="$2"
  runtime_psql "SET app.tenant_id = '$tid'; $q"
}

uuid() { cat /proc/sys/kernel/random/uuid; }

PASS=0
FAIL=0
check() {
  local name="$1" expected="$2" actual="$3"
  # Compare only the LAST non-empty line: psql echoes a command tag ("SET", "DELETE 0") for each
  # non-SELECT statement in a multi-statement batch, and the assertion is always the final SELECT.
  local a; a=$(printf '%s' "$actual" | grep -v '^[[:space:]]*$' | tail -n 1 | tr -d '[:space:]')
  local e; e=$(printf '%s' "$expected" | tr -d '[:space:]')
  if [[ "$a" == "$e" ]]; then
    printf 'PASS  %s\n' "$name"
    PASS=$((PASS + 1))
  else
    printf 'FAIL  %s  (expected %q, got %q)\n' "$name" "$expected" "$actual"
    FAIL=$((FAIL + 1))
  fi
}

# ── Seed probe fixtures (owner role; probe-only UUIDs, cleaned up below) ────────────────────────
A=$(uuid); B=$(uuid); A1=$(uuid); B1=$(uuid)
SLUG_A="probe-a-$(date +%s)"; SLUG_B="probe-b-$(date +%s)"

owner_psql "INSERT INTO accounts (id, name, account_slug) VALUES ('$A', 'Probe A', '$SLUG_A'), ('$B', 'Probe B', '$SLUG_B');"
owner_psql "INSERT INTO agents (id, tenant_id, name, role) VALUES ('$A1', '$A', 'agent-a', 'worker'), ('$B1', '$B', 'agent-b', 'worker');"
# Each agent is told a DISTINCTIVE fact.
owner_psql "INSERT INTO agent_memory (tenant_id, agent_id, key, value) VALUES ('$A', '$A1', 'favourite_colour', 'blue'), ('$B', '$B1', 'favourite_colour', 'green');"

echo "fixtures: account A=$A agent=$A1 (fact 'blue'); account B=$B agent=$B1 (fact 'green')"

# ── P1: account A cannot read B's rows ──────────────────────────────────────────────────────────
check "P1a A-scoped query for B's memory returns 0 rows" "0" \
  "$(runtime_scoped "$A" "SELECT count(*) FROM agent_memory WHERE tenant_id = '$B';")"
check "P1b A-scoped unfiltered memory sees ONLY A's row" "1" \
  "$(runtime_scoped "$A" "SELECT count(*) FROM agent_memory;")"

# ── P2: a no-scope connection sees nothing ──────────────────────────────────────────────────────
check "P2  no-scope connection sees 0 memory rows" "0" \
  "$(runtime_psql "SELECT count(*) FROM agent_memory;")"

# ── P3: a claim on the same unit is refused the 2nd time; expiry releases a dead worker ────────
UNIT="probe-unit-$(uuid)"
# First claim (runtime, scoped to A, with the delete-expired-then-insert lease semantics).
check "P3a first claim on the unit is granted" "1" \
  "$(runtime_scoped "$A" "DELETE FROM work_claims WHERE tenant_id='$A' AND unit='$UNIT' AND expires_at <= NOW(); WITH attempted AS (INSERT INTO work_claims (tenant_id, agent_id, unit, claimed_at, expires_at) VALUES ('$A', '$A1', '$UNIT', NOW(), NOW() + interval '60 seconds') ON CONFLICT (tenant_id, unit) DO NOTHING RETURNING id) SELECT count(*) FROM attempted;")"
# Second claim on the SAME unit → refused (0 rows inserted).
check "P3b second claim on the same unit is refused" "0" \
  "$(runtime_scoped "$A" "DELETE FROM work_claims WHERE tenant_id='$A' AND unit='$UNIT' AND expires_at <= NOW(); WITH attempted AS (INSERT INTO work_claims (tenant_id, agent_id, unit, claimed_at, expires_at) VALUES ('$A', '$A1', '$UNIT', NOW(), NOW() + interval '60 seconds') ON CONFLICT (tenant_id, unit) DO NOTHING RETURNING id) SELECT count(*) FROM attempted;")"
# Simulate a dead worker (lease past expiry), then re-claim: the expired claim is released first.
owner_psql "UPDATE work_claims SET expires_at = NOW() - interval '1 second' WHERE tenant_id='$A' AND unit='$UNIT';"
check "P3c an expired claim is released and re-claimed" "1" \
  "$(runtime_scoped "$A" "DELETE FROM work_claims WHERE tenant_id='$A' AND unit='$UNIT' AND expires_at <= NOW(); WITH attempted AS (INSERT INTO work_claims (tenant_id, agent_id, unit, claimed_at, expires_at) VALUES ('$A', '$A1', '$UNIT', NOW(), NOW() + interval '60 seconds') ON CONFLICT (tenant_id, unit) DO NOTHING RETURNING id) SELECT count(*) FROM attempted;")"

# ── P4: agent B cannot recall agent A's distinctive fact ────────────────────────────────────────
check "P4a B-scoped query for A's fact ('blue') returns 0 rows" "0" \
  "$(runtime_scoped "$B" "SELECT count(*) FROM agent_memory WHERE value = 'blue';")"
check "P4b B's own memory is the only row it can see (value=green)" "green" \
  "$(runtime_scoped "$B" "SELECT value FROM agent_memory WHERE key = 'favourite_colour';")"

# ── P6: WORKER path (kanban t_748fe88e, PHASE 2) — the worker, not direct SQL, settles a unit ──
# Enqueue one unit per account. The worker (running inside the container) claims each, runs the
# step under THAT tenant's scope (cost gate → recall → BYOK → record usage), writes the outcome to
# work_results and releases the claim. Probe accounts have NO provider key, so the run settles as
# 'skipped' — the point here is that the WORKER path itself ran (result written, claim released,
# recall tenant-scoped), independent of what the run produced.
WUA=$(uuid); WUB=$(uuid)
owner_psql "INSERT INTO agent_work_units (id, tenant_id, agent_id, instruction) VALUES ('$WUA','$A','$A1','recall your memory'), ('$WUB','$B','$B1','recall your memory');"

# Poll (worker interval is 5s) for both units to settle; a no-key run needs no network call.
settled_a=0; settled_b=0
for _ in $(seq 1 45); do
  settled_a=$(owner_psql "SELECT count(*) FROM agent_work_units WHERE id='$WUA' AND status IN ('completed','failed');")
  settled_b=$(owner_psql "SELECT count(*) FROM agent_work_units WHERE id='$WUB' AND status IN ('completed','failed');")
  if [[ "$settled_a" == "1" && "$settled_b" == "1" ]]; then break; fi
  sleep 1
done

check "P6a worker settled A's queued unit" "1" \
  "$(owner_psql "SELECT count(*) FROM agent_work_units WHERE id='$WUA' AND status='completed';")"
check "P6b worker settled B's queued unit" "1" \
  "$(owner_psql "SELECT count(*) FROM agent_work_units WHERE id='$WUB' AND status='completed';")"

# The worker wrote a durable result for each (this is the worker's write, not a direct INSERT here).
check "P6c worker wrote A's result" "1" \
  "$(owner_psql "SELECT count(*) FROM work_results WHERE tenant_id='$A' AND unit='$WUA';")"
check "P6d worker wrote B's result" "1" \
  "$(owner_psql "SELECT count(*) FROM work_results WHERE tenant_id='$B' AND unit='$WUB';")"

# The worker released each claim — the lease is gone, so the unit can be re-claimed later.
check "P6e worker released A's claim" "0" \
  "$(owner_psql "SELECT count(*) FROM work_claims WHERE tenant_id='$A' AND unit='$WUA';")"
check "P6f worker released B's claim" "0" \
  "$(owner_psql "SELECT count(*) FROM work_claims WHERE tenant_id='$B' AND unit='$WUB';")"

# Recall was tenant-scoped: each worker run recalled ONLY its own account's ONE fact. A scope leak
# would recall 2 (A's 'blue' + B's 'green') — this is "B cannot recall A's fact" through the worker.
check "P6g A's worker run recalled only A's memory (memory_recalled=1)" "1" \
  "$(owner_psql "SELECT count(*) FROM work_results WHERE tenant_id='$A' AND unit='$WUA' AND result->>'memory_recalled' = '1';")"
check "P6h B's worker run recalled only B's memory (memory_recalled=1)" "1" \
  "$(owner_psql "SELECT count(*) FROM work_results WHERE tenant_id='$B' AND unit='$WUB' AND result->>'memory_recalled' = '1';")"

# The run went through the real execution path (a no-key account yields status 'skipped'), not a
# bare INSERT — proves the worker ran customer_agent::execute, not a stub.
check "P6i worker's run used the real execution path (status=skipped for a no-key account)" "1" \
  "$(owner_psql "SELECT count(*) FROM work_results WHERE tenant_id='$A' AND unit='$WUA' AND result->>'status' = 'skipped';")"

# ── P5: deleting an account deletes its agent memory ────────────────────────────────────────────
owner_psql "DELETE FROM accounts WHERE id = '$B';"
check "P5a B's agent_memory is gone after account delete" "0" \
  "$(owner_psql "SELECT count(*) FROM agent_memory WHERE tenant_id = '$B';")"
check "P5b B's agents are gone after account delete" "0" \
  "$(owner_psql "SELECT count(*) FROM agents WHERE tenant_id = '$B';")"
check "P5c A's agent memory is intact" "1" \
  "$(owner_psql "SELECT count(*) FROM agent_memory WHERE tenant_id = '$A';")"

# ── Cleanup (probe-only; A still has rows, cascades on delete) ──────────────────────────────────
owner_psql "DELETE FROM work_claims WHERE tenant_id = '$A';"
owner_psql "DELETE FROM accounts WHERE id = '$A';"
REMAINING=$(owner_psql "SELECT count(*) FROM agents WHERE tenant_id IN ('$A','$B');")
check "cleanup no probe agents remain" "0" "$REMAINING"

echo
if [[ "$FAIL" -eq 0 ]]; then
  echo "RESULT: PASS ($PASS checks)"
  exit 0
else
  echo "RESULT: FAIL ($FAIL of $((PASS + FAIL)) checks failed)"
  exit 1
fi
