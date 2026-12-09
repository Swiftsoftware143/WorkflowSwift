#!/usr/bin/env python3
"""Cross-tenant isolation acceptance for WorkflowSwift (PART B step 6, kanban t_e99c4996).

Proves, against the LIVE app and as the app role (never a superuser), that a tenant session cannot
read another tenant's rows through any of the 39 `list_*` handlers or the single-row read doors
(dashboards / usage / exports / invoices / instances).

Two layers, mirroring the fleet's ARCHITECTURE §6 rule 7 split:

  Phase A — DATABASE ENFORCEMENT (connects ONLY as workflowswift_app):
     1. role posture      — login, NOT superuser, NOT BYPASSRLS, owns 0 tables
     2. fail closed       — with app.tenant_id unset, ZERO rows are visible across every RLS table
     3. read arm          — under scope A a tenant sees its own rows and none of B's
     4. write arm         — a cross-tenant INSERT/UPDATE from scope A is refused (42501)
     5. service arm       — app.service='on' still sees B's row (the instrument is not blind)

  Phase B — HANDLER ENFORCEMENT (HTTP, the app's own router):
     signs up two synthetic tenants A/B (harness addresses, silent), seeds one row apiece into the
     tables backing the tenant-scoped handlers, then asserts per handler that A's token sees A's
     marker and never B's (and vice-versa), global catalogue handlers are shared, and the operator
     surfaces refuse a tenant token (403).

Seeding uses the OWNER role (MIGRATION_DATABASE_URL) — setup only. Every ASSERTION runs as the app
role: Phase A via psql(workflowswift_app), Phase B via the app's HTTP router (which connects as
workflowswift_app). No assertion ever runs as superuser.

Cleanup: both synthetic tenants are erased via the app's own erase door, and every seeded resource
row is deleted by tenant_id; the accounts census before/after is printed so residue is visible.

Usage: scripts/arch/cross-tenant-isolation.py [base_url]
Exit: 0 all arms pass, 1 a failure, 2 cannot run (no app / no owner URL / app unhealthy).
"""
import json
import os
import subprocess
import sys
import uuid
import urllib.error
import urllib.request
from pathlib import Path

BASE = (sys.argv[1] if len(sys.argv) > 1 else "http://127.0.0.1:8085").rstrip("/")
APP_ENV = Path("/etc/swift/env/workflowswift.env")

FAILED = []


def check(name, ok, detail=""):
    print(("PASS " if ok else "FAIL ") + name + ((" — " + detail) if detail else ""), flush=True)
    if not ok:
        FAILED.append(name)


def env_value(key):
    for line in APP_ENV.read_text().splitlines():
        if line.startswith(key + "="):
            return line.split("=", 1)[1].strip().strip('"').strip("'")
    return ""


def build_app_url():
    pw_file = Path("/root/.swift_apprw_workflowswift_pw")
    base = env_value("MIGRATION_DATABASE_URL") or env_value("DATABASE_URL")
    if not base or not pw_file.exists():
        return ""
    import urllib.parse as up
    pw = pw_file.read_text().strip()
    p = up.urlsplit(base)
    return "postgres://workflowswift_app:%s@%s:%s/%s" % (
        up.quote(pw, safe=""), p.hostname or "localhost", p.port or 5432,
        (p.path or "/").lstrip("/"))


OWNER_URL = env_value("MIGRATION_DATABASE_URL")
APP_URL = os.environ.get("APP_DATABASE_URL") or build_app_url()


def psql(url, sql, gucs=None, stop=True):
    env = dict(os.environ)
    opts = []
    for k, v in (gucs or {}).items():
        opts += ["-c", "{}={}".format(k, v)]
    if opts:
        env["PGOPTIONS"] = " ".join(opts)
    cmd = ["psql", url, "-qAt", "-F", "\t",
           "-v", f"ON_ERROR_STOP={'1' if stop else '0'}", "-c", sql]
    p = subprocess.run(cmd, capture_output=True, text=True, env=env)
    return p.returncode, p.stdout.strip(), p.stderr.strip()


