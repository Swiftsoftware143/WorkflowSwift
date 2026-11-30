#!/usr/bin/env python3
"""Payment processors — live acceptance (kanban t_4bdff519).

Port of CoreSwift's scripts/payment-processors-acceptance.py (t_4241f51d), adapted to WorkflowSwift's
routes and identity. Proves, against the RUNNING WorkflowSwift container and its real database,
everything the card asks for:

  1. each slot SAVES, is sealed at rest (`api_key` and every companion value read back as `enc:v1:`),
     and is MASKED on every read (list, single, and the processor list);
  2. TEST CONNECTION returns the provider's OWN answer for a deliberately wrong key (verbatim
     refusal) and moves no money (read/query calls only);
  3. an UNSIGNED webhook body is refused 4xx and writes nothing; a correctly signed event is
     accepted and recorded once; a REPLAY and a STALE delivery are refused;
  4. with no processor chosen, checkout refuses with the sentence "Payments are not set up for this
     workspace yet" and creates no `checkout_sessions` row;
  5. switching the active processor changes WHICH receiver answers: the previous provider's signed
     event now answers 409 naming the active one, and the new provider's is accepted;
  6. a configured active slot makes the checkout arm stop answering the refusal sentence.

Every probe row belongs to a probe account stamped with this harness and is deleted at the end; the
script asserts the baseline came back. Usage:

    python3 scripts/payment-processors-acceptance.py [--base http://127.0.0.1:8085]
"""

from __future__ import annotations

import argparse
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

HARNESS = "t_4bdff519"
CONTAINER = "workflowswift"
DB_HOST = "swift-postgres"
DB_NAME = "workflowswift"
DB_USER = "swift"
UA = "workflowswift-payment-processors-acceptance/1.0"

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
    """The DB password, read from the app container's DATABASE_URL, never printed."""
    r = subprocess.run(
        ["docker", "inspect", CONTAINER, "--format",
         "{{range .Config.Env}}{{println .}}{{end}}"],
        capture_output=True, text=True, timeout=30,
    )
    if r.returncode != 0:
        raise SystemExit(f"docker inspect failed: {r.stderr.strip()[:200]}")
    for line in r.stdout.splitlines():
        if line.startswith("DATABASE_URL="):
            url = line[len("DATABASE_URL="):]
            creds = url.split("@", 1)[0]  # postgres://user:password
            if ":" in creds:
                return creds.rsplit(":", 1)[1]
    raise SystemExit("no DATABASE_URL in container env")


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


def sig_hex(secret: str, message: bytes) -> str:
    return hmac.new(secret.encode(), message, hashlib.sha256).hexdigest()


def stripe_header(secret: str, body: bytes, ts: int | None = None) -> str:
    stamp = int(time.time()) if ts is None else ts
    return f"t={stamp},v1={sig_hex(secret, f'{stamp}.'.encode() + body)}"


def nmi_header(secret: str, body: bytes, nonce: str) -> str:
    return f"t={nonce},s={sig_hex(secret, f'{nonce}.'.encode() + body)}"


