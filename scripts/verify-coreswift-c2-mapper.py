#!/usr/bin/env python3
"""verify-coreswift-c2-mapper.py — the four gates of the C2 field mapper (kanban t_addbe2d6, §8).

Proves, against the RUNNING workflowswift container, that the mapper's four surfaces all move real
data (§9.4):

  UI -> API   PUT /api/v1/integrations/coreswift/sync stores a mapping; GET .../status reads it back.
  API -> MCP  workflowswift_get_coreswift_sync returns the mapping the API just stored.
  MCP -> DB   workflowswift_set_coreswift_sync writes a new mapping into accounts.settings.
  API field   GET .../coreswift/fields and .../whoami answer 400 with the refusal sentence for a
              disconnected account (never a bare 500) — the live-fields proxy is wired.
  UI + guide  the served www-admin carries the CoreSwift Sync module, its screen dispatch, the
              inline guide entry and the admin-guide endpoint rows.

A probe account is minted DIRECTLY in the database (probe_harness='t_addbe2d6') — no mail, no
signup, no spent credits, and nothing reaches the live CoreSwift hub (sync stays disabled). The
probe account and every probe row are deleted at the end; residue is reported.

Never prints a full key.

Usage: python3 scripts/verify-coreswift-c2-mapper.py [base_url]
Exit 0 = every check passed. 1 = at least one failed (printed).
"""
from __future__ import annotations

import hashlib
import json
import secrets
import subprocess
import sys
import urllib.error
import urllib.request

BASE = (sys.argv[1] if len(sys.argv) > 1 else "http://127.0.0.1:8085").rstrip("/")
CONTAINER = "workflowswift"
DB = "workflowswift"
PROBE = "t_addbe2d6"
MARKER = "probe_t_addbe2d6"
UA = "workflowswift-c2-mapper-acceptance/1.0"

FAILED: list[str] = []


def check(name: str, ok: bool, detail: str = "") -> None:
    print(("PASS " if ok else "FAIL ") + name + ((" — " + detail) if detail and not ok else ""))
    if not ok:
        FAILED.append(name)


def pgpassword() -> str:
    r = subprocess.run(
        ["docker", "inspect", CONTAINER, "--format",
         "{{range .Config.Env}}{{println .}}{{end}}"],
        capture_output=True, text=True, timeout=30,
    )
    for line in r.stdout.splitlines():
        if line.startswith("DATABASE_URL=postgres://swift:"):
            return line[len("DATABASE_URL=postgres://swift:"):].split("@")[0]
    raise SystemExit("no DATABASE_URL in container env")


PGPASSWORD = pgpassword()


def sql(sql_text: str) -> str:
    r = subprocess.run(
        ["docker", "exec", "-e", f"PGPASSWORD={PGPASSWORD}", "swift-postgres",
         "psql", "-U", "swift", "-d", DB, "-tA", "-v", "ON_ERROR_STOP=1", "-c", sql_text],
        capture_output=True, text=True, timeout=60,
    )
    if r.returncode != 0:
        raise SystemExit(f"SQL failed: {r.stderr.strip()[:400]}\n--- {sql_text[:200]}")
    return r.stdout.strip()


def scalar(sql_text: str) -> str:
    out = sql(sql_text)
    return out.splitlines()[0] if out else ""


def sha256_hex(raw: str) -> str:
    return hashlib.sha256(raw.encode()).hexdigest()


def http(method: str, path: str, body=None, api_key: str | None = None):
    url = BASE + path
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Content-Type", "application/json")
    req.add_header("User-Agent", UA)
    if api_key:
        req.add_header("Authorization", "Bearer " + api_key)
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


def rpc(token: str, method: str, params=None, ident=1):
    payload = {"jsonrpc": "2.0", "id": ident, "method": method}
    if params is not None:
        payload["params"] = params
    return http("POST", "/mcp", payload, api_key=token)


def call(token: str, tool: str, args: dict | None = None):
    _, body = rpc(token, "tools/call", {"name": tool, "arguments": args or {}}, ident=100)
    result = body.get("result") or {}
    payload = result.get("structuredContent")
    if payload is None:
        text = (result.get("content") or [{}])[0].get("text")
        try:
            payload = json.loads(text) if text else None
        except json.JSONDecodeError:
            payload = None
    return bool(result.get("isError")), (payload if isinstance(payload, dict) else {})


def tool_names(token: str) -> list:
    _, body = rpc(token, "tools/list", ident=1)
    tools = (body.get("result") or {}).get("tools") or []
    return sorted(t.get("name") for t in tools)


def make_probe_account() -> dict:
    aid = scalar("SELECT gen_random_uuid()::text")
    uid = scalar("SELECT gen_random_uuid()::text")
    kid = scalar("SELECT gen_random_uuid()::text")
    plan = scalar(
        "SELECT id FROM plan_tiers WHERE has_api_access = true AND is_active = true "
        "ORDER BY COALESCE(price_monthly,0) ASC LIMIT 1"
    )
    raw_key = "workflowswift_" + secrets.token_hex(8)
    key_hash = sha256_hex(raw_key)
    prefix = key_hash[:8]
    email = f"probe-{PROBE}@example.invalid"
    sql(
        f"INSERT INTO accounts (id, name, account_slug, plan_id, probe_harness, is_active) "
        f"VALUES ('{aid}', 'Probe {PROBE}', 'probe-{PROBE}', '{plan}', '{PROBE}', true);"
        f"INSERT INTO users (id, aid, email, password_hash, name, role, is_active) "
        f"VALUES ('{uid}', '{aid}', '{email}', 'x', 'Probe {PROBE}', 'user', true);"
        f"INSERT INTO api_keys (id, aid, user_id, name, key_hash, prefix, permissions, is_active) "
        f"VALUES ('{kid}', '{aid}', '{uid}', 'c2-mapper-probe', '{key_hash}', '{prefix}', '[]', true);"
    )
    return {"aid": aid, "raw_key": raw_key, "prefix": prefix}