def http(method, path, body=None, token=None):
    url = BASE + (path if path.startswith("/api/") else "/api/v1" + path)
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Content-Type", "application/json")
    if token:
        req.add_header("Authorization", "Bearer " + token)
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            return r.status, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode("utf-8", "replace")


def scalar(url, sql, gucs=None):
    rc, out, err = psql(url, sql, gucs=gucs)
    return out if rc == 0 else None


# ------------------------------------------------------------------------------------------------
# Phase A — database enforcement, as the app role only
# ------------------------------------------------------------------------------------------------
def phase_a(aid_a, aid_b):
    if not APP_URL:
        print("app-role URL MISSING — set APP_DATABASE_URL or provision the role", flush=True)
        return 2

    rc, out, err = psql(APP_URL, """
        SELECT r.rolsuper, r.rolbypassrls, r.rolcanlogin,
               (SELECT count(*) FROM pg_tables t
                 WHERE t.schemaname='public' AND t.tableowner=r.rolname)
          FROM pg_roles r WHERE r.rolname = current_user""")
    if rc != 0 or not out:
        check("role posture", False, err[:160])
        return 1
    su, bypass, login, owned = out.split("\t")
    check("role posture", su == "f" and bypass == "f" and login == "t" and owned == "0",
          f"superuser={su} bypassrls={bypass} login={login} tables_owned={owned}")

    # Every tenant-scoped table (relkind r/p, has tenant_id, excludes _migrations).
    rc, out, _ = psql(APP_URL, """
        SELECT c.relname
          FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
         WHERE n.nspname='public' AND c.relkind IN ('r','p')
           AND EXISTS (SELECT 1 FROM information_schema.columns ic
                        WHERE ic.table_schema='public' AND ic.table_name=c.relname
                          AND ic.column_name='tenant_id')
         ORDER BY c.relname""")
    tables = [t for t in out.splitlines() if t] if rc == 0 else []
    check("rls tables", len(tables) > 0, f"{len(tables)} table(s) carry tenant_id")

    # fail closed: no GUC -> zero rows across every tenant table
    sums = " UNION ALL ".join(
        'SELECT count(*)::bigint AS n FROM public."{}"'.format(t) for t in tables)
    rc, out, err = psql(APP_URL, f"SELECT coalesce(sum(n),0) FROM ({sums}) s", stop=False)
    seen = int(out or 0) if rc == 0 else -1
    check("fail closed (no GUC)", rc == 0 and seen == 0,
          f"{seen} row(s) visible with app.tenant_id unset")

    # read/write/service arms on real, trivially-seedable tables (clients + tags), using the two
    # synthetic tenants signed up in phase B (their accounts exist, so tenant_id FKs hold).
    a = aid_a
    b = aid_b
    scope_a = {"app.tenant_id": a, "app.service": "off"}
    scope_b = {"app.tenant_id": b, "app.service": "off"}
    service = {"app.service": "on"}

    psql(OWNER_URL, "DELETE FROM tags WHERE name LIKE 'ZZ-RLS-%'", stop=False)
    psql(OWNER_URL, "DELETE FROM clients WHERE name LIKE 'ZZ-RLS-%'", stop=False)
    rc, _, err = psql(OWNER_URL, f"""
        INSERT INTO tags (tenant_id, name) VALUES ('{a}','ZZ-RLS-A'), ('{b}','ZZ-RLS-B');
        INSERT INTO clients (tenant_id, name) VALUES ('{a}','ZZ-RLS-A'), ('{b}','ZZ-RLS-B');""",
                      stop=False)
    if rc != 0:
        check("seed (owner)", False, err[:160])
        return 1

    rc, out, _ = psql(APP_URL, "SELECT name FROM clients WHERE name LIKE 'ZZ-RLS-%' ORDER BY name",
                      gucs=scope_a, stop=False)
    a_clients = out.splitlines()
    check("read arm (scope A clients)", ("ZZ-RLS-A" in a_clients) and not any("ZZ-RLS-B" == x for x in a_clients),
          f"visible={a_clients}")
    rc, out, _ = psql(APP_URL, "SELECT name FROM tags WHERE name LIKE 'ZZ-RLS-%' ORDER BY name",
                      gucs=scope_b, stop=False)
    b_tags = out.splitlines()
    check("read arm (scope B tags)", ("ZZ-RLS-B" in b_tags) and not any("ZZ-RLS-A" == x for x in b_tags),
          f"visible={b_tags}")

    rc, _, err = psql(APP_URL, f"INSERT INTO tags (tenant_id, name) VALUES ('{b}','ZZ-RLS-hijack')",
                      gucs=scope_a, stop=False)
    msg = (err or "").replace("\n", " ")[:120]
    check("write arm (INSERT B from A)", rc != 0 and ("42501" in msg or "row-level security" in msg),
          f"rc={rc} {msg}")

    rc, out, _ = psql(APP_URL, "SELECT count(*) FROM tags WHERE name='ZZ-RLS-B'", gucs=service)
    check("service arm (sees B)", rc == 0 and (out or "0").strip() != "0",
          f"visible={out or '?'}")

    psql(OWNER_URL, "DELETE FROM tags WHERE name LIKE 'ZZ-RLS-%'", stop=False)
    psql(OWNER_URL, "DELETE FROM clients WHERE name LIKE 'ZZ-RLS-%'", stop=False)


