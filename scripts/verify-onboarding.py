#!/usr/bin/env python3
"""onboarding-smoke.py — four-door smoke test for the onboarding questionnaire (t_dbdeab02).

Proves against the RUNNING workflowswift container:
  A. admin API  — GET/POST/PUT/DELETE/publish/reorder via a super-admin JWT.
  B. wizard     — a probe account reads the form, answers, industry applies.
  C. versioning — changing the form never rewrites an existing account's answers.
  D. MCP        — read tools (probe key) + admin write tools (super-admin key).
  E. served UI  — admin module + customer wizard are served.

Probe rows are deleted at the end; residue is reported. Never prints a full key.
"""
from __future__ import annotations

import base64
import hashlib
import hmac
import json
import secrets
import subprocess
import sys
import time
import urllib.error
import urllib.request

BASE = "http://127.0.0.1:8085"
CONTAINER = "workflowswift"
DB = "workflowswift"
PROBE = "t_dbdeab02"
UA = "workflowswift-onboarding-smoke/1.0"

FAILED: list = []


def check(name, ok, detail=""):
    print(("PASS " if ok else "FAIL ") + name + ((" -- " + detail) if detail and not ok else ""))
    if not ok:
        FAILED.append(name)


def container_env():
    r = subprocess.run(["docker", "inspect", CONTAINER, "--format",
                        "{{range .Config.Env}}{{println .}}{{end}}"],
                       capture_output=True, text=True, timeout=30)
    env = {}
    for line in r.stdout.splitlines():
        if "=" in line:
            k, v = line.split("=", 1)
            env[k] = v
    return env


ENV = container_env()
JWT_SECRET = ENV.get("JWT_SECRET", "")
PGPASSWORD = ENV.get("DATABASE_URL", "").split("@")[0].split(":")[-1] if "@" in ENV.get("DATABASE_URL", "") else ""


def sql(sql_text):
    r = subprocess.run(["docker", "exec", "-e", f"PGPASSWORD={PGPASSWORD}", "swift-postgres",
                        "psql", "-U", "swift", "-d", DB, "-tA", "-v", "ON_ERROR_STOP=1", "-c", sql_text],
                       capture_output=True, text=True, timeout=60)
    if r.returncode != 0:
        raise SystemExit(f"SQL failed: {r.stderr.strip()[:400]}\n--- {sql_text[:200]}")
    return r.stdout.strip()


def scalar(q):
    out = sql(q)
    return out.splitlines()[0] if out else ""


def b64url(b):
    return base64.urlsafe_b64encode(b).rstrip(b"=").decode()


def jwt(sub, aid, role, super_admin):
    now = int(time.time())
    header = {"alg": "HS256", "typ": "JWT"}
    payload = {"sub": sub, "aid": aid, "role": role, "exp": now + 3600, "iat": now,
               "perm_is_super_admin": super_admin, "pwd_minted": False, "via_api_key": False}
    seg = b64url(json.dumps(header, separators=(",", ":")).encode()) + "." + \
          b64url(json.dumps(payload, separators=(",", ":")).encode())
    sig = hmac.new(JWT_SECRET.encode(), seg.encode(), hashlib.sha256).digest()
    return seg + "." + b64url(sig)


def http(method, path, body=None, token=None):
    url = BASE + path
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Content-Type", "application/json")
    req.add_header("User-Agent", UA)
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


def rpc(token, method, params=None, ident=1):
    payload = {"jsonrpc": "2.0", "id": ident, "method": method}
    if params is not None:
        payload["params"] = params
    return http("POST", "/mcp", payload, token=token)


def mcp_tool_names(token):
    _, body = rpc(token, "tools/list", ident=1)
    return sorted(t.get("name") for t in ((body.get("result") or {}).get("tools") or []))


def mcp_call(token, tool, args=None):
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


def sha256_hex(raw):
    return hashlib.sha256(raw.encode()).hexdigest()


def mint_probe():
    aid = scalar("SELECT gen_random_uuid()::text")
    uid = scalar("SELECT gen_random_uuid()::text")
    kid = scalar("SELECT gen_random_uuid()::text")
    plan = scalar("SELECT id FROM plan_tiers WHERE has_api_access = true AND is_active = true "
                  "ORDER BY COALESCE(price_monthly,0) ASC LIMIT 1")
    raw_key = "workflowswift_" + secrets.token_hex(8)
    key_hash = sha256_hex(raw_key)
    prefix = key_hash[:8]
    email = f"probe-{PROBE}@example.invalid"
    sql(f"INSERT INTO accounts (id, name, account_slug, plan_id, probe_harness, is_active) "
        f"VALUES ('{aid}', 'ZZ Probe {PROBE}', 'probe-{PROBE}', '{plan}', '{PROBE}', true);"
        f"INSERT INTO users (id, aid, email, password_hash, name, role, is_active) "
        f"VALUES ('{uid}', '{aid}', '{email}', 'x', 'ZZ Probe', 'user', true);"
        f"INSERT INTO api_keys (id, aid, user_id, name, key_hash, prefix, permissions, is_active) "
        f"VALUES ('{kid}', '{aid}', '{uid}', 'onboarding-probe', '{key_hash}', '{prefix}', '[]', true);")
    return {"aid": aid, "raw_key": raw_key}


