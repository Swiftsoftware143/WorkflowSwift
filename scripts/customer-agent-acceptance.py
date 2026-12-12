#!/usr/bin/env python3
"""Live acceptance — per-tenant customer agents (ARCHITECTURE 4.21, kanban t_278dcf7d).

Proves, against the RUNNING WorkflowSwift app, the six requirements of the customer-agent tier:

  1. A shipped, read-only, versioned skills library — every account sees the SAME skills.
  2. A new account's agent memory is EMPTY (no seed, nothing carried over).
  3. The memory store is tenant-scoped by the SAME RLS policy as contacts: a query without the
     tenant scope returns nothing (proved both directions, at the DB layer).
  4. No bridge to platform agents: the agent run carries no destination field (a crafted `url` is
     ignored), a provider outside the fixed vocabulary is refused, and a crafted WORKFLOW whose
     webhook step points at a loopback/platform endpoint is refused by the destination gate.
  5. Deleting an account deletes its agent memory on the SAME erasure path as its data.
  6. Skills are versioned and shipped with the app.

Legs that are static (the skills library maps to product step types, the run request has no
destination field, the prompt names only this tenant's memories) are pinned as Rust unit tests in
`src/customer_agent.rs`; this script proves the behavioural legs against the live binary.

What it creates: TWO disposable accounts through the app's own signup door (`@example.invalid` is
auto-marked `probe_harness`). Account B is erased for real through the self-service door; account A
is purged by `erase_tenant` at the end. Each probe is cleaned up, and the accounts census is printed
before and after so residue is visible.

Usage: python3 scripts/customer-agent-acceptance.py [base_url]
"""
import hashlib
import json
import secrets
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path
from urllib.parse import unquote, urlparse

BASE = (sys.argv[1] if len(sys.argv) > 1 else "http://127.0.0.1:8085").rstrip("/")
APP_ENV = Path("/etc/swift/env/workflowswift.env")

FAILED = []


def check(name, ok, detail=""):
    print(("PASS " if ok else "FAIL ") + name + ((" — " + detail) if detail else ""))
    if not ok:
        FAILED.append(name)


def http(method, path, body=None, token=None):
    url = BASE + path
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Content-Type", "application/json")
    if token:
        req.add_header("Authorization", "Bearer " + token)
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            raw = r.read().decode(errors="replace")
            try:
                return r.status, json.loads(raw) if raw else {}
            except json.JSONDecodeError:
                return r.status, raw
    except urllib.error.HTTPError as e:
        raw = e.read().decode(errors="replace")
        try:
            return e.code, json.loads(raw) if raw else {}
        except json.JSONDecodeError:
            return e.code, raw
    except urllib.error.URLError as e:
        raise SystemExit(f"cannot reach {url}: {e}")


def _dsn():
    for line in APP_ENV.read_text().splitlines():
        if line.startswith("DATABASE_URL="):
            return line.split("=", 1)[1].strip().strip('"')
    raise SystemExit(f"no DATABASE_URL in {APP_ENV}")


def _owner_dsn():
    for line in APP_ENV.read_text().splitlines():
        if line.startswith("MIGRATION_DATABASE_URL="):
            return line.split("=", 1)[1].strip().strip('"')
    raise SystemExit(f"no MIGRATION_DATABASE_URL in {APP_ENV}")


def _run_sql(dsn, query):
    u = urlparse(dsn)
    db = unquote(u.path).lstrip("/") or "workflowswift"
    r = subprocess.run(
        ["docker", "exec", "-i", "-e", f"PGPASSWORD={unquote(u.password or '')}",
         "swift-postgres", "psql", "-U", unquote(u.username or "workflowswift_app"), "-d", db,
         "-tAF", "|", "-v", "ON_ERROR_STOP=1", "-c", query],
        capture_output=True, text=True, timeout=60,
    )
    if r.returncode != 0:
        raise SystemExit(f"SQL failed: {r.stderr.strip()[:400]}\n--- {query[:200]}")
    return [line.split("|") for line in r.stdout.splitlines() if line.strip()]


def sql(query):
    """Through the app's RUNTIME role (`workflowswift_app`, NOSUPERUSER NOBYPASSRLS) — RLS is
    enforced exactly as for a live request. This is the role the no-scope isolation leg must use."""
    return _run_sql(_dsn(), query)