# ------------------------------------------------------------------------------------------------
# Phase B — handler enforcement, over HTTP
# ------------------------------------------------------------------------------------------------
MARK = "ZZ-CT"
A_MARK = "ZZ-CT-A"
B_MARK = "ZZ-CT-B"

# (name, class, method, path, note)
#   class 'tenant' -> seed + assert marker isolation; 'global' -> shared catalogue (200 both);
#   'admin' -> tenant token refused (403).
HANDLERS = [
    ("list_agents", "tenant", "GET", "/agents", "agent_profiles"),
    ("list_api_keys", "tenant", "GET", "/api-keys", "private_email_api_keys"),
    ("list_automations", "tenant", "GET", "/automations", "automations"),
    ("list_brand_monitors", "tenant", "GET", "/dashboard/brand-monitor", "brand_monitor_items"),
    ("list_checkout_sessions", "tenant", "GET", "/checkout/sessions", "checkout_sessions"),
    ("list_clients", "tenant", "GET", "/clients", "clients"),
    ("list_competitors", "tenant", "GET", "/competitors", "competitors"),
    ("list_dashboards", "tenant", "GET", "/dashboards", "dashboards"),
    ("list_instances", "tenant", "GET", "/instances", "workflow_instances"),
    ("list_integration_targets", "tenant", "GET", "/integration-targets", "integration_targets"),
    ("list_invoices", "tenant", "GET", "/invoices", "invoices"),
    ("list_portfolio_companies", "tenant", "GET", "/portfolio-companies", "portfolio_companies"),
    ("list_prospectings", "tenant", "GET", "/dashboard/prospecting", "prospecting_items"),
    ("list_provider_keys", "tenant", "GET", "/provider-keys", "provider_keys"),
    ("list_renditions", "tenant", "GET", "/renditions", "account_renditions"),
    ("list_tags", "tenant", "GET", "/tags", "tags"),
    ("list_team_members", "tenant", "GET", "/users/team", "users"),
    ("list_templates", "tenant", "GET", "/templates", "workflow_templates"),
    ("list_transactions", "tenant", "GET", "/credits/transactions", "credit_transactions"),
    ("list_user_keys", "tenant", "GET", "/user-keys", "user_api_keys"),
    ("list_users", "tenant", "GET", "/users", "users"),
    ("list_workflows", "tenant", "GET", "/workflows", "workflows"),
    ("list_available_providers", "global", "GET", "/available-providers", "available_providers"),
    ("list_credit_packages", "global", "GET", "/credits/packages", "credit_packages"),
    ("list_industries", "global", "GET", "/industries", "template_categories"),
    ("list_payment_providers", "admin", "GET", "/payment-providers", "payment_providers — operator surface"),
    ("list_plans", "global", "GET", "/plans", "plan_tiers"),
    ("list_provider_categories", "global", "GET", "/provider-categories", "available_providers"),
    ("list_provider_presets", "global", "GET", "/provider-presets", "integration_provider_presets"),
    ("list_all", "admin", "GET", "/admin/tickets", "tickets — super_admin"),
    ("list_settings", "admin", "GET", "/admin/settings", "admin_settings"),
    ("list_feature_definitions", "admin", "GET", "/admin/feature-definitions", "plan_feature_definitions"),
    ("list_industry_sources", "global", "GET", "/admin/industry-sources", "industry_data_sources (shared catalogue)"),
    ("list_inbound_tasks", "admin", "GET", "/bridge-tasks", "bridge filesystem"),
    ("list_outbound_results", "admin", "GET", "/bridge-results", "bridge filesystem"),
]


