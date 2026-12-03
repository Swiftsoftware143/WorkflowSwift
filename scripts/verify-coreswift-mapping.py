#!/usr/bin/env python3
"""
verify-coreswift-mapping.py — proof for WorkflowSwift's Zapier-style field mapping on the
CoreSwift lead push (kanban t_c9bc821b).

Nothing here touches the live databases: BOTH sides run from a COPY.

  * hub   = a copy of `coreswift_crm`, booted with the CoreSwift release binary on a free port
            (EMAIL_SENDING_PAUSED=1, portfolio outbox emptied, INTERNAL_SYNC_KEY randomised so no
            background tick can reach a live sibling app),
  * spoke = a copy of `workflowswift`, booted with its release binary on a free port, its copied
            CoreSwift credentials deactivated and the retry queue emptied BEFORE the first arm
            (a copied key would otherwise push probe traffic into the live hub).

Scenarios (each prints PASS/FAIL):
  ROUND-TRIP — PUT /integrations/coreswift/sync stores the mapping; status returns it; a rule naming
               an unknown source is dropped, and a duplicate rule is collapsed.
  MANUAL     — a manual push carrying fields.company_size=999 lands on the hub as the auto-created
               custom field "Employee Count" = 999, while the mapping rule aimed at `company` does NOT
               overwrite the company the capture supplied.
  CAPTURE    — a panel capture (POST /api/v1/leads) with a workflow lands `field:workflow` as
               "Workflow Name" on the hub, and the rule aimed at `company` again leaves the
               capture's own company alone.
  PUBLIC_INCOMING — POST /api/v1/incoming carrying `data: {company_size: 4242}` lands
               `field:company_size` as the hub custom field "Employee Count" = 4242 (the webhook
               door's free-form data is folded into the push's `fields`).
  CAPTURE_LEADS   — POST /api/v1/leads carrying `custom_fields: {company_size: 4343}` persists the
               answer on the lead row AND lands it as "Employee Count" = 4343 on the hub; a
               non-object `custom_fields` ([1,2]) answers 400 with the sentence; an unknown key
               ({totally_new_key: x}) is accepted (unknown keys are data, not an error).

Usage: python3 scripts/verify-coreswift-mapping.py
Run from the app repo root.
"""

import json
import os
import signal
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SPOKE_BIN = os.path.join(REPO, "target", "release", "workflowswift-api")
HUB_BIN = "/opt/swift/apps/CoreSwift-CRM/target/release/crm-swift"
SPOKE_CONTAINER = "workflowswift"
HUB_CONTAINER = "coreswiftcrm"
PGCONTAINER = "swift-postgres"
PROBE_EMAIL_PREFIX = "probe-t-c9bc821b"


def sh(cmd, **kw):
    return subprocess.run(cmd, capture_output=True, text=True, **kw)


def container_env(container):
    out = subprocess.run(
        ["docker", "exec", container, "sh", "-c", 'tr "\\0" "\\n" < /proc/1/environ'],
        capture_output=True, text=True, check=True,
    ).stdout
    env = {}
    for line in out.splitlines():
        if "=" in line:
            k, _, v = line.partition("=")
            env[k] = v
    return env


def db_password(env):
    return urllib.parse.unquote(urllib.parse.urlparse(env["DATABASE_URL"]).password or "")


def pg(args, pw, input_bytes=None):
    """Bounded postgres client inside the swift-postgres container (kanban t_6c93f4c9).

    A probe must finish or die: `lock_timeout` fails a lock wait fast (an unbounded `dropdb` spun
    for 4 days on 2026-12-03), `statement_timeout` caps the statement, and the subprocess timeout
    caps the client itself.
    """
    cmd = ["docker", "exec", "-e", f"PGPASSWORD={pw}",
           "-e", "PGOPTIONS=-c lock_timeout=15s -c statement_timeout=600s"]
    if input_bytes is not None:
        cmd.append("-i")
    cmd += [PGCONTAINER] + args
    return subprocess.run(cmd, capture_output=True, text=True, input=input_bytes, timeout=900)


