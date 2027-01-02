# Admin Guide — WorkflowSwift

Audience: the **super admin** (the platform operator). Everything under `/api/v1/admin/*`
requires a super-admin JWT — `perm_is_super_admin` is checked at the API, so a tenant admin or
member gets `403`, not a hidden button. The payment-provider surface sits **outside** that prefix
and requires the **same flag** — `GET`/`POST /api/v1/payment-providers` and
`DELETE /api/v1/payment-providers/{provider_type}` — because reading this install's payment
configuration is as sensitive as changing it: the list carries the publishable keys, the test/live
mode and each provider's settings (never a secret value).

Base: `https://workflowswift.com/api/v1` · Health: `GET /api/v1/health` (public).

## Plan limits — settable AND enforced

This is the part of the platform that controls revenue, so it is worth stating exactly how it
works.

**One source of truth.** A plan's limits live in `plan_tiers`, in the `features` JSONB under the
**canonical key names**, mirrored into the legacy dedicated columns (`max_workflows`,
`max_users`, `retention_days`, `can_deploy_n8n`, `has_api_access`) so both views of
a plan agree.

**The public pricing page no longer reads these limits (2026-12-26).** `workflowswift.com/pricing` is a Start-free page only: it offers the free start and lists no
paid plan, price, tier or allowance. Plan limits and prices are shown in the app on **Plan &
Billing** to a signed-in user. The anonymous `GET /api/v1/public/plans` endpoint still exists,
but no public page calls it.

**The keys:**

- Numeric: `max_workflows`, `max_templates`, `max_instances`, `max_users`, `max_automations`,
  `max_integrations`, `max_api_keys`, `max_clients`, `max_portfolio`, `max_tags`,
  `max_industries`, `retention_days`
- On/off, **enforced by a gate**: `n8n_deploy`, `api_access`
- On/off, **support-tier promises** (not code gates — see below): `priority_support`,
  `dedicated_support`, `sla_guarantee`

**Retired keys (kanban t_1aa78926).** `csv_export`, `webhook_export` and `google_sheets` used to be
settable per plan and are gone — from `plan_tiers.features`, from the plan payloads and from
`src/features.rs::BOOLEAN_FLAG_KEYS` (migration `074_retire_export_entitlements.sql`). All three were
`true` on every plan including Free and **no code path in the crate honoured any of them**: there is
no CSV writer/store/download, no export contract to gate, and no Google credential, OAuth flow,
provider preset or destination row. A plan that advertises an entitlement the app cannot deliver is
the defect, not a feature. A flag belongs here only together with the gate that enforces it.

**Retired keys (kanban t_413b4aab).** `custom_branding`, `audit_logs` and `custom_reports` are gone
the same way (migration `075_retire_unbacked_plan_flags.sql`). They were off on Free but on from a
paid tier up, and each named a software capability the crate does not have:

- `custom_branding` — the `accounts` branding columns (`logo_url`, `branding_name`,
  `primary_color`, `accent_color`) have no writer, no reader and no renderer, and this app has no
  per-tenant public page to white-label in the first place. **The columns themselves were then
  dropped** (`077_drop_account_branding_columns.sql`, kanban t_731bf864), together with the equally
  unused `custom_domain`; they had 0 non-null values across all 8 accounts.
  **Not to be confused with per-account email branding** (kanban t_c3cfe7ba), which is live:
  `Profile & Account -> Email Branding` writes `brand_name` / `brand_color` into the account's
  `settings.email_branding` document and stores the logo bytes in `account_logos` (served by the
  public `GET /api/v1/branding/logo/{account_id}`); `src/email.rs` applies that header to every
  transactional send for the account. Only the old account-level white-label columns above were dropped.
- `audit_logs` — the `audit_logs` table holds **0 rows** and is written by nothing; its only
  reader (`GET /dashboard/activity`) was deleted by kanban t_3a8ccd2a.
- `custom_reports` — there is no report table, handler, route or console surface anywhere.

Removing them changed nothing a tenant could receive: no console renders these key names, the
tenant console reads `GET /api/v1/plans` for **name and price only**, and the marketing site never
names them. Do not re-add one without both the gate that enforces it and the surface that delivers it.

**Support-tier promises (kanban t_413b4aab) — deliberately NOT gated.** `priority_support`
("Priority email and chat support"), `dedicated_support` ("Dedicated account manager") and
`sla_guarantee` ("Service level agreement guarantee") have **no code path and are not supposed to**:
their mechanism is the support process, and which tier promises what is a pricing/support-contract
decision, not an engineering one. They stay in `plan_tiers.features` and
`plan_feature_definitions`, are named here on purpose, and are pinned by the
`boolean_keys_are_either_gated_or_documented_support_promises` test in `src/features.rs`, so the
next "a flag no gate reads" census does not re-flag them. If a future pass wants them *removed*,
that is a pricing decision to make first.