def main() -> int:
    acct = make_probe_account()
    key = acct["raw_key"]
    aid = acct["aid"]
    print(f"probe aid={aid} prefix={acct['prefix']}")

    # ── 1. UI save -> API read back ──────────────────────────────────────────
    mapping = [{"from": "email", "to": "email"}, {"from": "name", "to": "first_name"}]
    st, put = http("PUT", "/api/v1/integrations/coreswift/sync",
                   {"enabled": False, "list_id": "", "tags": ["c2-probe"], "mapping": mapping},
                   api_key=key)
    check("PUT /coreswift/sync stores the mapping (200)", st == 200, f"got {st}: {put}")
    stored = (put.get("sync") or {}).get("mapping") or []
    check("PUT returns the normalised mapping", len(stored) == 2, f"got {stored}")

    st, status = http("GET", "/api/v1/integrations/coreswift/status", api_key=key)
    check("GET /coreswift/status reads the mapping back", st == 200 and
          (status.get("sync") or {}).get("mapping") == mapping,
          f"got {status}")

    # ── 2. API read back by MCP ──────────────────────────────────────────────
    names = tool_names(key)
    check("MCP tools/list exposes get_coreswift_sync",
          "workflowswift_get_coreswift_sync" in names)
    check("MCP tools/list exposes set_coreswift_sync",
          "workflowswift_set_coreswift_sync" in names)

    is_err, read_back = call(key, "workflowswift_get_coreswift_sync")
    check("MCP get_coreswift_sync returns the API-stored mapping",
          not is_err and read_back.get("mapping") == mapping,
          f"err={is_err} got={read_back}")

    # ── 3. MCP write -> lands in accounts.settings ───────────────────────────
    new_mapping = [{"from": "phone", "to": "phone"}, {"from": "company", "to": "company"}]
    is_err, wrote = call(key, "workflowswift_set_coreswift_sync",
                         {"enabled": False, "list_id": "", "tags": ["c2-probe"],
                          "mapping": new_mapping})
    check("MCP set_coreswift_sync writes (no error)", not is_err,
          f"err={is_err} got={wrote}")
    check("MCP set returns the normalised mapping",
          wrote.get("mapping") == new_mapping, f"got={wrote}")

    db_mapping = scalar(
        f"SELECT settings->'coreswift_sync'->'mapping' FROM accounts WHERE id = '{aid}'"
    )
    check("MCP write lands in accounts.settings (DB)",
          db_mapping and "phone" in db_mapping and "company" in db_mapping,
          f"db mapping={db_mapping}")

    # ── 4. API field proxy: refusal sentence, never a bare 500 ───────────────
    st_fields, fields = http("GET", "/api/v1/integrations/coreswift/fields", api_key=key)
    check("GET /coreswift/fields for a disconnected account is 400 (not 500)",
          st_fields == 400, f"got {st_fields}")
    check("fields refusal carries the sentence", st_fields == 400 and
          isinstance(fields, dict) and "connected" in json.dumps(fields).lower(),
          f"got {fields}")

    st_who, who = http("GET", "/api/v1/integrations/coreswift/whoami", api_key=key)
    check("GET /coreswift/whoami for a disconnected account is 400 (not 500)",
          st_who == 400, f"got {st_who}")

    # ── 5. UI + guide: the served www-admin carries the screen + guide entry ─
    # The admin console is served by nginx (admin.workflowswift.com -> /opt/swift/nginx/www-admin/
    # workflowswift), NOT by the app container on 8085.
    def fetch_served(path: str) -> str:
        req = urllib.request.Request("http://127.0.0.1" + path)
        req.add_header("Host", "admin.workflowswift.com")
        with urllib.request.urlopen(req, timeout=30) as r:
            return r.read().decode(errors="replace")

    idx = fetch_served("/")
    check("served index.html loads the mapper module",
          "/modules/coreswift-sync.js" in idx)
    check("served index.html carries the inline guide entry",
          "integrations:coreswift-sync" in idx)

    module = fetch_served("/modules/coreswift-sync.js")
    check("served coreswift-sync.js defines the mapper view",
          "renderCoreswiftSync" in module and "CORESWIFT_SOURCE_FIELDS" in module)

    shell = fetch_served("/admin-shell.js")
    check("admin-shell dispatches the CoreSwift Sync screen",
          "coreswift-sync" in shell and "renderCoreswiftSync" in shell)

    guide = fetch_served("/admin-guide.html")
    check("admin-guide names the mapper screen + fields endpoint",
          "CoreSwift Sync" in guide and "coreswift/fields" in guide)

    # ── teardown ─────────────────────────────────────────────────────────────
    sql(f"DELETE FROM accounts WHERE id = '{aid}'")
    leftover = scalar(
        f"SELECT count(*) FROM accounts WHERE probe_harness = '{PROBE}'"
    )
    check("probe residue = 0", leftover == "0", f"leftover={leftover}")

    print()
    if FAILED:
        print(f"{len(FAILED)} check(s) FAILED: {', '.join(FAILED)}")
        return 1
    print("C2 mapper four gates: all checks passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