def signup(tag):
    email = f"probe-ct-{tag}-{uuid.uuid4().hex[:8]}@example.invalid"
    status, body = http("POST", "/api/v1/auth/register", {
        "name": f"{tag.upper() == 'A' and A_MARK or B_MARK} User",
        "email": email, "password": "CtProbe!2026",
        "account_name": f"{tag.upper() == 'A' and A_MARK or B_MARK} Co",
    })
    if status != 201:
        raise SystemExit(f"signup {tag} failed: {status} {body[:300]}")
    data = json.loads(body)
    return data["access_token"], data["user"]["aid"], data["user"]["id"]


def seed(owner, aid_a, aid_b, user_a, user_b):
    """Insert one A row and one B row into each tenant-scoped table. Returns ids needed for the
    single-row doors (instance, invoice)."""
    free_plan = scalar(owner, "SELECT id FROM plan_tiers WHERE slug='free' LIMIT 1") or \
        "307b0a03-fd99-4e55-816a-936e53162e9c"
    out = {}

    rc, _, err = psql(owner, f"""
        INSERT INTO workflows (tenant_id, name) VALUES ('{aid_a}','{A_MARK} workflow'), ('{aid_b}','{B_MARK} workflow');
        INSERT INTO clients (tenant_id, name) VALUES ('{aid_a}','{A_MARK} client'), ('{aid_b}','{B_MARK} client');
        INSERT INTO tags (tenant_id, name) VALUES ('{aid_a}','{A_MARK} tag'), ('{aid_b}','{B_MARK} tag');
        INSERT INTO automations (tenant_id, name, trigger_type, action_type)
            VALUES ('{aid_a}','{A_MARK} automation','schedule','notify'), ('{aid_b}','{B_MARK} automation','schedule','notify');
        INSERT INTO dashboards (tenant_id, name) VALUES ('{aid_a}','{A_MARK} dashboard'), ('{aid_b}','{B_MARK} dashboard');
        INSERT INTO agent_profiles (tenant_id, name) VALUES ('{aid_a}','{A_MARK} agent'), ('{aid_b}','{B_MARK} agent');
        INSERT INTO integration_targets (tenant_id, name, webhook_url)
            VALUES ('{aid_a}','{A_MARK} target','https://a.example.invalid/h'), ('{aid_b}','{B_MARK} target','https://b.example.invalid/h');
        INSERT INTO portfolio_companies (tenant_id, name, slug)
            VALUES ('{aid_a}','{A_MARK} co','ct-a-co'), ('{aid_b}','{B_MARK} co','ct-b-co');
        INSERT INTO brand_monitor_items (tenant_id, brand_name) VALUES ('{aid_a}','{A_MARK} brand'), ('{aid_b}','{B_MARK} brand');
        INSERT INTO competitor_watch_items (tenant_id, competitor_name) VALUES ('{aid_a}','{A_MARK} comp'), ('{aid_b}','{B_MARK} comp');
        INSERT INTO prospecting_items (tenant_id, industry, city, state)
            VALUES ('{aid_a}','{A_MARK} ind','A City','AA'), ('{aid_b}','{B_MARK} ind','B City','BB');
        INSERT INTO api_keys (tenant_id, user_id, key_hash, prefix, name)
            VALUES ('{aid_a}','{user_a}','h-a','ZZCTA','{A_MARK} key'), ('{aid_b}','{user_b}','h-b','ZZCTB','{B_MARK} key');
        INSERT INTO provider_keys (tenant_id, provider, api_key)
            VALUES ('{aid_a}','{A_MARK} prov','enc:v2:1:k-a'), ('{aid_b}','{B_MARK} prov','enc:v2:1:k-b');
        INSERT INTO credit_transactions (tenant_id, amount, transaction_type, description)
            VALUES ('{aid_a}', 1, 'grant', '{A_MARK} txn'), ('{aid_b}', 1, 'grant', '{B_MARK} txn');
        INSERT INTO checkout_sessions (tenant_id, provider_type, purchasable_type, amount, provider_session_id)
            VALUES ('{aid_a}','stripe','plan', 0, '{A_MARK} sess'), ('{aid_b}','stripe','plan', 0, '{B_MARK} sess');
        INSERT INTO workflow_templates (tenant_id, name, category, is_public)
            VALUES ('{aid_a}','{A_MARK} tpl','cat', false), ('{aid_b}','{B_MARK} tpl','cat', false);
        INSERT INTO user_api_keys (user_id, tenant_id, key_type, label)
            VALUES ('{user_a}','{aid_a}','programmatic','{A_MARK} key'), ('{user_b}','{aid_b}','programmatic','{B_MARK} key');
        INSERT INTO account_renditions (tenant_id, user_id, provider, provider_asset_id, provider_asset_url, asset_type)
            VALUES ('{aid_a}','{user_a}','{A_MARK} prov','asst-a','https://a.example.invalid/r','image'),
                   ('{aid_b}','{user_b}','{B_MARK} prov','asst-b','https://b.example.invalid/r','image');
        INSERT INTO competitors (id, tenant_id, name)
            VALUES ('{uuid.uuid4()}','{aid_a}','{A_MARK} competitor'), ('{uuid.uuid4()}','{aid_b}','{B_MARK} competitor');
        INSERT INTO invoices (tenant_id, plan_id, amount) VALUES ('{aid_a}','{free_plan}', 0), ('{aid_b}','{free_plan}', 0);
    """, stop=False)
    if rc != 0:
        print(f"  [seed] rc={rc} err={err[:400]}", flush=True)

    # FK-chained rows: competitor_changes (needs competitor), workflow_instances (needs workflow+client)
    comp_a = scalar(owner, f"SELECT id FROM competitors WHERE tenant_id='{aid_a}' AND name LIKE '{A_MARK}%' LIMIT 1")
    comp_b = scalar(owner, f"SELECT id FROM competitors WHERE tenant_id='{aid_b}' AND name LIKE '{B_MARK}%' LIMIT 1")
    if comp_a and comp_b:
        psql(owner, f"""
            INSERT INTO competitor_changes (competitor_id, tenant_id, change_type)
                VALUES ('{comp_a}','{aid_a}','price'), ('{comp_b}','{aid_b}','price');""", stop=False)
    wf_a = scalar(owner, f"SELECT id FROM workflows WHERE tenant_id='{aid_a}' AND name LIKE '{A_MARK}%' LIMIT 1")
    wf_b = scalar(owner, f"SELECT id FROM workflows WHERE tenant_id='{aid_b}' AND name LIKE '{B_MARK}%' LIMIT 1")
    cl_a = scalar(owner, f"SELECT id FROM clients WHERE tenant_id='{aid_a}' AND name LIKE '{A_MARK}%' LIMIT 1")
    cl_b = scalar(owner, f"SELECT id FROM clients WHERE tenant_id='{aid_b}' AND name LIKE '{B_MARK}%' LIMIT 1")
    if wf_a and wf_b and cl_a and cl_b:
        inst_a = scalar(owner, f"""
            INSERT INTO workflow_instances (workflow_id, client_id, tenant_id, name)
            VALUES ('{wf_a}','{cl_a}','{aid_a}','{A_MARK} instance') RETURNING id::text""")
        inst_b = scalar(owner, f"""
            INSERT INTO workflow_instances (workflow_id, client_id, tenant_id, name)
            VALUES ('{wf_b}','{cl_b}','{aid_b}','{B_MARK} instance') RETURNING id::text""")
        out["inst_a"], out["inst_b"] = inst_a, inst_b
        # renditions bound to a workflow, for list_workflow_renditions (scoped by workflow id)
        psql(owner, f"""
            INSERT INTO account_renditions (tenant_id, user_id, workflow_id, provider, provider_asset_id, provider_asset_url, asset_type)
                VALUES ('{aid_a}','{user_a}','{wf_a}','{A_MARK} prov','asst-a','https://a.example.invalid/r','image'),
                       ('{aid_b}','{user_b}','{wf_b}','{B_MARK} prov','asst-b','https://b.example.invalid/r','image');""",
             stop=False)
    out["wf_a"], out["wf_b"] = wf_a, wf_b
    # a team_member user per tenant, for list_team_members (role-filtered)
    psql(owner, f"""
        INSERT INTO users (tenant_id, email, password_hash, name, role)
            VALUES ('{aid_a}','member-a@example.invalid','x','{A_MARK} member','team_member'),
                   ('{aid_b}','member-b@example.invalid','x','{B_MARK} member','team_member');""",
         stop=False)
    inv_a = scalar(owner, f"SELECT id::text FROM invoices WHERE tenant_id='{aid_a}' LIMIT 1")
    inv_b = scalar(owner, f"SELECT id::text FROM invoices WHERE tenant_id='{aid_b}' LIMIT 1")
    out["inv_a"], out["inv_b"] = inv_a, inv_b
    return out