def psql(db, sql, pw):
    r = pg(["psql", "-U", "swift", "-d", db, "-tAc", sql], pw)
    return r.stdout.strip()


def copy_db(target, source, pw):
    pg(["dropdb", "-U", "swift", "--if-exists", target], pw)
    pg(["createdb", "-U", "swift", target], pw)
    dump = pg(["pg_dump", "-U", "swift", source], pw)
    load = pg(["psql", "-U", "swift", "-d", target], pw, input_bytes=dump.stdout)
    if load.returncode != 0:
        print("FATAL: pg_dump | psql failed:", load.stderr[-2000:])
        sys.exit(2)
    DBS.append((target, pw))


PROCS = []
DBS = []


def bail(msg):
    """Leave nothing behind: stop every binary this run started and drop every scratch DB."""
    print("FATAL:", msg)
    for p in PROCS:
        try:
            p.send_signal(signal.SIGTERM)
            p.wait(timeout=10)
        except Exception:
            try:
                p.kill()
            except Exception:
                pass
    for db, pw in DBS:
        pg(["dropdb", "-U", "swift", "--if-exists", db], pw)
    sys.exit(2)


def free_port():
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


def http(method, url, token=None, body=None, timeout=15, internal_key=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Content-Type", "application/json")
    if token:
        req.add_header("Authorization", f"Bearer {token}")
    if internal_key is not None:
        req.add_header("x-internal-key", internal_key)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return r.status, json.loads(r.read().decode() or "{}")
    except urllib.error.HTTPError as e:
        try:
            detail = json.loads(e.read().decode() or "{}")
        except Exception:
            detail = {}
        return e.code, detail


results = []


def check(name, ok, detail=""):
    results.append((name, ok, detail))
    print(f"  [{'PASS' if ok else 'FAIL'}] {name}" + (f" — {detail}" if detail else ""))


def wait_ready(base, timeout=90):
    """Ready when the server ANSWERS on any path — a 404 on a guessed health path still proves the
    listener is up (CoreSwift answers /api/health, not /api/v1/health)."""
    t0 = time.time()
    while time.time() - t0 < timeout:
        for path in ("/api/v1/health", "/api/health", "/health"):
            try:
                with urllib.request.urlopen(f"{base}{path}", timeout=3) as r:
                    if r.status < 500:
                        return True
            except urllib.error.HTTPError as e:
                if e.code < 500:
                    return True
            except Exception:
                pass
        time.sleep(1)
    return False


def main():
    spoke_live = container_env(SPOKE_CONTAINER)
    hub_live = container_env(HUB_CONTAINER)
    spoke_pw = db_password(spoke_live)
    hub_pw = db_password(hub_live)

    tag = os.getpid()
    hub_db = f"cs_map_hub_{tag}"
    spoke_db = f"cs_map_spoke_{tag}"
    hub_port, spoke_port = free_port(), free_port()
    hub_url = f"http://127.0.0.1:{hub_port}"
    spoke_base = f"http://127.0.0.1:{spoke_port}"

    print(f"hub db {hub_db} / spoke db {spoke_db} (both copies)")
    copy_db(hub_db, "coreswift_crm", hub_pw)
    copy_db(spoke_db, "workflowswift", spoke_pw)

    # ── the probe hub must not act on the live world ──────────────────────────
    psql(hub_db, "DELETE FROM portfolio_sync_outbox", hub_pw)
    hub_env = dict(hub_live)
    hub_env.update({
        "DATABASE_URL": f"postgres://swift:{hub_pw}@localhost:5432/{hub_db}",
        "APP_HOST": "127.0.0.1",
        "APP_PORT": str(hub_port),
        "EMAIL_SENDING_PAUSED": "1",
        # A copied outbox row must never reach a live sibling app: the key it would present is wrong.
        "INTERNAL_SYNC_KEY": f"probe-not-a-key-{uuid.uuid4()}",
        "RUST_LOG": "warn",
    })
    hub_log = open(f"/tmp/{hub_db}.boot.log", "w")
    hub_proc = subprocess.Popen([HUB_BIN], env=hub_env, cwd=os.path.dirname(HUB_BIN),
                                stdout=hub_log, stderr=subprocess.STDOUT)
    PROCS.append(hub_proc)
    if not wait_ready(hub_url):
        bail("probe hub did not become ready: " + open(hub_log.name).read()[-2000:])
    print(f"probe hub ready on {hub_url}")

    # ── the probe spoke must not push with any copied credential ──────────────
    psql(spoke_db,
         "UPDATE provider_keys SET is_active=false WHERE provider='coreswift'", spoke_pw)
    psql(spoke_db, "DELETE FROM coreswift_push_queue", spoke_pw)

    # Scratch hub workspace (a copy of the hub DB: no mail can leave, EMAIL_SENDING_PAUSED=1).
    code, reg = http("POST", f"{hub_url}/api/auth/register", body={
        "name": "Probe Mapping",
        "email": f"{PROBE_EMAIL_PREFIX}-hub@swiftsoftware.com",
        "account_name": f"probe-mapping-t-c9bc821b-{tag}",
        "password": f"Probe-Map-{tag}-Aa1",
    })
    if code != 201 or not reg.get("api_key"):
        bail(f"probe hub workspace could not be created: {code} {reg}")
    # register returns the minted key as an OBJECT {id,name,key,prefix} on this hub.
    hub_key = reg["api_key"]["key"] if isinstance(reg["api_key"], dict) else reg["api_key"]
    if not isinstance(hub_key, str) or not hub_key:
        bail(f"probe hub workspace returned no usable key: {reg}")
    hub_tenant = reg["account"]["id"]
    print(f"probe hub workspace {hub_tenant} minted")

    # Probe spoke account: the SwiftSoftware workspace (holds an active super-admin user).
    aid = psql(spoke_db,
               "SELECT id FROM accounts WHERE id='98b21edd-ff52-4694-961a-74d991ca9786'",
               spoke_pw)
    user = psql(spoke_db,
                "SELECT id FROM users WHERE aid='98b21edd-ff52-4694-961a-74d991ca9786' "
                "AND is_active ORDER BY created_at LIMIT 1", spoke_pw)
    if not aid or not user:
        bail("probe spoke account/user not found in the copy")

    spoke_env = dict(spoke_live)
    spoke_env.update({
        "DATABASE_URL": f"postgres://swift:{spoke_pw}@localhost:5432/{spoke_db}",
        "APP_HOST": "127.0.0.1",
        "APP_PORT": str(spoke_port),
        "EMAIL_SENDING_PAUSED": "1",
        "CORESWIFT_URL": hub_url,
        "RUST_LOG": "warn",
    })
    spoke_log = open(f"/tmp/{spoke_db}.boot.log", "w")
    spoke_proc = subprocess.Popen([SPOKE_BIN], env=spoke_env, cwd=REPO,
                                  stdout=spoke_log, stderr=subprocess.STDOUT)
    PROCS.append(spoke_proc)
    if not wait_ready(spoke_base):
        bail("probe spoke did not become ready: " + open(spoke_log.name).read()[-2000:])
    print(f"probe spoke ready on {spoke_base}")

    # ── helpers ──────────────────────────────────────────────────────────────
    import base64
    import hashlib
    import hmac

    def b64url(b):
        return base64.urlsafe_b64encode(b).rstrip(b"=").decode()

    def make_jwt(secret, sub, aid_, role="account_owner"):
        header = {"alg": "HS256", "typ": "JWT"}
        now = int(time.time())
        payload = {"sub": sub, "aid": aid_, "role": role, "iat": now, "exp": now + 3600}
        seg = lambda d: b64url(json.dumps(d, separators=(",", ":")).encode())
        signing = f"{seg(header)}.{seg(payload)}"
        sig = hmac.new(secret.encode(), signing.encode(), hashlib.sha256).digest()
        return f"{signing}.{b64url(sig)}"

    token = make_jwt(spoke_live["JWT_SECRET"], user, aid)

    # The key is stored through the app's own encrypt path, pointed at the PROBE hub.
    code, resp = http("POST", f"{spoke_base}/api/v1/provider-keys", token, {
        "provider": "coreswift",
        "api_key": hub_key,
        "base_url": hub_url,
    })
    check("probe: spoke stores the scratch hub key", code in (200, 201),
          f"code={code} resp={resp}")

    def hub_contact(email):
        row = psql(hub_db,
                   f"SELECT coalesce(company,'') FROM contacts WHERE lower(email)=lower('{email}') "
                   f"LIMIT 1", hub_pw)
        return row

    def hub_field(email, label):
        # The hub stores the custom field's LABEL in lower case (the body keys are lowercased
        # before provisioning), so the read is case-insensitive on the label.
        return psql(hub_db,
                    "SELECT coalesce(v.value,'') FROM contacts c "
                    "JOIN contact_field_values v ON v.contact_id = c.id "
                    "JOIN contact_custom_fields f ON f.id = v.field_id "
                    f"WHERE lower(c.email)=lower('{email}') AND lower(f.label)=lower('{label}') "
                    "LIMIT 1", hub_pw)

    def stored_mapping():
        raw = psql(spoke_db,
                   f"SELECT coalesce(settings->'coreswift_sync'->'mapping','[]')::text "
                   f"FROM accounts WHERE id='{aid}'", spoke_pw)
        try:
            return json.loads(raw)
        except Exception:
            return []

    # ── ROUND-TRIP ───────────────────────────────────────────────────────────
    mapping = [
        {"from": "field:company_size", "to": "Employee Count"},
        {"from": "field:company_size", "to": "company"},
        {"from": "field:company_size", "to": "Employee Count"},  # duplicate -> collapsed
        {"from": "not-a-source", "to": "Ignored"},               # unknown source -> dropped
    ]
    code, resp = http("PUT", f"{spoke_base}/api/v1/integrations/coreswift/sync", token, {
        "enabled": True, "list_id": "", "tags": [], "mapping": mapping,
    })
    sync = (resp or {}).get("sync", {})
    check("ROUND-TRIP: switch write answers 200", code == 200, f"code={code} resp={resp}")
    check("ROUND-TRIP: duplicate collapsed, unknown source dropped",
          sync.get("mapping") == [{"from": "field:company_size", "to": "Employee Count"},
                                  {"from": "field:company_size", "to": "company"}],
          f"mapping={sync.get('mapping')}")
    code, status = http("GET", f"{spoke_base}/api/v1/integrations/coreswift/status", token)
    check("ROUND-TRIP: status returns the saved mapping",
          code == 200 and status.get("sync", {}).get("mapping") == sync.get("mapping"),
          f"status={status.get('sync')}")
    check("ROUND-TRIP: mapping persisted in accounts.settings",
          stored_mapping() == sync.get("mapping"), f"stored={stored_mapping()}")

    code, resp = http("PUT", f"{spoke_base}/api/v1/integrations/coreswift/sync", token, {
        "enabled": True, "list_id": "", "tags": [], "mapping": "not-a-list",
    })
    check("ROUND-TRIP: a non-list mapping is refused in words",
          code == 400 and "mapping" in json.dumps(resp), f"code={code} resp={resp}")

    # ── MANUAL ───────────────────────────────────────────────────────────────
    manual_email = f"{PROBE_EMAIL_PREFIX}-manual@swiftsoftware.com"
    code, resp = http("POST", f"{spoke_base}/api/v1/integrations/coreswift/push", token, {
        "first_name": "Probe", "last_name": "Mapping",
        "email": manual_email, "phone": "+1 305 555 0142",
        "company": "Captured Co",
        "fields": {"company_size": 999},
    })
    check("MANUAL: push answers 200", code == 200, f"code={code} resp={resp}")
    check("MANUAL: company kept the capture's own value (mapping never overwrites)",
          hub_contact(manual_email) == "Captured Co", f"company={hub_contact(manual_email)!r}")
    check("MANUAL: field:company_size landed as a hub custom field 'Employee Count' = 999",
          hub_field(manual_email, "Employee Count") == "999",
          f"value={hub_field(manual_email, 'Employee Count')!r}")

    # ── CAPTURE (the automatic door) ─────────────────────────────────────────
    wf_id = str(uuid.uuid4())
    wf_name = "Mapping Probe Workflow"
    psql(spoke_db,
         f"INSERT INTO workflows (id, aid, name) VALUES ('{wf_id}', '{aid}', '{wf_name}') "
         f"ON CONFLICT (id) DO NOTHING", spoke_pw)
    code, resp = http("PUT", f"{spoke_base}/api/v1/integrations/coreswift/sync", token, {
        "enabled": True, "list_id": "", "tags": [],
        "mapping": [{"from": "field:workflow", "to": "Workflow Name"},
                    {"from": "field:workflow", "to": "company"}],
    })
    check("CAPTURE: mapping armed", code == 200, f"code={code}")

    # NOT a probe-*@swiftsoftware.com address: the spoke deliberately keeps that harness class out of
    # the hub, so a capture there could never prove the fold. This name is probe-shaped anyway.
    cap_email = f"{PROBE_EMAIL_PREFIX}-capture@probe-t-c9bc821b-proof.com"
    code, resp = http("POST", f"{spoke_base}/api/v1/leads", token, {
        "name": "Probe Capture", "email": cap_email,
        "company": "Capture Co", "source": "website", "workflow_id": wf_id,
    })
    check("CAPTURE: panel lead create answers 201", code == 201, f"code={code} resp={resp}")
    ok = False
    for _ in range(20):
        if hub_field(cap_email, "Workflow Name") == wf_name:
            ok = True
            break
        time.sleep(1)
    check("CAPTURE: field:workflow landed as hub field 'Workflow Name'",
          ok, f"value={hub_field(cap_email, 'Workflow Name')!r}")
    check("CAPTURE: company kept the capture's own value",
          hub_contact(cap_email) == "Capture Co", f"company={hub_contact(cap_email)!r}")

    # ── PUBLIC_INCOMING (the webhook door carries data/custom_fields) ────────
    # The /api/v1/incoming door authenticates machines with x-internal-key; the probe spoke boots
    # with the LIVE spoke's own key (spoke_env is dict(spoke_live) + overrides), so the header must
    # be read from the copied container env and presented verbatim.
    internal_key = spoke_live.get("INTERNAL_SYNC_KEY", "")
    code, resp = http("PUT", f"{spoke_base}/api/v1/integrations/coreswift/sync", token, {
        "enabled": True, "list_id": "", "tags": [],
        "mapping": [{"from": "field:company_size", "to": "Employee Count"}],
    })
    check("PUBLIC_INCOMING: mapping armed", code == 200, f"code={code} resp={resp}")
    # Bind a workflow to source 'probe' so the incoming door matches it (trigger_type='incoming').
    in_wf_id = str(uuid.uuid4())
    psql(spoke_db,
         f"INSERT INTO workflows (id, aid, name, trigger_type, trigger_config) "
         f"VALUES ('{in_wf_id}', '{aid}', 'Incoming Probe Workflow', 'incoming', "
         f"'{{\"source\":\"probe\"}}'::jsonb) ON CONFLICT (id) DO NOTHING", spoke_pw)
    in_email = "probe-t19e2157f-incoming@probe-t19e2157f-proof.com"
    code, resp = http("POST", f"{spoke_base}/api/v1/incoming",
                      body={"source": "probe", "campaign_slug": "default",
                            "contact": {"first_name": "Probe", "last_name": "Incoming",
                                        "email": in_email},
                            "data": {"company_size": 4242}},
                      internal_key=internal_key)
    check("PUBLIC_INCOMING: incoming webhook accepted", code == 200,
          f"code={code} resp={resp}")
    ok = False
    for _ in range(20):
        if hub_field(in_email, "Employee Count") == "4242":
            ok = True
            break
        time.sleep(1)
    check("PUBLIC_INCOMING: field:company_size landed as hub 'Employee Count' = 4242",
          ok, f"value={hub_field(in_email, 'Employee Count')!r}")

    # ── CAPTURE_LEADS (the panel lead door carries custom_fields) ────────────
    code, resp = http("PUT", f"{spoke_base}/api/v1/integrations/coreswift/sync", token, {
        "enabled": True, "list_id": "", "tags": [],
        "mapping": [{"from": "field:company_size", "to": "Employee Count"}],
    })
    check("CAPTURE_LEADS: mapping armed", code == 200, f"code={code}")
    lead_email = "probe-t19e2157f-capture@probe-t19e2157f-proof.com"
    code, resp = http("POST", f"{spoke_base}/api/v1/leads", token, {
        "name": "Probe Capture", "email": lead_email,
        "company": "Capture Co", "source": "website",
        "custom_fields": {"company_size": 4343},
    })
    check("CAPTURE_LEADS: panel lead create answers 201", code == 201,
          f"code={code} resp={resp}")
    stored = psql(spoke_db,
                  f"SELECT coalesce(custom_fields->>'company_size','') FROM leads "
                  f"WHERE lower(email)=lower('{lead_email}') LIMIT 1", spoke_pw)
    check("CAPTURE_LEADS: lead row's custom_fields jsonb persists the answer",
          stored == "4343", f"custom_fields.company_size={stored!r}")
    ok = False
    for _ in range(20):
        if hub_field(lead_email, "Employee Count") == "4343":
            ok = True
            break
        time.sleep(1)
    check("CAPTURE_LEADS: field:company_size landed as hub 'Employee Count' = 4343",
          ok, f"value={hub_field(lead_email, 'Employee Count')!r}")

    # A non-object custom_fields is refused in words; an unknown key is just data, not an error.
    code, resp = http("POST", f"{spoke_base}/api/v1/leads", token, {
        "name": "Probe Bad Fields",
        "email": "probe-t19e2157f-bad@probe-t19e2157f-proof.com",
        "custom_fields": [1, 2],
    })
    check("CAPTURE_LEADS: a non-object custom_fields answers 400 with the sentence",
          code == 400 and "custom_fields must be a JSON object of answers" in json.dumps(resp),
          f"code={code} resp={resp}")
    code, resp = http("POST", f"{spoke_base}/api/v1/leads", token, {
        "name": "Probe Unknown Key",
        "email": "probe-t19e2157f-unknown@probe-t19e2157f-proof.com",
        "custom_fields": {"totally_new_key": "x"},
    })
    check("CAPTURE_LEADS: an unknown key is accepted with 201",
          code == 201, f"code={code} resp={resp}")

    # ── teardown ─────────────────────────────────────────────────────────────
    for proc in (spoke_proc, hub_proc):
        proc.send_signal(signal.SIGTERM)
        try:
            proc.wait(timeout=15)
        except subprocess.TimeoutExpired:
            proc.kill()
    spoke_log.close()
    hub_log.close()
    pg(["dropdb", "-U", "swift", "--if-exists", spoke_db], spoke_pw)
    pg(["dropdb", "-U", "swift", "--if-exists", hub_db], hub_pw)
    print("teardown: both binaries stopped, both scratch databases dropped")

    fails = [n for n, ok, _ in results if not ok]
    print()
    for n, ok, d in results:
        print(f"{'PASS' if ok else 'FAIL'}  {n}" + (f"  ({d})" if d else ""))
    print(f"RESULT: {'PASS' if not fails else 'FAIL'} ({len(results) - len(fails)}/{len(results)} checks)")
    sys.exit(0 if not fails else 1)


if __name__ == "__main__":
    main()