**Semantics:** `-1` or the string `"unlimited"` means unlimited; `0` means "not included in this
plan" (any attempt returns `402 Payment Required`); any other number is a hard cap and the
boundary is refused with `402`. A key that is absent is treated as *not configured* and allowed.

**Endpoints:**

| Endpoint | Method | Notes |
|---|---|---|
| `/api/v1/admin/plans` | GET | List plan tiers with their limits |
| `/api/v1/admin/plans` | POST | Create a plan — accepts the limit keys **either at the top level or inside `features`** |
| `/api/v1/admin/plans/{id}` | PUT | Update a plan — limits are **merged**, so saving one field never wipes the others |
| `/api/v1/admin/plans/{id}` | DELETE | Delete a plan |
| `/api/v1/admin/feature-definitions` | GET | The 16 canonical feature keys, their value type, default and category |

**Where enforcement happens:** `src/features.rs` resolves the account's plan
(`account_plans` → `accounts.plan_id` → the cheapest ACTIVE tier by price, `price_monthly` then
`name` — the free tier, so an account with no
plan falls back to the free tier rather than being unlimited) and applies
`enforce_feature_limit` / `enforce_plan_flag` at the API. Wired gates include: workflow creation
(`max_workflows`), templates (`max_templates`), instance creation (`max_instances`), team growth
(`max_users`), automations, integration targets, API-key creation (`max_api_keys` + `api_access`),
tags, portfolio companies, industries, plan creation, and **n8n deployment** (`n8n_deploy`).

**Default tiers as seeded:**

| Tier | Workflows | Users | Templates | Instances | API keys | Clients | Ret. days | n8n | API |
|---|---|---|---|---|---|---|---|---|---|
| Free | 3 | 2 | 3 | 10 | 1 | 5 | 30 | – | – |
| Starter | 15 | 10 | 10 | 100 | 3 | 25 | 30 | ✓ | ✓ |
| Professional | unlimited | 25 | 25 | 1000 | 10 | 100 | 90 | ✓ | ✓ |
| Enterprise | unlimited | unlimited | unlimited | unlimited | unlimited | unlimited | 365 | ✓ | ✓ |

## Accounts and tenants

| Endpoint | Method | Description |
|---|---|---|
| `/api/v1/admin/accounts` | GET | List all accounts (tenant) |
| `/api/v1/admin/accounts/create` | POST | Create an account |
| `/api/v1/admin/accounts/{id}` | DELETE | Delete the account and its data (cascades). The account's n8n `WFS <uuid>` workflow mirrors are retired **first**; if they cannot be retired (n8n unreachable or refusing) the whole delete is **refused with 502** — an orphaned mirror is permanent, while a retryable 502 is not. |
| `/api/v1/admin/accounts/{id}/retention` | PUT | Per-account retention override |
| `/api/v1/admin/usage` | GET | Usage dashboard — credits, executions, n8n status per account |
| `/api/v1/admin/impersonate` / `stop-impersonation` | POST | Support impersonation |

A tenant (`accounts`) carries ONE identifier: `account_slug`, NOT NULL UNIQUE (`tenants_slug_key`),
written by registration and the portfolio writers and read by the bridge and by this console's
account list. A second, nullable `slug` column used to sit beside it and was **dropped** on
2026-10-02 (migration 078, kanban t_27bd3765): no UNIQUE, no index, no view, no reader in the fleet,
6 of 8 rows NULL — and on the 2 rows that carried a value it was an exact copy of `account_slug`, so
`PUT /api/v1/accounts {"slug": "..."}` answered 200 while renaming a field nothing read.
`accounts` also carries footer text (`footer_year` / `footer_company`, writable via
`PUT /api/v1/accounts`), industry, retention days and **its own Hexomatic key**. The
`logo_url` / `branding_name` / `primary_color` / `accent_color` branding columns and the unused
`custom_domain` were **dropped** on 2026-10-02 (migration 077, kanban t_731bf864): nothing in this
app wrote or rendered them, so the schema no longer advertises white-label branding. The plan flag
that sold it (`custom_branding`) had already been retired by kanban t_413b4aab. (Per-account EMAIL
branding is a separate, live feature — `Profile & Account -> Email Branding`, kanban t_c3cfe7ba.)
Users (`users.aid`)
belong to one tenant; `users.role` is `admin` / `member` (`perm_is_super_admin` marks the platform
operator).

## Admin settings, retention and outbound providers

| Endpoint | Method | Description |
|---|---|---|
| `/api/v1/admin/settings` | GET | All settings |
| `/api/v1/admin/settings/{key}` | GET/PUT | Read/update one setting (secret values come back **masked**) |
| `/api/v1/admin/settings/email/test` | POST | Send a real test email |
| `/api/v1/admin/settings/sms/test` | POST | Send a real test SMS |
| `/api/v1/admin/retention` | GET/PUT | Platform retention policy |
| `/api/v1/admin/email-templates` | GET/POST | Message templates |
| `/api/v1/admin/email-templates/{id}` | PUT/DELETE | Edit/delete a template |
| `/api/v1/admin/site` | GET/PUT | Public site copy |
| `/api/v1/admin/industry-sources` | GET/POST | Industry data sources (+ `/seed`, `/{id}` DELETE) |