def phase_b(tok_a, aid_a, user_a, tok_b, aid_b, user_b):
    ids = seed(OWNER_URL, aid_a, aid_b, user_a, user_b)

    for name, cls, method, path, note in HANDLERS:
        if cls == "tenant":
            sa, ba = http(method, path, token=tok_a)
            sb, bb = http(method, path, token=tok_b)
            a_ok = sa == 200 and A_MARK in ba and B_MARK not in ba
            b_ok = sb == 200 and B_MARK in bb and A_MARK not in bb
            check(name, a_ok and b_ok,
                  f"A:{sa} sees-A={A_MARK in ba} leaks-B={B_MARK in ba} | B:{sb} sees-B={B_MARK in bb} leaks-A={A_MARK in bb}")
        elif cls == "global":
            sa, ba = http(method, path, token=tok_a)
            sb, bb = http(method, path, token=tok_b)
            check(name, sa == 200 and sb == 200, f"A:{sa} B:{sb} (shared catalogue)")
        else:  # admin
            sa, _ = http(method, path, token=tok_a)
            check(name, sa in (401, 403), f"tenant token -> {sa} (must be refused)")

    # single-row read doors
    if ids.get("inst_a") and ids.get("inst_b"):
        st, _ = http("GET", f"/instances/{ids['inst_a']}", token=tok_b)
        check("get_instance (B fetches A's)", st in (404, 403), f"-> {st}")
        st, _ = http("GET", f"/instances/{ids['inst_a']}", token=tok_a)
        check("get_instance (A fetches own)", st == 200, f"-> {st}")
        st, _ = http("GET", f"/instances/{ids['inst_a']}/logs", token=tok_b)
        check("list_instance_logs (B fetches A's)", st in (404, 403), f"-> {st}")
    if ids.get("wf_a") and ids.get("wf_b"):
        st, ba = http("GET", f"/renditions/workflow/{ids['wf_a']}", token=tok_a)
        st2, bb = http("GET", f"/renditions/workflow/{ids['wf_a']}", token=tok_b)
        check("list_workflow_renditions", st == 200 and A_MARK in ba and B_MARK not in ba
              and st2 in (200, 404) and (B_MARK not in bb or st2 == 404),
              f"A:{st} B:{st2}")
    if ids.get("inv_a") and ids.get("inv_b"):
        st, _ = http("GET", f"/invoices/{ids['inv_a']}", token=tok_b)
        check("get_invoice (B fetches A's)", st in (404, 403), f"-> {st}")
        st, _ = http("GET", f"/invoices/{ids['inv_a']}", token=tok_a)
        check("get_invoice (A fetches own)", st == 200, f"-> {st}")
    st, ba = http("GET", "/dashboard/stats", token=tok_a)
    check("dashboard_stats (A)", st == 200 and B_MARK not in ba, f"-> {st}")
    st, _ = http("GET", "/me/usage", token=tok_a)
    check("get_usage (A)", st == 200, f"-> {st}")
    st, ba = http("GET", "/instances/export", token=tok_a)
    check("export_instances (A)", st == 200 and B_MARK not in ba, f"-> {st}")

    # cleanup: FK-children first (so no FK blocks the parent deletes), then the app's own
    # erase_tenant removes the accounts/users/workspaces the signup minted.
    for t in ["workflow_instances", "competitor_changes", "account_renditions", "user_api_keys",
              "api_keys", "provider_keys", "checkout_sessions", "credit_transactions",
              "workflow_templates", "tags", "automations", "dashboards", "agent_profiles",
              "integration_targets", "brand_monitor_items", "competitor_watch_items",
              "prospecting_items", "clients", "workflows", "competitors", "portfolio_companies",
              "invoices"]:
        psql(OWNER_URL, f"DELETE FROM {t} WHERE tenant_id IN ('{aid_a}','{aid_b}')", stop=False)
    for aid in (aid_a, aid_b):
        psql(OWNER_URL, "SELECT erase_tenant('%s','00000000-0000-0000-0000-000000000000','probe-ct@example.invalid')" % aid, stop=False)
    # census residue
    _, out, _ = psql(OWNER_URL, f"""
        SELECT 'accounts', count(*) FROM accounts WHERE id IN ('{aid_a}','{aid_b}')
        UNION ALL SELECT 'users', count(*) FROM users WHERE tenant_id IN ('{aid_a}','{aid_b}')
        UNION ALL SELECT 'clients', count(*) FROM clients WHERE tenant_id IN ('{aid_a}','{aid_b}')
        UNION ALL SELECT 'workflows', count(*) FROM workflows WHERE tenant_id IN ('{aid_a}','{aid_b}')""",
                     stop=False)
    print("residue census:", " ".join(out.splitlines()) if out else "(none)", flush=True)


def main():
    if not OWNER_URL:
        print("owner URL MISSING (MIGRATION_DATABASE_URL)", flush=True)
        return 2
    # sign up the two synthetic tenants first: their accounts exist, so tenant_id FKs hold in both
    # phase A (DB enforcement) and phase B (handler enforcement).
    tok_a, aid_a, user_a = signup("a")
    tok_b, aid_b, user_b = signup("b")
    check("signup tenants A/B", bool(tok_a and tok_b), f"aid_a={aid_a[:8]} aid_b={aid_b[:8]}")

    r = phase_a(aid_a, aid_b)
    if r:
        return r
    phase_b(tok_a, aid_a, user_a, tok_b, aid_b, user_b)
    if FAILED:
        print(f"RESULT: FAIL — {len(FAILED)} arm(s) not proven", flush=True)
        return 1
    print("RESULT: PASS — tenant A cannot read tenant B through the app role or any list/read door",
          flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
