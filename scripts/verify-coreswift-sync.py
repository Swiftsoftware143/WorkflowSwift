#!/usr/bin/env python3
"""
verify-coreswift-sync.py — proof for the WorkflowSwift CoreSwift lead-sync switch
(kanban t_4b20c221), run against a SCRATCH database copy and a STUB hub.

It never writes to the live database and never contacts the real CoreSwift hub: the
probe tenant's provider_keys.base_url is pointed at the in-process stub before the app
boots, and the stub is the only thing listening on the address the app resolves.

Scenarios (each prints PASS/FAIL):
  ON   — switch enabled, capture -> exactly one stub POST, list_id top-level,
         product/interest tag present, lead row 'pushed'
  OFF  — switch removed, capture -> no stub POST, lead row status NULL
  5xx  — stub answers 503 -> row 'failed' + queue pending; flip to 200, wait for the
         sweep -> row 'pushed', queue 'sent', exactly one contact delivered

Usage: python3 scripts/verify-coreswift-sync.py
Run from the app repo root (the binary boots against ./migrations).
"""

import base64
import hashlib
import hmac
import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import threading
import time
import urllib.parse
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.path.join(REPO, "target", "release", "workflowswift-api")
CONTAINER = "workflowswift"
PGCONTAINER = "swift-postgres"

# ── helpers ────────────────────────────────────────────────────────────────────


def sh(cmd, **kw):
    return subprocess.run(cmd, capture_output=True, text=True, **kw)


def pg(args, pw, input_bytes=None):
    """Run a postgres client INSIDE the swift-postgres container with the real password.

    The session is BOUNDED (kanban t_6c93f4c9): a probe that creates or drops a database must
    either finish or die. An unbounded `dropdb` waits on a lock forever and looks exactly like a
    busy box — measured 2026-12-03, one spun for 4 days and pinned load at 19.6. `lock_timeout`
    makes a lock wait fail fast; `statement_timeout` caps the statement; the subprocess timeout
    caps the client itself, so no probe can outlive this script.
    """
    cmd = ["docker", "exec", "-e", f"PGPASSWORD={pw}",
           "-e", "PGOPTIONS=-c lock_timeout=15s -c statement_timeout=600s"]
    if input_bytes is not None:
        cmd.append("-i")          # attach stdin so psql can read the dump
    cmd += [PGCONTAINER] + args
    return subprocess.run(cmd, capture_output=True, text=True, input=input_bytes, timeout=900)


def psql(db, sql, pw):
    return pg(["psql", "-U", "swift", "-d", db, "-tAc", sql], pw).stdout.strip()


def live_env():
    """Read the live container's environment (key=value), never printed."""
    out = subprocess.run(
        ["docker", "exec", CONTAINER, "sh", "-c", 'tr "\\0" "\\n" < /proc/1/environ'],
        capture_output=True, text=True, check=True,
    ).stdout
    env = {}
    for line in out.splitlines():
        if "=" in line:
            k, _, v = line.partition("=")
            env[k] = v
    return env


def free_port():
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


def b64url(b):
    return base64.urlsafe_b64encode(b).rstrip(b"=").decode()


def make_jwt(secret, sub, aid):
    header = {"alg": "HS256", "typ": "JWT"}
    now = int(time.time())
    payload = {"sub": sub, "aid": aid, "role": "account_owner", "iat": now, "exp": now + 3600}
    seg = lambda d: b64url(json.dumps(d, separators=(",", ":")).encode())
    signing = f"{seg(header)}.{seg(payload)}"
    sig = hmac.new(secret.encode(), signing.encode(), hashlib.sha256).digest()
    return f"{signing}.{b64url(sig)}"


def http(method, url, token=None, body=None, timeout=10):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Content-Type", "application/json")
    if token:
        req.add_header("Authorization", f"Bearer {token}")
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return r.status, json.loads(r.read().decode() or "{}")
    except urllib.error.HTTPError as e:
        try:
            detail = json.loads(e.read().decode() or "{}")
        except Exception:
            detail = {}
        return e.code, detail


# ── stub hub ───────────────────────────────────────────────────────────────────


class Stub:
    """Records POST bodies to /api/external/contacts; answers 200 or 503 on demand."""

    def __init__(self, port):
        self.port = port
        self.mode = "ok"          # "ok" | "fail"
        self.requests = []        # list of dicts {path, body, auth}
        self.lock = threading.Lock()

        outer = self

        class H(BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def _read(self):
                n = int(self.headers.get("Content-Length", 0) or 0)
                raw = self.rfile.read(n) if n else b""
                return json.loads(raw.decode() or "{}") if raw else {}

            def do_POST(self):
                body = self._read()
                with outer.lock:
                    outer.requests.append({
                        "path": self.path,
                        "body": body,
                        "auth": self.headers.get("Authorization", ""),
                        "delivered": outer.mode == "ok",
                    })
                    mode = outer.mode
                if mode == "ok":
                    self._reply(200, {"ok": True})
                else:
                    self._reply(503, {"error": "hub temporarily down"})

            def _reply(self, code, obj):
                raw = json.dumps(obj).encode()
                self.send_response(code)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

        self.httpd = ThreadingHTTPServer(("127.0.0.1", port), H)
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)

    def start(self):
        self.thread.start()

    def stop(self):
        self.httpd.shutdown()
        self.httpd.server_close()

    def count(self):
        with self.lock:
            return len(self.requests)

    def delivered(self):
        with self.lock:
            return sum(1 for r in self.requests if r.get("delivered"))

    def bodies(self):
        with self.lock:
            return [r["body"] for r in self.requests]