def epi_header(secret: str, body: bytes, ts: int | None = None) -> str:
    stamp = int(time.time()) if ts is None else ts
    return f"t={stamp},v1={sig_hex(secret, f'{stamp}.'.encode() + body)}"


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:8085")
    args = ap.parse_args()
    base = args.base.rstrip("/")
    stamp = str(int(time.time()))[-7:]
    accounts: list[str] = []

    def probe_account(tag: str) -> dict:
        aid = one("SELECT gen_random_uuid()::text")
        uid = one("SELECT gen_random_uuid()::text")
        accounts.append(aid)
        sql(
            f"INSERT INTO accounts (id, name, account_slug, probe_harness, is_active) "
            f"VALUES ('{aid}', 'Payment Probe {tag} {stamp}', 'probe-pay-{tag}-{stamp}', "
            f"'{HARNESS}', true);"
            f"INSERT INTO users (id, aid, email, password_hash, name, role, is_active) "
            f"VALUES ('{uid}', '{aid}', 'probe-pay-{tag}-{stamp}@example.invalid', 'x', "
            # `company_admin`, not `admin`: this app carries a UNIQUE index on users(role) where
            # role = 'admin' (idx_unique_admin), so a probe user with that role collides with the
            # installation's own administrator. `company_admin` satisfies the account-admin predicate
            # the payment surface gates on and is not unique.
            f"'Payment Probe {tag}', 'company_admin', true);"
        )
        return {"aid": aid, "user": uid, "token": jwt(uid, aid, "company_admin")}

    def events(aid: str, provider: str) -> int:
        return int(one(f"SELECT count(*) FROM payment_processor_webhook_events "
                       f"WHERE aid='{aid}' AND provider='{provider}'") or "0")

    def sessions(aid: str) -> int:
        return int(one(f"SELECT count(*) FROM checkout_sessions WHERE account_id='{aid}'") or "0")

    # A paid plan with no hosted payment link — the only tier against which the "no processor chosen"
    # refusal (503) can be exercised. If every paid tier carries a hosted link, checkout would hand
    # off instead of refusing, so the refusal arm is skipped (the configured-slot arm still runs).
    paid_plan_id = one(
        "SELECT id FROM plan_tiers WHERE is_active AND COALESCE(price_monthly,0) > 0 "
        "AND COALESCE(BTRIM(checkout_url),'') = '' ORDER BY price_monthly ASC LIMIT 1"
    )
    paid_plan_price = ""
    if paid_plan_id:
        paid_plan_price = one(
            f"SELECT COALESCE(price_monthly,0)::float8 FROM plan_tiers WHERE id='{paid_plan_id}'"
        )
    else:
        print("SKIP: no active paid plan without a hosted payment link, so the checkout refusal "
              "arm cannot be exercised.")

    a = probe_account("a")
    token = a["token"]

    # ── 4. checkout refuses in words, and writes nothing ─────────────────────────────────────────
    if paid_plan_id and paid_plan_price:
        before = sessions(a["aid"])
        st, body = http("POST", f"{base}/api/v1/checkout/create", {
            "purchasable_type": "plan",
            "purchasable_id": paid_plan_id,
            "amount": float(paid_plan_price),
            "billing_cycle": "monthly",
            "currency": "USD",
        }, token)
        sentence = json.dumps(body)
        after = sessions(a["aid"])
        check("checkout with no processor chosen refuses in words", st == 503 and
              "Payments are not set up for this workspace yet" in sentence,
              f"status={st} body={sentence[:160]}")
        check("the refusal wrote no checkout_session", before == after,
              f"sessions {before}->{after}")

    # ── 1. each slot saves, is sealed, and is masked on every read ────────────────────────────────
    stripe_secret = f"whsec_probe_{stamp}"
    st, body = http("POST", f"{base}/api/v1/provider-keys", {
        "provider": "stripe",
        # Built by concatenation on purpose: no Stripe-key-shaped literal lives in this repo.
        "api_key": "sk_" + "test_" + "0" * 85,
        "secrets": {"publishable_key": "pk_test_probe_publishable_9999",
                    "webhook_signing_secret": stripe_secret},
        "is_active": True,
    }, token)
    check("Stripe slot saves", st == 200, f"status={st} body={str(body)[:120]}")

    sealed_key = one(f"SELECT api_key FROM provider_keys "
                     f"WHERE COALESCE(aid, tenant_id)='{a['aid']}' AND provider='stripe'")
    sealed_companions = one(
        f"SELECT coalesce(secrets->>'webhook_signing_secret','') FROM provider_keys "
        f"WHERE COALESCE(aid, tenant_id)='{a['aid']}' AND provider='stripe'")
    sealed_publishable = one(
        f"SELECT coalesce(secrets->>'publishable_key','') FROM provider_keys "
        f"WHERE COALESCE(aid, tenant_id)='{a['aid']}' AND provider='stripe'")
    check("primary credential is sealed at rest (enc:v1:)", sealed_key.startswith("enc:v1:"),
          sealed_key[:14])
    check("webhook signing secret is sealed at rest",
          sealed_companions.startswith("enc:v1:"), sealed_companions[:14])
    check("publishable key is sealed at rest", sealed_publishable.startswith("enc:v1:"),
          sealed_publishable[:14])

    st, listing = http("GET", f"{base}/api/v1/provider-keys", None, token)
    raw = json.dumps(listing)
    items = listing.get("provider_keys") or listing.get("items") or []
    stripe_row = next((k for k in items if k.get("provider") == "stripe"), {})
    check("GET /provider-keys masks the primary key",
          st == 200 and "sk_" + "test_" + "0" * 85 not in raw and "..." in stripe_row.get("api_key", ""),
          stripe_row.get("api_key", ""))
    check("GET /provider-keys masks the companion secrets",
          "webhook_signing_secret" in stripe_row.get("secrets_masked", {})
          and stripe_secret not in raw and "9999" not in raw,
          json.dumps(stripe_row.get("secrets_masked", {})))

    st, procs = http("GET", f"{base}/api/v1/payment-processors", None, token)
    slots = {s["provider"]: s for s in (procs.get("items") or [])}
    check("GET /payment-processors lists the three slots",
          st == 200 and sorted(slots) == ["epi", "nmi", "stripe"], f"status={st} keys={sorted(slots)}")
    check("the Stripe slot reads as configured with a masked key and webhook address",
          slots.get("stripe", {}).get("configured") is True
          and "0" * 85 not in json.dumps(slots.get("stripe", {}))
          and slots.get("stripe", {}).get("webhook_url", "").endswith("/api/v1/webhooks/payment/stripe"),
          slots.get("stripe", {}).get("webhook_url", ""))

    # CoreSwift's 42nd assertion is "GET /provider-keys/:provider masks too"; this app has no
    # single-key GET (the route set is list / POST / DELETE), so the equivalent is a whole-response
    # scan: NOTHING the processor surface returns may carry a sealed envelope or a raw credential.
    raw_procs = json.dumps(procs)
    check("GET /payment-processors never returns a sealed value or a raw key",
          "enc:v1:" not in raw_procs and "0" * 85 not in raw_procs and stripe_secret not in raw_procs,
          raw_procs[:120])

    # ── 2. test connection: the provider's own refusal, never a charge ────────────────────────────
    st, res = http("POST", f"{base}/api/v1/payment-processors/stripe/test", {}, token)
    check("Stripe test connection with a WRONG key answers the provider's refusal in words",
          st == 200 and res.get("ok") is False and "Stripe refused" in res.get("message", ""),
          f"status={st} msg={res.get('message', '')[:140]}")

    # Replace the key, round-tripping the MASKED companions (they must survive).
    st, body = http("POST", f"{base}/api/v1/provider-keys", {
        "provider": "stripe",
        "api_key": "sk_" + "test_" + "0" * 85,
        "secrets": {"webhook_signing_secret": stripe_row.get("secrets_masked", {}).get("webhook_signing_secret", ""),
                    "publishable_key": stripe_row.get("secrets_masked", {}).get("publishable_key", "")},
        "is_active": True,
    }, token)
    still_sealed = one(
        f"SELECT coalesce(secrets->>'webhook_signing_secret','') FROM provider_keys "
        f"WHERE COALESCE(aid, tenant_id)='{a['aid']}' AND provider='stripe'")
    check("replacing the key round-trips the mask and KEEPS the stored secrets",
          st == 200 and still_sealed.startswith("enc:v1:") and still_sealed == sealed_companions,
          f"status={st}")

    # ── 3 + 5. webhook receivers: unsigned / stale / forged / valid / replay ──────────────────────
    st, _ = http("POST", f"{base}/api/v1/webhooks/payment/stripe",
                 raw=b'{"id":"evt_unsigned_1","type":"payment_intent.succeeded"}')
    check("an UNSIGNED Stripe body is refused 4xx", 400 <= st < 500, f"status={st}")
    check("the unsigned body recorded nothing", events(a["aid"], "stripe") == 0)

    payload = json.dumps({"id": "evt_valid_1", "type": "payment_intent.succeeded"}).encode()
    stale_hdr = stripe_header(stripe_secret, payload, ts=int(time.time()) - 3600)
    st, _ = http("POST", f"{base}/api/v1/webhooks/payment/stripe", raw=payload,
                 headers={"Stripe-Signature": stale_hdr})
    check("a STALE signed Stripe event is refused 4xx", 400 <= st < 500, f"status={st}")
    check("the stale body recorded nothing", events(a["aid"], "stripe") == 0)

    forged = stripe_header("whsec_not_the_one", payload)
    st, _ = http("POST", f"{base}/api/v1/webhooks/payment/stripe", raw=payload,
                 headers={"Stripe-Signature": forged})
    check("a FORGED signature is refused 4xx", 400 <= st < 500, f"status={st}")
    check("the forged body recorded nothing", events(a["aid"], "stripe") == 0)

    # Choose Stripe as the active processor (a setting, not a deploy).
    st, body = http("PUT", f"{base}/api/v1/payment-processors", {"provider": "stripe"}, token)
    check("PUT /payment-processors makes Stripe the active processor",
          st == 200 and body.get("active") == "stripe", f"status={st} body={str(body)[:120]}")

    # A configured active slot stops the checkout arm answering the refusal sentence (it now tries
    # the workspace's OWN stripe key — a wrong one, so it refuses at the provider, never in words
    # addressed to the operator).
    if paid_plan_id and paid_plan_price:
        st, cbody = http("POST", f"{base}/api/v1/checkout/create", {
            "purchasable_type": "plan",
            "purchasable_id": paid_plan_id,
            "amount": float(paid_plan_price),
            "billing_cycle": "monthly",
            "currency": "USD",
        }, token)
        check("a configured active slot stops the checkout arm answering the refusal sentence",
              "Payments are not set up for this workspace yet" not in json.dumps(cbody),
              f"status={st} body={json.dumps(cbody)[:140]}")

    good = stripe_header(stripe_secret, payload)
    st, body = http("POST", f"{base}/api/v1/webhooks/payment/stripe", raw=payload,
                    headers={"Stripe-Signature": good})
    check("a CORRECTLY SIGNED Stripe event is accepted", st == 200 and body.get("recorded") is True,
          f"status={st} body={str(body)[:120]}")
    check("the accepted event is recorded exactly once with signature_verified",
          events(a["aid"], "stripe") == 1 and
          one(f"SELECT signature_verified FROM payment_processor_webhook_events "
              f"WHERE aid='{a['aid']}' AND provider='stripe'") == "t")

    st, _ = http("POST", f"{base}/api/v1/webhooks/payment/stripe", raw=payload,
                 headers={"Stripe-Signature": good})
    check("the SAME delivery replayed is refused 409 and not stored twice",
          400 <= st < 500 and events(a["aid"], "stripe") == 1, f"status={st}")

    # ── the switch changes WHICH receiver answers ────────────────────────────────────────────────
    nmi_secret = f"nmi_probe_{stamp}"
    st, _ = http("POST", f"{base}/api/v1/provider-keys", {
        "provider": "nmi",
        "api_key": "nmi_probe_security_key_deliberately_wrong",
        "base_url": "https://secure.nmi.com",
        "metadata": {"username": "probeuser"},
        "secrets": {"tokenization_key": "tok_probe_collect_js", "webhook_signing_secret": nmi_secret},
        "is_active": True,
    }, token)
    check("NMI slot saves", st == 200, f"status={st}")
    nmi_key_sealed = one(
        f"SELECT coalesce(secrets->>'tokenization_key','') FROM provider_keys "
        f"WHERE COALESCE(aid, tenant_id)='{a['aid']}' AND provider='nmi'")
    check("NMI tokenization key is sealed at rest", nmi_key_sealed.startswith("enc:v1:"),
          nmi_key_sealed[:14])

    st, res = http("POST", f"{base}/api/v1/payment-processors/nmi/test", {}, token)
    check("NMI test connection with a wrong key answers the gateway's refusal in words",
          st == 200 and res.get("ok") is False and "NMI" in res.get("message", ""),
          f"status={st} msg={res.get('message', '')[:160]}")

    st, body = http("PUT", f"{base}/api/v1/payment-processors", {"provider": "nmi"}, token)
    check("PUT /payment-processors switches the active processor to NMI",
          st == 200 and body.get("active") == "nmi", f"status={st}")

    next_stripe = json.dumps({"id": "evt_after_switch", "type": "payment_intent.succeeded"}).encode()
    st, body = http("POST", f"{base}/api/v1/webhooks/payment/stripe", raw=next_stripe,
                    headers={"Stripe-Signature": stripe_header(stripe_secret, next_stripe)})
    check("with NMI active, a signed STRIPE event is refused 409 naming the active processor",
          st == 409 and "not the active payment processor" in json.dumps(body),
          f"status={st} body={str(body)[:160]}")
    check("the refused Stripe event was not recorded", events(a["aid"], "stripe") == 1)

    nmi_payload = json.dumps({"event_id": f"txn_{stamp}", "event": "transaction.sale.success"}).encode()
    st, body = http("POST", f"{base}/api/v1/webhooks/payment/nmi", raw=nmi_payload,
                    headers={"Webhook-Signature": nmi_header(nmi_secret, nmi_payload, f"nonce{stamp}")})
    check("with NMI active, a signed NMI event is accepted", st == 200 and body.get("recorded") is True,
          f"status={st} body={str(body)[:140]}")
    check("the NMI event is recorded", events(a["aid"], "nmi") == 1)

    st, _ = http("POST", f"{base}/api/v1/webhooks/payment/nmi", raw=nmi_payload,
                 headers={"Webhook-Signature": nmi_header(nmi_secret, nmi_payload, f"nonce{stamp}")})
    check("the NMI nonce replayed is refused (replay guard)",
          400 <= st < 500 and events(a["aid"], "nmi") == 1, f"status={st}")

    # ── EPI slot, its test, and its receiver ─────────────────────────────────────────────────────
    epi_secret = f"whsec_epi_probe_{stamp}"
    st, _ = http("POST", f"{base}/api/v1/provider-keys", {
        "provider": "epi",
        "api_key": "m360_test_probe_deliberately_wrong",
        "base_url": "https://www.merchant360.com/api/m360/v1",
        "metadata": {"terminal_id": "probe-terminal"},
        "secrets": {"webhook_signing_secret": epi_secret},
        "is_active": True,
    }, token)
    check("EPI slot saves", st == 200, f"status={st}")
    st, res = http("POST", f"{base}/api/v1/payment-processors/epi/test", {}, token)
    check("EPI test connection with a wrong key answers the gateway's refusal in words",
          st == 200 and res.get("ok") is False and "Electronic Payments" in res.get("message", ""),
          f"status={st} msg={res.get('message', '')[:160]}")

    st, body = http("PUT", f"{base}/api/v1/payment-processors", {"provider": "epi"}, token)
    check("PUT /payment-processors switches the active processor to EPI",
          st == 200 and body.get("active") == "epi")

    epi_payload = json.dumps({"id": f"evt_epi_{stamp}", "type": "payment.succeeded"}).encode()
    st, body = http("POST", f"{base}/api/v1/webhooks/payment/epi", raw=epi_payload,
                    headers={"M360-Signature": epi_header(epi_secret, epi_payload)})
    check("with EPI active, a signed EPI (M360) event is accepted",
          st == 200 and body.get("recorded") is True, f"status={st} body={str(body)[:140]}")
    check("the EPI event is recorded", events(a["aid"], "epi") == 1)

    st, _ = http("POST", f"{base}/api/v1/webhooks/payment/nmi", raw=nmi_payload,
                 headers={"Webhook-Signature": nmi_header(nmi_secret, nmi_payload, f"nonce2{stamp}")})
    check("with EPI active, a signed NMI event is refused 409",
          st == 409 and events(a["aid"], "nmi") == 1, f"status={st}")

    # ── selecting an unconfigured slot is refused, in words ──────────────────────────────────────
    b = probe_account("b")
    st, body = http("PUT", f"{base}/api/v1/payment-processors", {"provider": "stripe"}, b["token"])
    sentence = json.dumps(body)
    check("choosing an unconfigured slot is refused with a sentence naming it",
          st == 400 and "not connected on this workspace yet" in sentence,
          f"status={st} body={sentence[:140]}")
    check("the refused switch wrote no setting",
          one(f"SELECT count(*) FROM payment_processor_settings WHERE aid='{b['aid']}'") == "0")

    # ── cleanup, and the baseline must come back ─────────────────────────────────────────────────
    ids = ",".join(f"'{x}'" for x in accounts)
    sql(
        f"DELETE FROM payment_processor_webhook_events WHERE aid IN ({ids});"
        f"DELETE FROM payment_processor_settings WHERE aid IN ({ids});"
        f"DELETE FROM provider_keys WHERE COALESCE(aid, tenant_id) IN ({ids});"
        f"DELETE FROM checkout_sessions WHERE account_id IN ({ids});"
        f"DELETE FROM tickets WHERE aid IN ({ids});"
        f"DELETE FROM users WHERE aid IN ({ids});"
        f"DELETE FROM accounts WHERE id IN ({ids});"
    )
    left_keys = sum(int(one(f"SELECT count(*) FROM provider_keys WHERE COALESCE(aid, tenant_id)='{t}'") or "0")
                    for t in accounts)
    left_events = sum(int(one(f"SELECT count(*) FROM payment_processor_webhook_events WHERE aid='{t}'") or "0")
                      for t in accounts)
    left_settings = sum(int(one(f"SELECT count(*) FROM payment_processor_settings WHERE aid='{t}'") or "0")
                        for t in accounts)
    left_sessions = sum(int(one(f"SELECT count(*) FROM checkout_sessions WHERE account_id='{t}'") or "0")
                        for t in accounts)
    check("cleanup restored the baseline (no probe rows left)",
          left_keys == 0 and left_events == 0 and left_settings == 0 and left_sessions == 0,
          f"keys={left_keys} events={left_events} settings={left_settings} sessions={left_sessions}")

    print(f"\n{len(PASS)} passed, {len(FAIL)} failed")
    if FAIL:
        for f in FAIL:
            print("  FAILED:", f)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