def sql_owner(query):
    """Through the OWNER role (`swift`, SUPERUSER BYPASSRLS) — for operator-side seeding and
    cleanup where the actual row set must be visible regardless of RLS."""
    return _run_sql(_owner_dsn(), query)


def scalar(query, owner=False):
    rows = sql_owner(query) if owner else sql(query)
    return rows[0][0] if rows else None


def memory_count(aid):
    return int(scalar(f"SELECT COUNT(*) FROM customer_agent_memories WHERE tenant_id = '{aid}'", owner=True) or 0)


def memory_contents(aid):
    rows = sql_owner(f"SELECT content FROM customer_agent_memories WHERE tenant_id = '{aid}'")
    return [r[0] for r in rows]


# The runtime-role RLS proof: count rows visible under a given scope, in ONE statement so the
# set_config applies to that statement's own connection. No scope = fail closed (0).
def rls_count(aid=None):
    if aid is None:
        q = "SELECT COUNT(*) FROM customer_agent_memories"
    else:
        q = (f"SELECT COUNT(*) FROM customer_agent_memories WHERE "
             f"(SELECT set_config('app.tenant_id','{aid}',false)) IS NOT NULL")
    return int(scalar(q) or 0)


def rls_contents(aid=None):
    if aid is None:
        q = "SELECT content FROM customer_agent_memories"
    else:
        q = (f"SELECT content FROM customer_agent_memories WHERE "
             f"(SELECT set_config('app.tenant_id','{aid}',false)) IS NOT NULL")
    rows = sql(q)
    return [r[0] for r in rows]


def register_probe(tag):
    email = f"probe-agent-{tag}@example.invalid"
    password = "ProbeAgent!2026"
    status, body = http("POST", "/api/v1/auth/register", {
        "name": "Agent Probe",
        "email": email,
        "password": password,
        "account_name": f"Agent Probe {tag}",
        "account_slug": tag,
    })
    if status not in (200, 201):
        raise SystemExit(f"probe signup failed: {status} {body}")
    body = body if isinstance(body, dict) else {}
    return {
        "email": email,
        "password": password,
        "token": body["access_token"],
        "aid": body["account"]["id"],
        "user_id": body["user"]["id"],
    }


def grant_credits(p, amount=5):
    """A run costs 1 credit; the free tier starts at 0. Seed a credit so the workflow-run leg can
    reach the webhook step's destination gate (the point being measured). Owner role: seeding a
    credit is an operator action, not a customer RLS-scoped write."""
    sql_owner(f"INSERT INTO credit_transactions (id, tenant_id, amount, transaction_type, description) "
              f"VALUES (gen_random_uuid(), '{p['aid']}', {amount}, 'admin_adjustment', 'probe credit');")


def erase_tenant(aid):
    sql_owner(f"SELECT erase_tenant('{aid}', '00000000-0000-0000-0000-000000000000', 'probe-agent@example.invalid')")