# ── results ────────────────────────────────────────────────────────────────────

results = []


def check(name, ok, detail=""):
    results.append((name, ok, detail))
    print(f"  [{'PASS' if ok else 'FAIL'}] {name}" + (f" — {detail}" if detail else ""))


def main():
    live = live_env()
    url = live["DATABASE_URL"]
    pw = urllib.parse.unquote(urllib.parse.urlparse(url).password or "")
    jwt_secret = live["JWT_SECRET"]
    enc_secret = live["PROVIDER_KEY_ENC_SECRET"]

    probe_db = f"cs_sync_probe_workflowswift_{os.getpid()}"
    app_port = free_port()
    stub_port = free_port()

    # 1. scratch database: copy of live, never the live database.
    pg(["dropdb", "-U", "swift", "--if-exists", probe_db], pw)
    pg(["createdb", "-U", "swift", probe_db], pw)
    # pg_dump live -> probe (inside the postgres container, stdin to psql).
    dump = pg(["pg_dump", "-U", "swift", "workflowswift"], pw)
    load = pg(["psql", "-U", "swift", "-d", probe_db], pw, input_bytes=dump.stdout)
    if load.returncode != 0:
        print("FATAL: pg_dump | psql into probe failed:", load.stderr[-2000:])
        sys.exit(2)
    print(f"scratch db {probe_db} provisioned (copy of live)")

    # Pick the probe account: SwiftSoftware, which holds an active coreswift key (legacy
    # tenant_id column) and an active super-admin user.
    aid = psql(probe_db,
               "SELECT id FROM accounts WHERE id='98b21edd-ff52-4694-961a-74d991ca9786'", pw)
    user = psql(probe_db,
                "SELECT id FROM users WHERE aid='98b21edd-ff52-4694-961a-74d991ca9786' "
                "AND is_active ORDER BY created_at LIMIT 1", pw)
    assert aid and user, "probe account/user not found in scratch copy"
    print(f"probe account {aid} user {user}")

    # Point the account's coreswift key at the stub (legacy tenant_id column; the dual-read
    # resolver must find it — proving the resolver fix too) and give it a real-looking list id.
    stub_url = f"http://127.0.0.1:{stub_port}"
    psql(probe_db,
         f"UPDATE provider_keys SET base_url='{stub_url}' "
         f"WHERE provider='coreswift' AND is_active AND "
         f"(aid='{aid}' OR tenant_id='{aid}')", pw)

    # A workflow row so the capture's interest tag is real.
    import uuid as _uuid
    wf_id = str(_uuid.uuid4())
    wf_name = "New Customer Onboarding"
    psql(probe_db,
         f"INSERT INTO workflows (id, aid, name) VALUES ('{wf_id}', '{aid}', '{wf_name}') "
         f"ON CONFLICT (id) DO NOTHING", pw)

    token = make_jwt(jwt_secret, user, aid)

    # 2. stub hub
    stub = Stub(stub_port)
    stub.start()

    # 3. boot the freshly built release binary against the probe DB + stub.
    env = {
        "DATABASE_URL": f"postgres://swift:{pw}@localhost:5432/{probe_db}",
        "APP_HOST": "127.0.0.1",
        "APP_PORT": str(app_port),
        "JWT_SECRET": jwt_secret,
        "PROVIDER_KEY_ENC_SECRET": enc_secret,
        "INTERNAL_SYNC_KEY": live.get("INTERNAL_SYNC_KEY", ""),
        "CORESWIFT_URL": stub_url,
        "EMAIL_SENDING_PAUSED": "1",
        "RUST_LOG": "warn",
    }
    logf = open(f"/tmp/{probe_db}.boot.log", "w")
    proc = subprocess.Popen([BIN], env=env, cwd=REPO, stdout=logf, stderr=subprocess.STDOUT)
    print(f"booted {BIN} pid={proc.pid} port={app_port} stub={stub_url}")

    base = f"http://127.0.0.1:{app_port}"

    def wait_ready(timeout=60):
        t0 = time.time()
        while time.time() - t0 < timeout:
            try:
                with urllib.request.urlopen(f"{base}/api/v1/health", timeout=3) as r:
                    if r.status in (200, 401, 403, 404, 405):
                        return True
            except Exception:
                pass
            time.sleep(1)
        return False

    if not wait_ready():
        print("FATAL: app did not become ready")
        print(open(logf.name).read()[-3000:])
        sys.exit(2)
    print("app ready")

    # Ensure the sync switch starts OFF (absent).
    psql(probe_db,
         "UPDATE accounts SET settings = settings - 'coreswift_sync' WHERE id='%s'" % aid, pw)

    def capture(email, tag_src="website"):
        body = {
            "name": "Alice Example",
            "email": email,
            "phone": "+1 305 555 0199",
            "company": "Acme Tech",
            "source": tag_src,
            "workflow_id": wf_id,
        }
        return http("POST", f"{base}/api/v1/leads", token, body)

    def lead_status(email):
        return psql(probe_db,
                    f"SELECT coreswift_sync_status FROM leads WHERE aid='{aid}' "
                    f"AND email='{email}' ORDER BY created_at DESC LIMIT 1", pw)

    def queue_state():
        return psql(probe_db,
                    "SELECT status FROM coreswift_push_queue ORDER BY created_at DESC LIMIT 1", pw)

    list_id = str(_uuid.uuid4())

    # ── ON ──
    code, resp = http("PUT", f"{base}/api/v1/integrations/coreswift/sync", token,
                      {"enabled": True, "list_id": list_id, "tags": ["vip", "  ", "vip"]})
    check("ON: switch write answers 200", code == 200, f"code={code} resp={resp}")
    check("ON: switch normalised (dup tag dropped)", resp.get("sync", {}).get("tags") == ["vip"],
          f"tags={resp.get('sync', {}).get('tags')}")

    before = stub.count()
    code, resp = capture("alice.on@acmetech.com")
    check("ON: capture answers 201", code == 201, f"code={code}")
    time.sleep(2)
    bodies = stub.bodies()
    check("ON: exactly one stub POST", stub.count() - before == 1, f"count={stub.count() - before}")
    if bodies:
        b = bodies[-1]
        check("ON: list_id top-level", b.get("list_id") == list_id, f"list_id={b.get('list_id')}")
        tags = b.get("tags", [])
        check("ON: product/interest tag present", wf_name in tags, f"tags={tags}")
        check("ON: configured tag + base tag present",
              "vip" in tags and "workflowswift-lead" in tags, f"tags={tags}")
        check("ON: source_app present", b.get("source_app") == "workflowswift",
              f"source_app={b.get('source_app')}")
    check("ON: lead row pushed", lead_status("alice.on@acmetech.com") == "pushed",
          f"status={lead_status('alice.on@acmetech.com')}")

    # ── OFF ──
    code, _ = http("PUT", f"{base}/api/v1/integrations/coreswift/sync", token,
                   {"enabled": False, "list_id": list_id, "tags": []})
    check("OFF: switch write answers 200", code == 200, f"code={code}")
    before = stub.count()
    code, _ = capture("bob.off@acmetech.com")
    time.sleep(2)
    check("OFF: no stub POST", stub.count() == before, f"delta={stub.count() - before}")
    st = lead_status("bob.off@acmetech.com")
    check("OFF: lead row status NULL (never attempted)", st in ("", None), f"status={st!r}")

    # ── 5xx ──
    code, _ = http("PUT", f"{base}/api/v1/integrations/coreswift/sync", token,
                   {"enabled": True, "list_id": list_id, "tags": []})
    with stub.lock:
        stub.mode = "fail"
    delivered_before = stub.delivered()
    code, _ = capture("carol.5xx@acmetech.com")
    time.sleep(2)
    check("5xx: lead row failed", lead_status("carol.5xx@acmetech.com") == "failed",
          f"status={lead_status('carol.5xx@acmetech.com')}")
    check("5xx: queue row pending", queue_state() == "pending", f"queue={queue_state()}")

    with stub.lock:
        stub.mode = "ok"
    # The sweep runs on a 60 s ticker; wait up to 120 s for the queued row to be sent.
    ok = False
    t0 = time.time()
    while time.time() - t0 < 120:
        if queue_state() == "sent":
            ok = True
            break
        time.sleep(2)
    check("5xx: queue sent after sweep (<=120s)", ok, f"queue={queue_state()}")
    check("5xx: lead row pushed after retry", lead_status("carol.5xx@acmetech.com") == "pushed",
          f"status={lead_status('carol.5xx@acmetech.com')}")
    check("5xx: exactly one contact delivered", stub.delivered() - delivered_before == 1,
          f"delivered delta={stub.delivered() - delivered_before}")

    # ── teardown ──
    proc.send_signal(signal.SIGTERM)
    try:
        proc.wait(timeout=15)
    except subprocess.TimeoutExpired:
        proc.kill()
    stub.stop()
    logf.close()
    pg(["dropdb", "-U", "swift", "--if-exists", probe_db], pw)
    print(f"teardown: binary stopped, scratch db {probe_db} dropped")

    fails = [n for n, ok, _ in results if not ok]
    print()
    for n, ok, d in results:
        print(f"{'PASS' if ok else 'FAIL'}  {n}" + (f"  ({d})" if d else ""))
    print(f"RESULT: {'PASS' if not fails else 'FAIL'} ({len(results) - len(fails)}/{len(results)} checks)")
    sys.exit(0 if not fails else 1)


if __name__ == "__main__":
    main()
