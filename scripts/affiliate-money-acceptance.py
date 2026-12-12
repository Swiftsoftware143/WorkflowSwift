#!/usr/bin/env python3
"""Affiliate money half — live acceptance (kanban t_4be108e8).

Proves, against the RUNNING WorkflowSwift container, the checkout MDF half of the money contract:

  * a REFERRED account's NMI charge carries `merchant-defined-field-1` (the affiliate id) and
    `merchant-defined-field-2` ("workflowswift"), and the sale ALSO establishes a recurring
    subscription (`recurring=add_subscription`) so the fields ride every rebill;
  * an ORGANIC account's NMI charge carries NEITHER merchant-defined field (never an empty string).

The gateway is a LOCAL stub the NMI slot's `base_url` points at, so the proof needs no vendor
credential: the stub captures the exact `transact.php` form the charge arm sent and echoes a fake
`form-url`/`token-id`. The signed `user-upgraded` badge flip is proven by the unit tests in
`src/handlers/plan_handler.rs` (`user_upgraded_tests` — the sender's `sign_hmac` is byte-compatible
with the receiver's `signature_matches`, and the body/URL carry exactly the contract fields); the
full live delivery is gated on the flagship-side `/api/internal/events/user-upgraded` receiver
(swiftsoftware-ceo lane) and the checkout-completion webhook's legacy `payment_providers` wiring
(t_72d1107a finding), both out of this card's lane.

Every probe row is stamped with this harness and deleted at the end.

Usage: python3 scripts/affiliate-money-acceptance.py [--base http://127.0.0.1:8085]
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import hmac
import json
import socket
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from http.server import BaseHTTPRequestHandler, HTTPServer

HARNESS = "t_4be108e8"
CONTAINER = "workflowswift"
DB_HOST = "swift-postgres"
DB_NAME = "workflowswift"
DB_USER = "swift"
UA = "workflowswift-affiliate-money-acceptance/1.0"

PASS: list[str] = []
FAIL: list[str] = []


def check(name: str, ok: bool, detail: str = "") -> None:
    (PASS if ok else FAIL).append(name)
    print(("PASS  " if ok else "FAIL  ") + name + (f"  [{detail}]" if detail else ""))


def http(method: str, url: str, body=None, token: str | None = None,
         raw: bytes | None = None, headers: dict | None = None):
    data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Content-Type", "application/json")
    req.add_header("User-Agent", UA)
    if token:
        req.add_header("Authorization", "Bearer " + token)
    for k, v in (headers or {}).items():
        req.add_header(k, v)
    try:
        with urllib.request.urlopen(req, timeout=45) as r:
            payload = r.read()
            try:
                return r.status, json.loads(payload.decode()) if payload else {}
            except ValueError:
                return r.status, {"raw": payload.decode(errors="replace")}
    except urllib.error.HTTPError as e:
        payload = e.read()
        try:
            return e.code, json.loads(payload.decode()) if payload else {}
        except ValueError:
            return e.code, {"raw": payload.decode(errors="replace")}


def pgpassword() -> str:
    r = subprocess.run(
        ["docker", "inspect", CONTAINER, "--format",
         "{{range .Config.Env}}{{println .}}{{end}}"],
        capture_output=True, text=True, timeout=30,
    )
    if r.returncode != 0:
        raise SystemExit(f"docker inspect failed: {r.stderr.strip()[:200]}")
    # The probe INSERT/DELETE runs as the `swift` owner (MIGRATION_DATABASE_URL), which bypasses RLS
    # and can write probe accounts; the runtime DATABASE_URL is the app's own NOSUPERUSER role.
    for line in r.stdout.splitlines():
        if line.startswith("MIGRATION_DATABASE_URL="):
            creds = line.split("=", 1)[1].split("@", 1)[0]
            if ":" in creds:
                return creds.rsplit(":", 1)[1]
    for line in r.stdout.splitlines():
        if line.startswith("DATABASE_URL="):
            creds = line.split("=", 1)[1].split("@", 1)[0]
            if ":" in creds:
                return creds.rsplit(":", 1)[1]
    raise SystemExit("no MIGRATION_DATABASE_URL/DATABASE_URL in container env")


PGPASSWORD = pgpassword()


def sql(sql_text: str) -> list[list[str]]:
    r = subprocess.run(
        ["docker", "exec", "-e", f"PGPASSWORD={PGPASSWORD}", DB_HOST,
         "psql", "-U", DB_USER, "-d", DB_NAME, "-At", "-F", "\x1f",
         "-v", "ON_ERROR_STOP=1", "-c", sql_text],
        capture_output=True, text=True, timeout=60,
    )
    if r.returncode != 0:
        raise SystemExit(f"SQL failed: {r.stderr.strip()[:400]}\n--- {sql_text[:200]}")
    return [line.split("\x1f") for line in r.stdout.splitlines() if line.strip()]


def one(sql_text: str) -> str:
    rows = sql(sql_text)
    return rows[0][0] if rows else ""


def jwt_secret() -> str:
    r = subprocess.run(["docker", "exec", CONTAINER, "printenv", "JWT_SECRET"],
                       capture_output=True, text=True, timeout=30)
    if r.returncode != 0 or not r.stdout.strip():
        raise SystemExit(f"could not read JWT_SECRET from {CONTAINER}: {r.stderr.strip()[:200]}")
    return r.stdout.strip()


JWT = jwt_secret()


def b64(b: bytes) -> str:
    return base64.urlsafe_b64encode(b).rstrip(b"=").decode()


def jwt(sub: str, aid: str, role: str = "admin", ttl: int = 1800) -> str:
    now = int(time.time())
    head = b64(json.dumps({"alg": "HS256", "typ": "JWT"}, separators=(",", ":")).encode())
    body = b64(json.dumps({"sub": sub, "aid": aid, "role": role, "iat": now, "exp": now + ttl},
                          separators=(",", ":")).encode())
    sig = b64(hmac.new(JWT.encode(), f"{head}.{body}".encode(), hashlib.sha256).digest())
    return f"{head}.{body}.{sig}"


# ── NMI gateway stub: capture the transact.php form, echo a fake 3-step answer ──
CAPTURED: list[dict[str, str]] = []


class NmiStub(BaseHTTPRequestHandler):
    def do_POST(self):
        length = int(self.headers.get("Content-Length", 0))
        raw = self.rfile.read(length).decode(errors="replace")
        form = dict(urllib.parse.parse_qsl(raw, keep_blank_values=True))
        CAPTURED.append(form)
        token = f"tok_probe_{len(CAPTURED)}"
        form_url = f"https://gateway.stub/three-step/{token}"
        body = ("response=1&responsetext=SUCCESS&"
                f"form-url={urllib.parse.quote(form_url)}&token-id={token}")
        data = body.encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/x-www-form-urlencoded")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *args):  # silence the stub's access log
        pass


def free_port() -> int:
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


def start_nmi_stub():
    server = HTTPServer(("127.0.0.1", free_port()), NmiStub)
    t = threading.Thread(target=server.serve_forever, daemon=True)
    t.start()
    return server, server.server_address[1]


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:8085")
    args = ap.parse_args()
    base = args.base.rstrip("/")
    stamp = str(int(time.time()))[-7:]
    accounts: list[str] = []
    _, nmi_port = start_nmi_stub()

    # A real paid plan to check out (any positive-price tier).
    paid_plan_id = one(
        "SELECT id FROM plan_tiers WHERE is_active AND COALESCE(price_monthly,0) > 0 "
        "ORDER BY price_monthly ASC LIMIT 1"
    )
    if not paid_plan_id:
        print("SKIP: no active paid plan; cannot exercise the checkout charge arm.")
        return 1
    paid_plan_price = one(
        f"SELECT COALESCE(price_monthly,0)::float8 FROM plan_tiers WHERE id='{paid_plan_id}'"
    )

    def probe_account(tag: str, referred_by: str | None) -> dict:
        aid = one("SELECT gen_random_uuid()::text")
        uid = one("SELECT gen_random_uuid()::text")
        accounts.append(aid)
        referred = "NULL" if referred_by is None else f"'{referred_by}'"
        sql(
            f"INSERT INTO accounts (id, name, account_slug, probe_harness, is_active, "
            f"referred_by_affiliate_id) VALUES ('{aid}', 'Affiliate Probe {tag} {stamp}', "
            f"'probe-aff-{tag}-{stamp}', '{HARNESS}', true, {referred});"
            # `tenant_id` is the account FK (migration 151 renamed aid -> tenant_id). `company_admin`
            # (not `admin`) avoids the idx_unique_admin collision on the install's own admin.
            f"INSERT INTO users (id, tenant_id, email, password_hash, name, role) "
            f"VALUES ('{uid}', '{aid}', 'probe-aff-{tag}-{stamp}@example.invalid', 'x', "
            f"'Affiliate Probe {tag}', 'company_admin');"
        )
        return {"aid": aid, "user": uid, "token": jwt(uid, aid, "company_admin")}

    def arm_nmi(acct: dict) -> None:
        st, _ = http("POST", f"{base}/api/v1/provider-keys", {
            "provider": "nmi",
            "api_key": "nmi_probe_security_key",
            "base_url": f"http://127.0.0.1:{nmi_port}",
            "metadata": {"username": "probeuser"},
            "secrets": {"tokenization_key": "tok_probe_collect_js",
                        "webhook_signing_secret": f"nmi_probe_{stamp}"},
            "is_active": True,
        }, acct["token"])
        if st != 200:
            raise SystemExit(f"could not arm the NMI slot ({st})")
        st, _ = http("PUT", f"{base}/api/v1/payment-processors", {"provider": "nmi"}, acct["token"])
        if st != 200:
            raise SystemExit(f"could not set NMI active ({st})")

    def checkout(acct: dict):
        return http("POST", f"{base}/api/v1/checkout/create", {
            "purchasable_type": "plan",
            "purchasable_id": paid_plan_id,
            "amount": float(paid_plan_price),
            "billing_cycle": "monthly",
            "currency": "USD",
        }, acct["token"])

    # ── REFERRED account: the charge must carry both merchant-defined fields + a subscription ──
    affiliate_id = one("SELECT gen_random_uuid()::text")
    ra = probe_account("referred", affiliate_id)
    arm_nmi(ra)
    st, body = checkout(ra)
    url = body.get("checkout_url", "") if isinstance(body, dict) else ""
    check("referred checkout creates an NMI session (fake 3-step form-url)",
          st == 200 and url.startswith("https://gateway.stub/three-step/"),
          f"status={st} url={url[:70]}")
    form = CAPTURED[-1] if CAPTURED else {}
    check("referred charge carries merchant-defined-field-1 = affiliate id",
          form.get("merchant-defined-field-1") == affiliate_id,
          f"got={form.get('merchant-defined-field-1')!r}")
    check("referred charge carries merchant-defined-field-2 = workflowswift",
          form.get("merchant-defined-field-2") == "workflowswift",
          f"got={form.get('merchant-defined-field-2')!r}")
    check("referred charge is a sale that ALSO establishes a recurring subscription",
          form.get("type") == "sale" and form.get("recurring") == "add_subscription"
          and form.get("plan_payments") == "0",
          f"type={form.get('type')} recurring={form.get('recurring')}")

    # ── ORGANIC account: the charge must carry NEITHER merchant-defined field ──
    oa = probe_account("organic", None)
    arm_nmi(oa)
    st, _ = checkout(oa)
    check("organic checkout creates an NMI session", st == 200, f"status={st}")
    form2 = CAPTURED[-1] if CAPTURED else {}
    check("organic charge sends NEITHER merchant-defined field (never an empty string)",
          "merchant-defined-field-1" not in form2 and "merchant-defined-field-2" not in form2,
          f"mdf keys present={sorted(k for k in form2 if 'merchant' in k)}")

    # ── teardown (the current schema uses `tenant_id`, migration 151's rename of `aid`) ──
    ids = ",".join(f"'{x}'" for x in accounts)
    sql(
        f"DELETE FROM payment_processor_settings WHERE tenant_id IN ({ids});"
        f"DELETE FROM provider_keys WHERE tenant_id IN ({ids});"
        f"DELETE FROM checkout_sessions WHERE tenant_id IN ({ids});"
        f"DELETE FROM users WHERE tenant_id IN ({ids});"
        f"DELETE FROM accounts WHERE id IN ({ids});"
    )
    left = sum(int(one(f"SELECT count(*) FROM accounts WHERE id='{a}'") or "0") for a in accounts)
    check("cleanup restored the baseline (no probe accounts left)", left == 0, f"accounts left={left}")

    print(f"\n{len(PASS)} passed, {len(FAIL)} failed")
    for f in FAIL:
        print("  FAILED: " + f)
    return 0 if not FAIL else 1


if __name__ == "__main__":
    sys.exit(main())