def main():
    # ── super-admin JWT for the REST admin door ──────────────────────────────
    admin_sub, admin_aid = scalar(
        "SELECT id::text || ' ' || aid::text FROM users WHERE perm_is_super_admin = true "
        "AND is_active = true ORDER BY created_at LIMIT 1").split()
    admin_jwt = jwt(admin_sub, admin_aid, "super_admin", True)

    # ── super-admin-owned API key for the MCP admin door ─────────────────────
    skid = scalar("SELECT gen_random_uuid()::text")
    sraw = "workflowswift_" + secrets.token_hex(8)
    shash = sha256_hex(sraw)
    sprefix = shash[:8]
    sql(f"INSERT INTO api_keys (id, aid, user_id, name, key_hash, prefix, permissions, is_active) "
        f"VALUES ('{skid}', '{admin_aid}', '{admin_sub}', 'onboarding-admin-probe', '{shash}', '{sprefix}', '[]', true);")

    # ── probe account for the customer / wizard door ─────────────────────────
    probe = mint_probe()
    pkey = probe["raw_key"]
    paid = probe["aid"]

    print("== A. admin API (super-admin JWT) ==")
    st, d = http("GET", "/api/v1/admin/onboarding", token=admin_jwt)
    n0 = len((d.get("questions") or [])) if isinstance(d, dict) else 0
    check("GET /admin/onboarding lists the seeded questions", st == 200 and n0 == 6, f"st={st} n={n0}")

    st, d = http("POST", "/api/v1/admin/onboarding/questions",
                 {"key": "zz_probe_q", "label": "ZZ probe question", "type": "text", "required": False,
                  "maps_to": "business.website"}, token=admin_jwt)
    qid = (d.get("id")) if isinstance(d, dict) else None
    check("POST /admin/onboarding/questions creates a question", st == 200 and qid, f"st={st} {d}")

    # the new question must appear in the WIZARD form (no deploy) for the probe
    st, d = http("GET", "/api/v1/onboarding/form", token=pkey)
    keys = [q.get("key") for q in (d.get("questions") or [])] if isinstance(d, dict) else []
    check("added question appears in the wizard with no deploy", st == 200 and "zz_probe_q" in keys, f"keys={keys}")

    st, d = http("POST", "/api/v1/admin/onboarding/reorder",
                 {"order": ["industry", "business_name", "website", "zz_probe_q", "hours", "booking_link", "tone"]},
                 token=admin_jwt)
    check("POST /admin/onboarding/reorder returns the count", st == 200 and (d.get("count") or 0) == 7, f"st={st} {d}")

    st, d = http("POST", "/api/v1/admin/onboarding/publish", {}, token=admin_jwt)
    check("POST /admin/onboarding/publish bumps the version", st == 200 and (d.get("version") or 0) >= 2, f"st={st} {d}")

    st, d = http("DELETE", f"/api/v1/admin/onboarding/questions/{qid}", token=admin_jwt)
    check("DELETE the probe question", st == 200, f"st={st} {d}")

    print("== B. wizard: industry applies dashboard + templates (probe) ==")
    st, d = http("GET", "/api/v1/onboarding/status", token=pkey)
    check("status: needs_onboarding true (no industry)", st == 200 and d.get("needs_onboarding") is True
          and d.get("has_industry") is False, f"st={st} {d}")

    st, d = http("GET", "/api/v1/onboarding/form", token=pkey)
    check("wizard serves the form + questions", st == 200 and len(d.get("questions") or []) == 6, f"st={st}")

    st, d = http("POST", "/api/v1/onboarding/answers",
                 {"answers": {"industry": "saas", "business_name": "ZZ Probe Co",
                              "website": "https://zzprobe.example.invalid",
                              "hours": "Mon-Fri 9-5", "booking_link": "", "tone": "friendly"}},
                 token=pkey)
    check("submit answers applies the industry", st == 200 and d.get("applied_industry") == "saas"
          and d.get("completed") is True, f"st={st} {d}")

    ind = scalar(f"SELECT industry_slug FROM accounts WHERE id = '{paid}'")
    check("accounts.industry_slug is set to the chosen industry", ind == "saas", f"got {ind!r}")

    dash = scalar(f"SELECT count(*) FROM dashboards WHERE aid = '{paid}'")
    check("industry dashboard was seeded", dash != "0", f"dashboards={dash}")

    links = scalar(f"SELECT count(*) FROM account_industries WHERE aid = '{paid}' AND industry_slug = 'saas' AND is_active")
    check("account_industries link exists", links != "0", f"links={links}")

    ans = scalar(f"SELECT count(*) FROM onboarding_answers WHERE aid = '{paid}'")
    check("onboarding answers stored", ans == "6", f"answers={ans}")

    profile = scalar(f"SELECT settings->'business_profile'->>'name' FROM accounts WHERE id = '{paid}'")
    check("business profile merged into accounts.settings", profile == "ZZ Probe Co", f"profile={profile!r}")

    accname = scalar(f"SELECT name FROM accounts WHERE id = '{paid}'")
    check("accounts.name merged from business.name", accname == "ZZ Probe Co", f"name={accname!r}")

    st, d = http("GET", "/api/v1/templates?industry=saas", token=pkey)
    check("saas template set is reachable", st == 200, f"st={st}")

    print("== C. versioning: changing the form never rewrites stored answers ==")
    sql(f"UPDATE onboarding_questions SET label = 'ZZ RENAMED business name' WHERE key = 'business_name'")
    old_label = scalar(f"SELECT question_label FROM onboarding_answers WHERE aid = '{paid}' AND question_key = 'business_name'")
    old_value = scalar(f"SELECT value FROM onboarding_answers WHERE aid = '{paid}' AND question_key = 'business_name'")
    check("stored answer keeps its original label (snapshot)", old_label == "What is your business name?", f"label={old_label!r}")
    check("stored answer keeps its original value", "ZZ Probe Co" in old_value, f"value={old_value!r}")
    sql(f"UPDATE onboarding_questions SET label = 'What is your business name?' WHERE key = 'business_name'")

    print("== D. MCP door ==")
    pnames = mcp_tool_names(pkey)
    check("MCP tools/list exposes list_questions", "workflowswift_onboarding_list_questions" in pnames)
    check("MCP tools/list exposes get_answers", "workflowswift_onboarding_get_answers" in pnames)

    err, got = mcp_call(pkey, "workflowswift_onboarding_list_questions")
    check("MCP list_questions returns the form", not err and len(got.get("questions") or []) == 6, f"err={err}")

    err, got = mcp_call(pkey, "workflowswift_onboarding_get_answers")
    check("MCP get_answers returns the probe's answers + industry", not err and got.get("industry_slug") == "saas"
          and "business_name" in (got.get("answers") or {}), f"err={err} {got}")

    snames = mcp_tool_names(sraw)
    check("super-admin key sees the admin write tools", "workflowswift_onboarding_create_question" in snames
          and "workflowswift_onboarding_publish_form" in snames)

    err, got = mcp_call(sraw, "workflowswift_onboarding_create_question",
                        {"key": "zz_mcp_q", "label": "ZZ MCP question", "type": "text"})
    mqid = got.get("id")
    check("MCP create_question (admin key) writes", not err and mqid, f"err={err} {got}")
    # a NON-admin key must be refused the admin write
    err2, got2 = mcp_call(pkey, "workflowswift_onboarding_create_question",
                          {"key": "zz_forbidden", "label": "nope", "type": "text"})
    check("a tenant key is refused the admin write", err2, f"got={got2}")
    sql(f"DELETE FROM onboarding_questions WHERE id = '{mqid}'")

    print("== E. served UI ==")
    def fetch_served(host, path):
        req = urllib.request.Request("http://127.0.0.1" + path)
        req.add_header("Host", host)
        with urllib.request.urlopen(req, timeout=30) as r:
            return r.read().decode(errors="replace")
    app_idx = fetch_served("app.workflowswift.com", "/index.html")
    check("served customer index loads onboarding.min.js", "/js/onboarding.min.js" in app_idx)
    admin_idx = fetch_served("admin.workflowswift.com", "/")
    check("served admin index loads modules/onboarding.js", "/modules/onboarding.js" in admin_idx)
    admin_mod = fetch_served("admin.workflowswift.com", "/modules/onboarding.js")
    check("served admin module defines renderOnboarding", "renderOnboarding" in admin_mod)

    # ── teardown ─────────────────────────────────────────────────────────────
    sql(f"DELETE FROM accounts WHERE id = '{paid}'")
    sql(f"DELETE FROM api_keys WHERE id = '{skid}'")
    leftover = scalar(f"SELECT count(*) FROM accounts WHERE probe_harness = '{PROBE}'")
    leftover_ans = scalar(f"SELECT count(*) FROM onboarding_answers WHERE aid = '{paid}'")
    check("probe residue = 0", leftover == "0" and leftover_ans == "0", f"acct={leftover} ans={leftover_ans}")

    print()
    if FAILED:
        print(f"{len(FAILED)} check(s) FAILED: {', '.join(FAILED)}")
        return 1
    print("Onboarding questionnaire: all four doors passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