Email credentials are read from the **database only** — there is no environment fallback — and
the provider is an admin choice (`smtp`, `mailgun`, `sendgrid`, `sendiio`).

SMS credentials follow the same rule: `admin_settings.sms` holds
`{provider, api_key, api_secret, account_sid, from_number, api_url}`, the secret fields are sealed
at rest with the same `enc:v1:` envelope, there is no environment fallback, and the provider is an
admin choice (`twilio`, `vonage`). Both rows are edited in **Admin → Settings → Email Provider** and
**Admin → Settings → SMS Provider**; each card has a *Send test* button that performs a REAL send
and reports the provider's own answer — a fabricated "OK" is never shown.

### Notify channels — what a Notify step can actually deliver on

A Notify step's **Channel** is vocabulary, not free text, and it is **sender-backed**: the list the
console renders is exactly the list this install can deliver on
(`GET /api/v1/notify/channels`).

| Channel | What it does | When it is offered |
|---|---|---|
| `webhook` | POSTs `{message, data}` to a URL you own | always — it needs no provider |
| `email` | the app mails **your account's own people** | only while an **Email Provider** is configured |
| `sms` | the app texts **your account's own people** | only while an **SMS Provider** is configured |

Two rules hold fail-closed — at the write path *and* again at send time:

1. **Recipients are the account's own people only.** `email` reaches the account's users and its
   billing contact (the account's `company_admin`); `sms` reaches those same people's
   `users.phone`. A step may never name an address or number of its own: the API **refuses** a
   sender-backed step that carries a free-text `recipient`, and a row already stored in that shape
   is refused with a 400 and recorded — never sent. The platform is not an outbound relay on its own
   sending domain.
2. **Nothing undeliverable is offered.** A channel whose sender is not configured is refused at the
   write path, refused again at send time if the provider is removed later, and reported by
   `POST /api/v1/workflows/validate-steps`.

Every attempt is recorded in `notify_send_attempts` — `sent`, `failed`, `refused` or `throttled`,
with the channel, the recipient and the reason. No outcome is silent. A per-account hourly cap
bounds a runaway workflow: `plan_tiers.max_notify_per_hour` (`-1` = unlimited, editable in the
plans editor) with the install-wide fallback `admin_settings.limits.notify_per_hour`; past the cap
the dispatch route answers **429** and the attempt is recorded `throttled`.

`users.phone` is where an SMS destination lives — set it on the account's own user records, in
E.164 form (`+15551234567`). A person with no phone on file is shown as not selectable in the
step's recipient picker rather than being silently dropped.

| Endpoint | Method | Description |
|---|---|---|
| `/api/v1/notify/channels` | GET | The channels this install can deliver on (what the console offers) |
| `/api/v1/notify/recipients` | GET | The account's own people, for the step's recipient picker |
| `/api/v1/notify/dispatch` | POST | Machine-keyed (`X-Internal-Key`); the mirrored n8n Notify send |

The mirrored n8n copy carries **no provider credential**: its Notify node is a plain
`httpRequest` that POSTs `{workflow_id, step_index}` to `/api/v1/notify/dispatch`, and the app sends
from the provider configured above. That is deliberately not an `emailSend`/SMTP node — that node
type declares an `smtp` credential this n8n does not hold, and ONE such node made a tenant's entire
generated workflow un-activatable (`Missing required credential: smtp`).

### ConsentLayer sender checks — the two checks every Notify send makes (shadow)

Every Notify **email** or **sms** send asks the shared consent service (ConsentLayer,
`https://consent.mcontrol.fyi`) **twice per message**, from the one send path both doors use
(`notify::deliver`): once **before the send is queued** (for every recipient, before anything is
prepared) and again **immediately before the provider call**. The n8n mirror needs no check of its
own: its Notify node POSTs `/api/v1/notify/dispatch`, which runs the same two checks.

- **Tenant mapping**: `consent.tenants.external_ref = workflowswift:<account uuid>` — one consent
  tenant per WorkflowSwift account: the eight accounts that existed when the per-account map was
  written (`7ea4dbb5…`, `f9a64f84…`, `3e3a9325…`, `3dec3f26…`, `98b21edd…`, `c63ef5e5…`,
  `95f98a18…`, `071173ad…`), every account created since (provisioned automatically — below), and
  the app's platform tenant `workflowswift:00000000-0000-0000-0000-000000000001` (the app-wide
  do-not-mail list's tenant). Every channel is in **shadow** (`approval_reference` names card
  t_2db6df2f / t_ac939682 / t_56b19136; shadow before a live sender is connected).