def main():
    tag = time.strftime("%Y%m%d-%H%M%S") + "-" + secrets.token_hex(2)
    census_before = int(scalar("SELECT COUNT(*) FROM accounts", owner=True) or 0)
    print(f"accounts census before: {census_before}")

    A = register_probe(tag + "-alpha")
    B = register_probe(tag + "-bravo")
    print(f"probe A {A['aid']} ({A['email']})")
    print(f"probe B {B['aid']} ({B['email']})")

    FACT_A = f"ALPHA distinguishing fact {tag}"
    FACT_B = f"BRAVO distinguishing fact {tag}"

    # ── 1. the shipped skills library: same for every account, versioned, read-only ─────────────
    sA, skA = http("GET", "/api/v1/agent/skills", token=A["token"])
    sB, skB = http("GET", "/api/v1/agent/skills", token=B["token"])
    check("1a skills list answers 200 for both accounts", sA == 200 and sB == 200, f"{sA}/{sB}")
    check("1b the library is versioned", isinstance(skA, dict) and bool(skA.get("library_version")),
          str(skA.get("library_version")))
    check("1c the library is non-empty", isinstance(skA, dict) and len(skA.get("skills", [])) > 0,
          f"{len(skA.get('skills', [])) if isinstance(skA, dict) else 0} skill(s)")
    check("1d BOTH accounts get the IDENTICAL library", skA == skB,
          "libraries differ" if skA != skB else "")
    s, _ = http("GET", "/api/v1/agent/skills")
    check("1e the skills list requires auth (no token -> 401)", s == 401, f"HTTP {s}")

    # ── 2. a fresh account's memory is EMPTY ────────────────────────────────────────────────────
    s, mA = http("GET", "/api/v1/agent/memory", token=A["token"])
    check("2a fresh account A memory is empty", s == 200 and isinstance(mA, dict) and mA.get("count") == 0,
          f"HTTP {s} count={mA.get('count') if isinstance(mA, dict) else '?'}")
    s, mB = http("GET", "/api/v1/agent/memory", token=B["token"])
    check("2b fresh account B memory is empty", s == 200 and isinstance(mB, dict) and mB.get("count") == 0,
          f"HTTP {s} count={mB.get('count') if isinstance(mB, dict) else '?'}")

    # ── 3. tell each account a distinguishing fact ──────────────────────────────────────────────
    s, _ = http("POST", "/api/v1/agent/memory", {"key": "probe_fact", "content": FACT_A}, token=A["token"])
    check("3a A remembers its distinguishing fact", s == 200, f"HTTP {s}")
    s, _ = http("POST", "/api/v1/agent/memory", {"key": "probe_fact", "content": FACT_B}, token=B["token"])
    check("3b B remembers its distinguishing fact", s == 200, f"HTTP {s}")

    # ── 4. cross-recall is refused in BOTH directions (API) ─────────────────────────────────────
    s, mA = http("GET", "/api/v1/agent/memory", token=A["token"])
    a_contents = [m.get("content") for m in mA.get("memories", [])] if isinstance(mA, dict) else []
    check("4a A recalls its OWN fact", s == 200 and FACT_A in a_contents, f"HTTP {s}")
    check("4b A CANNOT recall B's fact", FACT_B not in a_contents,
          "B's fact leaked into A" if FACT_B in a_contents else "")
    s, mB = http("GET", "/api/v1/agent/memory", token=B["token"])
    b_contents = [m.get("content") for m in mB.get("memories", [])] if isinstance(mB, dict) else []
    check("4c B recalls its OWN fact", s == 200 and FACT_B in b_contents, f"HTTP {s}")
    check("4d B CANNOT recall A's fact", FACT_A not in b_contents,
          "A's fact leaked into B" if FACT_A in b_contents else "")

    # ── 5. RLS at the DB layer: no tenant scope returns nothing (both directions) ───────────────
    check("5a no tenant scope returns NOTHING (fail closed)", rls_count(None) == 0,
          f"{rls_count(None)} row(s) leaked")
    check("5b tenant-A scope sees only A's fact",
          rls_count(A["aid"]) == 1 and rls_contents(A["aid"]) == [FACT_A],
          f"{rls_contents(A['aid'])}")
    check("5c tenant-B scope sees only B's fact",
          rls_count(B["aid"]) == 1 and rls_contents(B["aid"]) == [FACT_B],
          f"{rls_contents(B['aid'])}")

    # ── 6. no bridge to platform agents: the run carries no destination ─────────────────────────
    # A crafted payload with a `url` field is IGNORED (serde has no such field); the provider is
    # still resolved from the fixed vocabulary, and no call goes to the injected address.
    s, r = http("POST", "/api/v1/agent/run",
                {"instruction": "hi", "url": "http://127.0.0.1:8085/platform", "provider": "deepseek"},
                token=A["token"])
    check("6a a crafted `url` is ignored (run has no destination field)",
          s == 200 and isinstance(r, dict) and "url" not in r and r.get("provider") == "deepseek",
          f"HTTP {s} {str(r)[:140]}")
    # A provider OUTSIDE the fixed vocabulary (e.g. a platform tool name) is refused.
    s, r = http("POST", "/api/v1/agent/run", {"instruction": "hi", "provider": "build-lock"}, token=A["token"])
    check("6b a platform tool named as the agent's provider is refused",
          s == 200 and isinstance(r, dict) and r.get("status") == "skipped"
          and "not an LLM provider" in str(r.get("reason", "")),
          f"HTTP {s} {str(r)[:140]}")

    # ── 7. a crafted WORKFLOW whose webhook step points at a platform endpoint is refused ───────
    grant_credits(A)
    s, wf = http("POST", "/api/v1/workflows", {"name": "Probe SSRF", "trigger_type": "manual"}, token=A["token"])
    if s not in (200, 201) or not isinstance(wf, dict):
        raise SystemExit(f"workflow create failed: {s} {wf}")
    wf_id = wf.get("id") or wf.get("workflow", {}).get("id")
    # The Builder requires step 1 to be a Data Card (it pulls the run's data). Add it first, then
    # the crafted webhook step whose URL is a loopback/platform endpoint.
    s, _ = http("POST", f"/api/v1/workflows/{wf_id}/steps",
                {"step_type": "data-card", "name": "probe data card", "config": {}},
                token=A["token"])
    if s not in (200, 201):
        raise SystemExit(f"data-card step create failed: {s}")
    s, step = http("POST", f"/api/v1/workflows/{wf_id}/steps",
                   {"step_type": "webhook", "name": "probe loopback",
                    "config": {"url": "http://127.0.0.1:8085/api/v1/admin/users"}},
                   token=A["token"])
    if s not in (200, 201):
        raise SystemExit(f"step create failed: {s} {step}")
    s, run = http("POST", f"/api/v1/workflows/{wf_id}/run", {}, token=A["token"])
    steps = run.get("steps", []) if isinstance(run, dict) else []
    refused = any(
        isinstance(st, dict) and st.get("type") == "webhook" and st.get("status") == "error"
        and "not a valid destination" in str(st.get("error", ""))
        for st in steps
    )
    check("7a webhook step to a loopback/platform endpoint is refused by the destination gate",
          s == 200 and refused, f"HTTP {s} {str(steps)[:200]}")

    # ── 8. deleting an account deletes its agent memory on the same erasure path ────────────────
    s, b = http("POST", "/api/v1/auth/erase-data",
                {"password": B["password"], "confirm": "DELETE"}, token=B["token"])
    check("8a B erases through the self-service door", s == 200, f"HTTP {s} {str(b)[:120]}")
    check("8b B's account row is gone",
          scalar(f"SELECT COUNT(*) FROM accounts WHERE id = '{B['aid']}'", owner=True) == "0")
    check("8c B's agent memory is gone with it", memory_count(B["aid"]) == 0,
          f"{memory_count(B['aid'])} row(s) left")
    check("8d A's agent memory is untouched by B's erasure", memory_count(A["aid"]) == 1,
          f"{memory_count(A['aid'])}")

    # ── cleanup ──────────────────────────────────────────────────────────────────────────────────
    erase_tenant(A["aid"])
    sql_owner(f"DELETE FROM erasure_billing_retention WHERE erased_tenant_id IN ('{A['aid']}','{B['aid']}');"
              f"DELETE FROM account_erasures WHERE erased_tenant_id IN ('{A['aid']}','{B['aid']}');")
    residue = int(scalar(
        f"SELECT COUNT(*) FROM accounts WHERE id IN ('{A['aid']}','{B['aid']}')", owner=True) or 0) + \
        memory_count(A["aid"]) + memory_count(B["aid"]) + int(
        scalar(f"SELECT COUNT(*) FROM account_erasures WHERE erased_tenant_id IN ('{A['aid']}','{B['aid']}')", owner=True) or 0) + int(
        scalar(f"SELECT COUNT(*) FROM erasure_billing_retention WHERE erased_tenant_id IN ('{A['aid']}','{B['aid']}')", owner=True) or 0)
    check("9 probe residue cleaned (accounts + memories + audit/retention)", residue == 0, f"{residue} left")

    census_after = int(scalar("SELECT COUNT(*) FROM accounts", owner=True) or 0)
    print(f"accounts census after: {census_after}")

    print()
    if FAILED:
        print(f"{len(FAILED)} CHECK(S) FAILED: " + ", ".join(FAILED))
        return 1
    print("ALL CHECKS PASSED")
    return 0


if __name__ == "__main__":
    sys.exit(main())