- **Credentials — one per account** (cards t_2db6df2f, t_56b19136): each consent tenant has its own
  `system_integration` credential (source system `workflowswift`). The eight accounts that existed
  when the map was written are held in the app environment: `CONSENT_LAYER_URL`,
  `CONSENT_LAYER_TENANTS` (a JSON map account uuid → `{token, consent_tenant_id, credential_id}`),
  optional `CONSENT_LAYER_TIMEOUT_MS` (default 2000 ms) — never in code. A check presents **the
  account's own credential**, so its decision and every suppression it is judged against live in
  that account's consent tenant. The retired single `CONSENT_LAYER_TOKEN` (SwiftSoftware's account
  credential) is no longer read. Rotate per account by minting a new credential in ConsentLayer,
  updating the map entry and redeploying, then revoking the old one.
- **A new account is provisioned automatically** (card t_56b19136): the out-of-band job
  `/opt/swift/bin/ws-consent-tenant-provision.py` (cron, every 5 minutes) finds every account in
  neither map and for each one creates its consent tenant `workflowswift:<account uuid>`, stages
  all 8 channels in **shadow** (creating a tenant stages no enforcement rows), mints its
  `system_integration` credential and writes the account's row — the token sealed with the app's
  own envelope — into the `consent_layer_tenants` table. The app reads that table itself
  (`credential_for`), so a new account's checks land in its own consent tenant with no env edit,
  no redeploy and no manual step. Idempotent: re-running it changes nothing already provisioned.
- **An account not provisioned yet** (the window between signup and the next provisioning run, at
  most one 5-minute interval) uses the **platform tenant's** credential
  (`workflowswift:00000000-…-000000000001`, the tenant that owns the app's one do-not-mail list
  and already holds the backfilled opt-outs) and logs a WARN naming the account — never another
  customer's credential. If even the platform entry is absent the check records an error and the
  send fails closed.
- **Relay source system**: WorkflowSwift is a relay (`can_grant` false) — it never records a
  consent; a grant answers 422 `source_cannot_vouch`.
- **What each answer does** (one row per check in `consent_check_log`, shown on the Instances →
  Consent checks panel):

  | Answer | What the sender does |
  |---|---|
  | `allowed: true` | sends |
  | `allowed: false`, `must_block: true` | **STOPS** the step — a suppression (opt-out, hard bounce, complaint) always stops, even in shadow. Nothing is sent, the run ends `failed`, the steps behind it do not run, and the step is **not retried** |
  | `allowed: false`, `must_block: false` (shadow) | logs it (`blocked = false`) and **continues** — shadow records, it does not enforce |
  | any error, timeout, non-2xx or unreadable reply | **FAIL CLOSED**: the step stops, nothing is sent, the run ends `failed`, no retry |

  The decision's `valid_until` is 60 s out and is never reused: only the two fresh answers a
  message asks for are used (a queue answer older than 60 s would be re-checked at the send point).

- **Rollout switches** — there is no per-workspace switch in WorkflowSwift; the levers live on the
  ConsentLayer side and are set by the platform admin with an approval reference:
  `consent.tenant_channel_enforcement` (per channel) `shadow` → `read_only` → `enforce` — moving
  `email` and/or `sms` to `enforce` makes every non-allowed answer `must_block` (the full stop).
  The `consent.tenant_policies` switches are all OFF by default and each needs an
  `approval_reference`: `cold_email_prospecting` (lets a suppression-checked cold email through),
  `missed_call_textback` (24-hour text-back after a missed call), `offline_evidence_for_phone`
  (accepts paper/imported evidence for text and voice consent), `max_consent_age_days` (consent
  older than this is expired) and `business_engagements` (which engagements make a person warm).
  This app asks only on purpose `service` (a workflow notification to the account's own people),
  which needs consent or a real relationship, so the marketing switches do not change what a
  Notify step asks.
- **Sender-side opt-out pushes** (card t_03e01a00): `compliance::suppress` — the ONE writer of
  `email_suppressions` (the public opt-out page, the console do-not-mail list and the mail-events
  receiver all go through it) — spawns a bounded `POST {CONSENT_LAYER_URL}/v1/suppression-events`
  after the row is committed, under the **platform tenant's** `system_integration` credential
  (`workflowswift:00000000-0000-0000-0000-000000000001` — the app has ONE do-not-mail list under
  its platform tenant, so that consent tenant is where its opt-out record lives;
  `source.system = workflowswift`; WorkflowSwift is a relay, so a suppression pushes and a grant
  answers 422 `source_cannot_vouch`). Body: subject email, `channel: email`, `purpose: service`
  (this app's only send class), `action: suppressed`, `reason: opt_out`,
  `source.record_id = <email_suppressions row id>`, `captured_at` = the row's `created_at`,
  `actor: person / notify_list_remove`, `note: WorkflowSwift opt-out`, and
  `idempotency_key = workflowswift:suppression:<address>:<mail_class>:<row id>` — one stable key per
  local row, never the clock (the same opt-out twice replays as one event; a fresh row after a lift
  is a new event). A row written by the mail-events receiver (`source = provider_event`, a Mailgun
  bounce/complaint/unsubscribed) is NOT pushed — ConsentLayer's Mailgun feed already records it —
  and a `transactional`-class row is not a service opt-out. At most 2 retries with backoff on 5xx /
  `retryable: true`; a 4xx is a bug and is logged; a failed push (`tracing::warn`) never fails the
  opt-out. No token or URL in the env → skipped with a log. A local suppression lift is never
  pushed (lifts are admin-only with evidence in ConsentLayer). WorkflowSwift has no local SMS
  opt-out list, so only email opt-outs push.
- **Completed-send reports** (card t_620febe1 addendum): once the provider accepted a message,
  `notify::deliver` spawns `POST {CONSENT_LAYER_URL}/v1/send-reports` with
  `{decision_id: <the Send-point decision id>, idempotency_key: "workflowswift:send:<notify_send_attempts row id>"}`
  and the **account's own** credential — the same one that made the decision it reports on
  (no channel, purpose or correlation_key — the service copies them from the decision). Only a
  `sent` result is reported; a withheld (including harness-domain-withheld), failed, refused or
  consent-blocked send never is. A failed report is logged and never fails, delays or retries the
  send.
- **Monitoring**: ConsentLayer `scripts/monitor.sql` rule 5 alerts when one `correlation_key`
  passes 10 `must_block` rows — a sender retrying after being told to stop. The step stops on the
  first denial, so such a row is a loop to fix, not normal traffic.
- **Surfaces**: `GET /api/v1/notify/consent-checks` (session-scoped, newest 500 for the account)
  is what the panel reads; `consent_check_log` (migration 173) is tenant-scoped with the standard
  `tenant_isolation` policy, so account erasure sweeps it. `notify_send_attempts` gains the status
  `consent_blocked`; `POST /api/v1/notify/dispatch` answers 400 for it (a 4xx, so n8n does not
  retry).

## Workspaces, agents and tickets

Users create **workspaces** within their tenant (the `portfolio_companies` table); a workspace carries
a name and a slug, `POST` takes an optional `industry_slug` that seeds that workspace's dashboard, and
`GET /api/v1/agents?workspace_id={id}` scopes the agent list to one workspace. **Provider keys are
per tenant, never per workspace** — see BYOK below.

| Endpoint | Method | Description |
|---|---|---|
| `/api/v1/workspaces` | GET/POST | List/create workspaces |
| `/api/v1/workspaces/{id}` | DELETE | Delete a workspace |
| `/api/v1/agents?workspace_id={id}` | GET | Agents in a workspace |
| `/api/v1/tickets` | GET/POST | Ticket list / create |

**Paperclip** is the agent-orchestration layer *above* WorkflowSwift (task assignment, budgets,
execution history). It is not a WorkflowSwift user-facing feature and nothing in the user sidebar
exposes it — WorkflowSwift only hands work off and receives results.

### In-app support chat (signed-in consoles)

Every signed-in console screen mounts the CoreSwift help-centre support widget in the bottom-right
corner, addressed to this deployment's own helpdesk desk. The desk id is **not hardcoded**: it is
read at runtime from the public help-centre index (`GET https://app.coreswiftcrm.com/api/public/helpdesk/kb/index`,
field `tenant_id`) — the same desk the help centre embeds — so a different install resolves its own
desk. The console loads the widget cross-origin (`https://app.coreswiftcrm.com/s/<tenant>/widget.js`;
CoreSwift's public routes answer `access-control-allow-origin: *`) and a ticket filed from the chat
lands in the SwiftSoftware desk queue.

Rules the console enforces: the widget loads only while a session is live; signing out (or a refused
session) removes the script tag and the widget's DOM nodes, so the bubble never sits on the sign-in
screen; exactly one bubble per page — the console loads no NewOaks embed (NewOaks stays on the public
marketing pages), and the bubble sits above the console guide "?" button (48px at bottom 24 / right
24) so the corner never overlaps.

## BYOK — provider keys

Keys the **customer** brings (OpenAI, Resend/SendGrid, social, CoreSwift, …) are stored in
`provider_keys` **per tenant** (`aid`), one row per (tenant, provider), entered in the app UI.

| Endpoint | Method | Description |
|---|---|---|
| `/api/v1/provider-keys` | GET | List configured providers — **values masked** |
| `/api/v1/provider-keys` | POST | Save/update a tenant provider key |
| `/api/v1/provider-keys/{provider}` | DELETE | Remove a provider key |
| `/api/v1/provider-keys/{provider}/test` | POST | Live connection probe |
| `/api/v1/provider-presets`, `/available-providers` | GET | Preset catalogue (public) |

Every read endpoint returns the key masked (`sk-…161`); the raw value is never returned. There is
no env-var-only provider and no single global admin paste — if a provider has no per-tenant key,
the related feature is simply "not connected".

**Storage note (measured 2026-10-02, kanban t_c603a937):** `provider_keys.api_key` is **ciphertext
at rest** — `enc:v1:` + base64, AES-256 via pgcrypto, master key only in the process environment
(`PROVIDER_KEY_ENC_SECRET`); migration `048` arms it, a DB CHECK refuses a value without the prefix,
and a write fails closed when the master key is absent. `api_keys.key_hash` (the WorkflowSwift-issued
keys) is argon2-hashed; `integration_targets.api_key` uses the same envelope (migration `053`).

## Integration Center — CoreSwift

| Endpoint | Method | Description |
|---|---|---|
| `/api/v1/integrations/coreswift/status` | GET | Is a CoreSwift key connected, and its base URL |
| `/api/v1/integrations/coreswift/lists` | GET | Proxy the CoreSwift lists catalogue |
| `/api/v1/integrations/coreswift/push` | POST | Manual push of captured leads |
| `/api/v1/user-keys` | GET/POST | Per-user integration keys (+ `/{id}` DELETE, `/{id}/reveal`, `/{id}/regenerate`) |

The per-user `user_integrations` family (`GET`/`POST /api/v1/integrations`, `/native`,
`/native/{provider}`, `DELETE /{provider}`, `/health-check`) and the console's "My Integrations"
panel were RETIRED on 2026-10-02 (kanban t_cb839034): that store had 0 rows and no delivery path
read it — every delivery path reads `provider_keys` — so those paths answer 404, and the table is
dropped by migration `076`. `GET /api/v1/integrations/resolve` (the step-provider resolver) and the
CoreSwift spoke above are unaffected.

Inbound: `POST /api/v1/incoming` (internal key) is the single endpoint every Swift tool pushes
to — WorkflowSwift matches the payload to an active workflow, creates an instance and steps
through it, dispatching to integration targets and n8n. A workflow only dispatches to a target when
its step carries a seeded `integration_target_id` (see below).

MultiDirectory referral events can also arrive this way, e.g.
`{ "event": "referral_verified", "referrer_email": "...", "referee_email": "...", "zaarcash_earned": 100 }`,
and a workflow can turn them into notifications or CRM updates.

## Integration targets & step dispatch — operator-provisioned

Measured 2026-10-02 (kanban t_97a0bd3f). Targets exist and dispatch works; the **binding** has no
shipped writer, so it is provisioned server-side.

- **Targets** (`integration_targets`, aid-scoped) are created/edited in the admin console under
  **Integrations → Integration Targets** (`GET/POST /api/v1/integration-targets`, `PUT/DELETE
  /api/v1/integration-targets/{id}`). Each row carries `webhook_url`, a `provider_preset`,
  `allowed_domains` and `daily_limit`; `webhook_security::check_webhook_security` enforces the
  domain allowlist and the daily cap, counting rows in `delivery_log`.
- **The URL source** is the target's `webhook_url` or, when that is blank, its `provider_preset` — a
  key in `integration_provider_presets`, served by `GET /api/v1/provider-presets`
  (8 rows). The console's **Integration Targets** panel offers the catalogue as a SELECT, the create
  and update routes validate the key against it (an unknown key is a field-level 422, never a
  23503), and both accept `provider_preset` — a string sets it, `null` clears it. `forward_dispatch`
  appends the payload's `path` to the preset's `base_url`, and the dispatch security gate validates
  that same effective URL, so a preset-routed target needs no webhook URL at all (kanban t_cb839034
  wired this half of the routing contract: until then the read was live while 5/5 rows had no writer
  for the column).
- **The binding** is the column `workflow_steps.integration_target_id`.
  The executor reads it at `src/execution.rs` in the arm
  `"integration" | "integration_dispatch"`, i.e. **a step dispatches only if its `step_type` is
  `integration`**. Neither the Builder (15 types) nor the app's own `POST
  /api/v1/workflows/validate-steps` vocabulary (25 types) contains that type, and the steps API
  (`POST/PUT /api/v1/workflows/{id}/steps`) accepts no `integration_target_id` field — a request
  carrying one is accepted and the value is dropped. Seed it with SQL; there is no UI to bind a step
  and none is wanted until a tenant can create its own targets. Migration `072` retired migration
  018's other step columns (`api_path` / `api_method` on both step tables, and this table's
  `integration_target_id` twin): measured 0 readers, 0 writers, 0 non-default rows, and installing a
  template copies only `step_type/name/description/sort_order/config` into `workflow_steps`.
- **Credential:** `forward_dispatch` sends `Authorization: Bearer <key>` + `x-api-key: <key>` from,
  in order, **(1)** the credential stored ON THE TARGET ROW (`integration_targets.api_key`, ciphertext
  at rest; set at create, rotated/cleared via `api_key` on `PUT /api/v1/integration-targets/{id}`),
  else **(2)** the account's `provider_keys` row. A target credential that cannot be decrypted fails
  the dispatch (5xx, reason in `delivery_log`) instead of falling back to the account key; with
  neither set the POST goes out unauthenticated. Before 2026-10-02 the target-row `api_key` was read
  by no path at all, so a target created with one still dispatched with no auth header (kanban
  t_c603a937). The account row's `metadata.auth_type` still picks the `basic`/`x-api-key` shape, and
  a `_forward_auth` string in the payload body overrides the Authorization header last.
- **One-shot dispatch:** `POST /api/v1/integration-dispatch?target_id={id}` forwards one JSON body to
  the target (auth'd route; every attempt is counted in `delivery_log`). The legacy
  `n8n-templates/*.json` name `/api/integration-dispatch` (no `/v1`) — the API is mounted at
  `/api/v1`, so those URLs are unrouted; n8n flows must use `/api/v1/integration-dispatch`.

## Affiliate product auto-sync

Plan changes sync to FunnelSwift's `affiliate_products`: create → `action: create`, update →
`action: update`, delete → `action: deactivate`. The sync is asynchronous and needs
`FUNNELSWIFT_URL` (default `http://localhost:8080`).

## Industries and dashboards

The platform ships **6 industries**: site-flipping, e-commerce, saas, government-contracting,
real-estate, marketing-agency. Each account gets a dashboard tab per selected industry, seeded
with Data Cards; industry data sources can be `api`, `webhook`, `rss` or `scraper` and cost
credits per call.

| Endpoint | Method | Description |
|---|---|---|
| `/api/v1/industries` | GET | List industries (public) |
| `/api/v1/accounts/industry` | GET/PUT | Account industries (GET lists linked; PUT sets primary) |
| `/api/v1/accounts/industry/{slug}` | DELETE | Remove an industry dashboard from the account |
| `/api/v1/dashboard/tabs` | GET | Tab-navigated dashboard (per-industry tabs + widgets) |
| `/api/v1/dashboard/workspace`, `/stats`, `/timeline`, `/widgets` | GET | Dashboard data — `/stats` totals are rendered on the dashboard (workflows / clients / templates) |
| `/api/v1/dashboard/push-widget-data` | POST | Ingest custom metrics |

## Credits, payments and affiliates

- **1 credit per execution**; a run without credits is refused.
- **The plan's included credit allowance is what makes a workspace runnable.** Each tier declares
  it in `features.credits_monthly` (Admin → Plans, the *Credits Monthly* box); migration 118 seeded
  the shipped tiers with 50 / 250 / 1000 / 5000 credits and never overwrites a number an operator
  has set. The allowance is granted **once per workspace**, at the moment it first lands on a plan —
  the public signup, the operator's *assign plan*, a resolved plan-request ticket, and the fleet
  portfolio sync all go through the same one statement
  (`handlers::credit_handler::grant_plan_welcome_credits`), which refuses to fire when the workspace
  already has any credit row, so a plan move or a re-sync can never re-credit or farm credits. A
  tier that declares **no** allowance grants one credit per workflow it includes
  (`features.max_workflows`, finite positive only) — the fallback that keeps a new tier from
  reproducing the 2026-11-18 defect in which every tier declared nothing and no workspace could run
  a single workflow. A declared `0` means "this tier grants none" and is honoured.
- **There is no monthly renewal.** `credit_transactions.billing_month` is reserved and read by
  nothing: the allowance is the *first month*, and later top-ups are credit packs the team grants by
  hand from the Credits screen's request queue. Workspaces that existed before migration 118 and had
  never had a credit row were backfilled with their plan's allowance (`reference_id = 'migration_118'`).
- Checkout: `/api/v1/checkout/create`, `/checkout/sessions`; providers configured per plan via
  `/api/v1/payment-providers`. Webhooks: `POST /api/v1/webhooks/stripe`,
  `POST /api/v1/webhooks/paypal`.
- `POST /api/v1/webhooks/paypal` is **signature-verified before anything is written or dispatched**
  (kanban t_5cf44e1b). The four PayPal signature headers (`paypal-transmission-id`,
  `paypal-transmission-time`, `paypal-transmission-sig`, `paypal-cert-url`) are required and the
  signature is checked against PayPal's `verify-webhook-signature` API, authenticated with the REST
  `client_id:client_secret` and verified against `PAYPAL_WEBHOOK_ID` (or the `webhook_secret` of the
  active `paypal` provider row — admin console -> Payment providers, no redeploy). Fail-closed
  replies, in order: `401 missing_paypal_signature_headers`, `503 paypal_not_configured` (no webhook
  id or no credential: PayPal is **not** called and nothing is written),
  `401 paypal_verification_api_error` / `401 paypal_verification_unreachable` (the verdict itself
  could not be obtained), `401 signature_verification_failed` (a real FAILURE verdict). Only a
  verified event reaches `payment_webhook_events` and fulfilment.
- Affiliate attribution is owned by FunnelSwift, not by this app: WorkflowSwift stores no affiliate
  records and exposes **no** `/api/v1/affiliates` endpoint (the auto-generated stub that answered
  500 was deleted — kanban t_01fa9bbc). A paid plan upgrade notifies
  `POST {FUNNELSWIFT_URL}/api/v1/internal/affiliate/upgrade-event` (key-authenticated) and the
  referral is credited there — that is the only conversion this app reports. The keyless
  `POST {FUNNELSWIFT_URL}/api/v1/webhooks/conversion` post was **deleted** (kanban t_f6eb8834): it
  sent no `X-Internal-Key` and no attribution, so the now key-gated receiver refused it `401` and
  the conversion was lost silently; re-adding it would only double-pay, because the upgrade event
  above already credits the same purchase.
- Per-account registries backed by real tables: `/api/v1/tag-groups` (Tags & Labels -> Tag Groups,
  `tag_groups`, migration 054) and `/api/v1/webhooks` (Communications -> Webhooks, `webhooks`,
  migration 055). The `webhooks` table is the tenant's own endpoint registry — it is not the
  inbound `stripe`/`paypal` receivers above, whose event log is `payment_webhook_events`.
- Email templates are **platform-wide, not per-account**: the only create/read/update/delete path is
  `/api/v1/admin/email-templates` (Admin -> Email Templates, super-admin only — the token must carry
  `perm_is_super_admin`), and `src/email.rs` resolves a template with no `aid` filter
  (`template_type = $1 AND (is_default = true OR is_default IS NULL)`). The tenant-scoped
  `/api/v1/email-templates` family and its Communications -> Email Templates panel were **deleted**
  (kanban t_00e7b709): every arm was dead — its INSERT omitted the NOT NULL
  `template_type`/`subject`, so it answered `500 Database error` for every authenticated caller and
  wrote no row; its reads decoded the NULL system `aid` as a UUID, so list answered
  `200 {"items":[],"count":0}` over a table with rows and get/put answered 500; and its DELETE
  removed a system-wide template for any authenticated caller. Do not re-add a second create path.
- Invoices: `/api/v1/invoices` and `/api/v1/invoices/{id}` read `invoices`; `amount` is
  `NUMERIC(10,2)` and is returned as a decimal **string** (`amount::text`), like `plan_tiers`
  prices — sqlx cannot decode NUMERIC into a JSON value.

## Rate limiting

Protected endpoints pass through `rate_limit` middleware keyed on the account. Exceeding it
returns `429` with a `Retry-After` header.

A second, `pre_auth_rate_limit` guard runs **before** any credential is verified, for requests
that present an API key (`workflowswift_...`): it exists so a flood of requests that merely look
like a key cannot drive the expensive Argon2 hash check, and its `429` arrives without the key
ever being looked up (kanban t_da8a579a). It is keyed on the client address the PROXY vetted —
nginx's `X-Real-IP` (`$remote_addr`: the real visitor behind Cloudflare, the true peer for a
caller that reaches the origin directly) — never on a header the caller can hand-set. A request
with no address header at all shares one `unknown` bucket, so omitting the header is not a way
around the limit.

## Tag → free account (admin-configurable)

FunnelSwift can create a free WorkflowSwift account when one of its leads is tagged with
WorkflowSwift. It posts to `POST /api/v1/internal/provision-free-account` with the shared internal
key; this app resolves the entry plan **in-app** and mints its own account for the lead's address
through the same signup core the public signup uses — the `accounts` row, its owner `users` row, an
`account_plans` row on the chosen free tier and that tier's first month of credits — then mails the
generated credentials. A second call for the same address answers `already_exists` and mints
nothing.

The switch is in the admin console under **Admin → Settings → Tag → free account**:

- **Enable auto-provisioning from tags** — `admin_settings.provision_from_tags_enabled`. Ships
  **ON** (code default — a fresh install has the door open), so a tagged lead gets an account
  immediately; turn it off here and the receiver answers `403` and creates nothing.
- **Entry plan** — `admin_settings.provision_entry_plan_slug`, default `free`. Only free tiers are
  listed; a paid plan is refused.

Both are read by the receiver and written through `GET|PUT /api/v1/admin/provisioning-settings`
(platform admins only).

## Operational notes

- The container runs with `network_mode: host` and publishes nothing — the API binds
  `127.0.0.1:8085` on the host, behind nginx/Cloudflare.
- The binary is **image-baked** (no bind mount): restarting the container re-runs the same
  binary. Deploy with the WorkflowSwift deploy script, which rebuilds the image,
  force-recreates the container and verifies sha256 parity against the repo build.
- `sqlx::migrate!` embeds migrations in the binary, so a new `migrations/*.sql` file only takes
  effect at the next deploy — read it before it can run.

## Template Library

The shared automation templates and the plan tier each one needs. Every account receives its own
editable copy of the templates its tier allows — on creation, and again on every plan change — so the
library is the thing you maintain and the copies are what customers edit.

- **Needs plan** — set the tier per template. Lowering a tier hands the template to the accounts that
  now qualify as soon as you save; raising it never removes a copy, because a copy may already hold a
  customer's own edits (it is marked as needing the bigger plan until the account moves up).
- **Accounts holding it / Edited copies** — how many accounts hold the template and how many changed
  theirs.
- **Add missing** — re-runs the same provisioning the signup and plan-change triggers run, for one
  account. Use it after repairing data by hand.
- A template whose tier names no plan tier is flagged on the row and is given to nobody.
