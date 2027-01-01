use axum::{
    routing::{delete, get, post, put},
    Router,
};

use crate::auth;
use crate::handlers;
use crate::AppState;

pub fn create_router(state: AppState) -> Router {
    // Body-read deadline (kanban t_e7cba83e): one value, read once, mounted on the routes that
    // read a request body. See `crate::rate_limit::body_read_deadline_middleware` for why the
    // bound is on the body's arrival and not on the handler.
    let body_read_deadline =
        crate::rate_limit::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs);

    // Public auth routes (no auth needed)
    //
    // The five password routes carry the load-shedding layer; the public avatar READ is merged in
    // BESIDE them, NOT under that layer (card t_39cea779). An `<img src>` must not consume a
    // password-auth permit, and the in-flight ceiling exists for Argon2/mail work the image route
    // never does.
    let auth_password_routes = Router::new()
        .route("/login", post(auth::login))
        .route("/register", post(auth::register))
        .route("/forgot-password", post(auth::forgot_password))
        .route("/reset-password", post(auth::reset_password))
        // The affiliate claim arm: a single-use setup token sets the owner's FIRST password. It
        // does Argon2 work, so it rides the same load-shedding layer as the reset door.
        .route("/set-password", post(auth::set_password))
        // Load shedding, not rate limiting: these five are the only routes a stranger can
        // reach that do Argon2 work (a 19 MiB hash) or send mail, and the Argon2 semaphore
        // bounds the *work* without bounding the *queue* — requests that miss a hashing permit
        // wait, each holding a task, a connection and a body buffer, with no cap on how many
        // (kanban t_92bafdf8). This admits at most AUTH_IN_FLIGHT_CAP concurrent requests into
        // the five and answers 429 immediately to anything above, so the queue can no longer
        // grow and legitimate traffic is never parked behind a flood. It is mounted here, on
        // the five public password routes only: the avatar READ below, /health, the webhooks
        // and every other public route are untouched.
        .layer(axum::middleware::from_fn_with_state(
            state.auth_in_flight.clone(),
            crate::rate_limit::password_auth_shed_middleware,
        ));

    let auth_public = Router::new()
        .merge(auth_password_routes)
        // The account picture, served to a bare `<img src>` that carries no token (card
        // t_39cea779). Anonymous by construction and narrow by design: it returns one user's
        // stored bytes keyed by an unguessable uuid, under the content type sniffed at upload
        // time, and 404s when there is no picture. The authenticated UPLOAD twin
        // (`POST /auth/avatar`) stays on `auth_protected` — see route_policy's tests.
        .route("/avatar/{user_id}", get(auth::get_avatar));

    // The SIGN-IN ADDRESS CHANGE's confirmation arm is anonymous by necessity: the customer opens
    // the link from their new mailbox in a browser that carries no session, and the token in the
    // link IS the credential. It is listed in route_policy::PUBLIC_ROUTES for the same reason. The
    // REQUEST arm (`POST /auth/email-change`) is authenticated and stays on `auth_protected`.
    let auth_public = auth_public.route("/email-change/confirm", post(auth::confirm_email_change));

    // Protected auth route
    let auth_protected = Router::new()
        .route("/me", get(auth::me))
        .route("/me/usage", get(auth::get_usage))
        // THE DOOR FOR A CUSTOMER WHOSE FIRST PASSWORD NEVER ARRIVED (kanban class 2026-10-27):
        // `register` mints the first password and mails it, and when that send fails the account is
        // otherwise unreachable — a reset code would fail through the same mailer. Authenticated by
        // the token `register` returned, and accepted ONLY while that token carries the
        // `pwd_minted` claim AND `users.password_undelivered` is still true (the one-shot latch).
        // It is NOT in route_policy::PUBLIC_ROUTES, so an anonymous caller is refused 401 at the
        // boundary before the handler is reached.
        .route("/initial-password", post(auth::set_initial_password))
        // The fleet contract's spelling (card t_39cea779). The original POST /change-password
        // was retired: no served surface called it — the console uses this PUT.
        .route("/password", put(auth::change_password))
        // "Sign out of every other device" (cron 2026-11-01). The machinery behind it already
        // existed — a password change bumps `users.sessions_valid_from` and the boundary refuses
        // every session minted before it — but no route and no console control could bump that
        // column on its own, so a customer whose old phone was still signed in had no way to end
        // that session without changing the password they knew. This route moves the line and
        // answers a fresh token for the device that pressed it. Private like its neighbours: the
        // account comes from the caller's own token, so there is no id in the path to spoof.
        .route("/logout-all", post(auth::logout_all))
        // The customer's own exit door (2026-11-13, migration 113). Private like its neighbours:
        // the account comes from the caller's own token, so there is no id in the path to spoof,
        // and the handler re-checks the password and the typed word CLOSE itself. Its twin gates
        // are in `login`, `forgot_password` and `reset_password`, which all refuse a closed account.
        .route("/close-account", post(auth::close_account))
        // The customer's own irreversible erasure (2026-11-24, migration 134). Private like its
        // neighbours: the account comes from the caller's own token, and the handler re-checks the
        // password, the typed word DELETE, and refuses a durable API key on this door too.
        .route("/erase-data", post(auth::erase_data))
        .route("/profile", put(auth::update_profile))
        // Ask to move the caller's OWN sign-in address. The row it writes is `email_changes`
        // (pending), never `users.email` — the address moves only when the NEW mailbox confirms.
        .route("/email-change", post(auth::request_email_change))
        // The picture UPLOAD: raw image bytes, private (card t_39cea779). The DELETE twin added with
        // the picture-removal gap acts on the caller's OWN row, so it stays authenticated for the
        // same reason — the session decides whose picture goes, and there is no path id to spoof.
        // The path is NOT in route_policy::PUBLIC_ROUTES (only the `/avatar/{user_id}` READ is), so
        // an anonymous DELETE is refused 401 by the boundary before this handler is reached.
        .route(
            "/avatar",
            post(auth::upload_avatar).delete(auth::delete_avatar),
        );

    // Resource sub-routers

    // The template LIBRARY's customer door (kanban t_e923a89b): the account's own editable copies,
    // and — one level up at `/template-library` — the whole library with the plan gate spoken
    // aloud. `{id}` is the COPY id, never the library id, so a caller can never edit a library row.
    let account_template_routes = Router::new()
        .route(
            "/",
            get(handlers::account_template_handler::list_account_templates),
        )
        .route(
            "/{id}",
            get(handlers::account_template_handler::get_account_template)
                .put(handlers::account_template_handler::update_account_template),
        )
        .route(
            "/{id}/reset",
            post(handlers::account_template_handler::reset_account_template),
        )
        .route(
            "/{id}/install",
            post(handlers::account_template_handler::install_account_template),
        );

    // Per-account Legal Library (fleet standard 2026-12-15): the account's own legal text, edited
    // once and resolved at runtime by every surface (workflow campaigns, email footers, the pop-up).
    let legal_library_routes = Router::new()
        .route("/", get(handlers::legal_library::list_legal_library))
        .route(
            "/{doc_key}",
            put(handlers::legal_library::set_legal_document),
        )
        .route(
            "/{doc_key}/resolved",
            get(handlers::legal_library::resolved_legal),
        );

    let template_routes = Router::new()
        .route(
            "/",
            get(handlers::template_handler::list_templates)
                .post(handlers::template_handler::create_template),
        )
        .route(
            "/{id}",
            get(handlers::template_handler::get_template)
                .put(handlers::template_handler::update_template)
                .delete(handlers::template_handler::delete_template),
        )
        .route(
            "/{id}/steps",
            get(handlers::template_handler::get_template_steps),
        )
        .route(
            "/{id}/install",
            post(handlers::template_handler::install_template_as_workflow),
        )
        .route(
            "/{id}/export",
            get(handlers::template_handler::export_template),
        )
        .route("/import", post(handlers::template_handler::import_template));

    let workflow_routes = Router::new()
        .route(
            "/",
            get(handlers::workflow_handler::list_workflows)
                .post(handlers::workflow_handler::create_workflow),
        )
        .route(
            "/{id}",
            get(handlers::workflow_handler::get_workflow)
                .put(handlers::workflow_handler::update_workflow)
                .delete(handlers::workflow_handler::delete_workflow),
        )
        .route(
            "/{id}/steps",
            get(handlers::workflow_handler::get_workflow_steps)
                .post(handlers::workflow_handler::create_workflow_step),
        )
        .route(
            "/{id}/steps/reorder",
            put(handlers::workflow_handler::reorder_workflow_steps),
        )
        .route(
            "/{id}/steps/{step_id}",
            put(handlers::workflow_handler::update_workflow_step)
                .delete(handlers::workflow_handler::delete_workflow_step),
        )
        .route("/{id}/run", post(handlers::workflow_handler::run_workflow))
        .route(
            "/validate-steps",
            post(handlers::workflow_handler::validate_workflow_steps),
        )
        // The shipped Swift Market Intel extension posts here (background.js /
        // popup.js) with {workflow_id, input_data, source, timestamp} — without
        // this route the request was swallowed by /{id} and answered 405.
        .route(
            "/trigger",
            post(handlers::n8n_proxy_handler::trigger_extension_workflow),
        );

    let instance_routes = Router::new()
        .route("/", get(handlers::instance_handler::list_instances))
        // The account's WHOLE run history as a CSV file. Static segment, so it is matched ahead of
        // `/{id}` (matchit 0.8) — the export is a read, never an instance id lookup.
        .route("/export", get(handlers::instance_handler::export_instances))
        .route(
            "/{id}",
            get(handlers::instance_handler::get_instance)
                .put(handlers::instance_handler::update_instance),
        )
        // NOTE: `/{id}/advance` used to be mounted here. Removed in t_afccb1a8 — see the retirement
        // note in instance_handler.rs for the measurement. Progress is owned by the engine: the
        // walk moves the step pointer, `/{id}/steps/{step_id}/decision` settles a waiting step, and
        // the background worker advances a due delay.
        // The run history of one instance (workflow_execution_logs), tenant-scoped.
        .route(
            "/{id}/logs",
            get(handlers::instance_handler::list_instance_logs),
        )
        // Approve/reject a waiting step (manual/approval gate, or fast-forward a
        // delay). Without this a gate was a dead end: the run stopped and nothing
        // could move it (kanban t_1ff4b916 item 2).
        .route(
            "/{id}/steps/{step_id}/decision",
            post(handlers::instance_handler::decide_instance_step),
        );
    // NOTE: `/{id}/callback` is NOT here. n8n calls it with X-Internal-Key and no
    // JWT, so it lives on the public router and authenticates itself — see
    // instance_handler::instance_callback (kanban t_a6a1b299 item 4).

    let tag_routes = Router::new()
        .route(
            "/",
            get(handlers::tag_handler::list_tags).post(handlers::tag_handler::create_tag),
        )
        .route(
            "/{id}",
            axum::routing::put(handlers::tag_handler::update_tag)
                .delete(handlers::tag_handler::delete_tag),
        )
        .route("/assign", post(handlers::tag_handler::assign_tag))
        .route("/unassign", post(handlers::tag_handler::unassign_tag));

    // Clients and dashboards had a read tool on the MCP door and no REST write path at all
    // (kanban t_bb4d4d33). Same credential, same tenant scoping, archive rather than delete.
    let client_routes = Router::new()
        .route(
            "/",
            get(handlers::agent_entities_handler::list_clients)
                .post(handlers::agent_entities_handler::create_client),
        )
        .route(
            "/{id}",
            get(handlers::agent_entities_handler::get_client)
                .put(handlers::agent_entities_handler::update_client)
                .delete(handlers::agent_entities_handler::delete_client),
        );

    let dashboard_entity_routes = Router::new()
        .route(
            "/",
            get(handlers::agent_entities_handler::list_dashboards)
                .post(handlers::agent_entities_handler::create_dashboard),
        )
        .route(
            "/{id}",
            get(handlers::agent_entities_handler::get_dashboard)
                .put(handlers::agent_entities_handler::update_dashboard)
                .delete(handlers::agent_entities_handler::delete_dashboard),
        );

    let plan_routes = Router::new()
        .route(
            "/",
            get(handlers::plan_handler::list_plans).post(handlers::plan_handler::create_plan),
        )
        .route(
            "/capabilities",
            get(handlers::plan_handler::get_plan_capabilities),
        );

    let credit_routes = Router::new()
        .route("/balance", get(handlers::credit_handler::credit_balance))
        .route(
            "/transactions",
            get(handlers::credit_handler::list_transactions),
        )
        .route(
            "/packages",
            get(handlers::credit_handler::list_credit_packages),
        )
        .route(
            "/rollover",
            post(handlers::credit_handler::rollover_credits),
        )
        .route("/deduct", post(handlers::credit_handler::deduct_credit));

    let automation_routes = Router::new()
        .route(
            "/",
            get(handlers::automation_handler::list_automations)
                .post(handlers::automation_handler::create_automation),
        )
        .route(
            "/{id}/run",
            post(handlers::automation_handler::run_automation),
        )
        // The run history of one automation (kanban t_1a57e128), newest first.
        .route(
            "/{id}/runs",
            get(handlers::automation_handler::list_automation_runs),
        );

    let account_routes = Router::new()
        .route(
            "/",
            get(handlers::account_handler::get_account)
                .put(handlers::account_handler::update_account),
        )
        .route(
            "/hexomatic-key",
            get(handlers::account_handler::get_hexomatic_key)
                .put(handlers::account_handler::set_hexomatic_key),
        )
        .route(
            "/industry",
            get(handlers::industry_handler::get_account_industry)
                .put(handlers::industry_handler::set_account_industry),
        )
        .route(
            "/industry/{slug}",
            delete(handlers::industry_handler::remove_account_industry),
        );

    // Onboarding questionnaire (kanban t_dbdeab02): the customer wizard reads the
    // published form, answers its questions and reads its own status. Tenant-scoped —
    // every handler keys off `claims.aid`.
    let onboarding_routes = Router::new()
        .route("/form", get(handlers::onboarding_handler::get_form))
        .route(
            "/answers",
            get(handlers::onboarding_handler::get_answers)
                .post(handlers::onboarding_handler::submit_answers),
        )
        .route(
            "/status",
            get(handlers::onboarding_handler::onboarding_status),
        );

    let user_routes = Router::new()
        .route("/", get(handlers::user_handler::list_users))
        .route("/invite", post(handlers::user_handler::invite_user))
        .route("/team", get(handlers::user_handler::list_team_members))
        .route("/{id}", delete(handlers::user_handler::remove_user))
        .route(
            "/{id}/permissions",
            put(handlers::user_handler::update_user_permissions),
        )
        .route("/{id}/role", put(handlers::user_handler::set_user_role));

    // ── Workspace routes ──
    // The FLEET workspace model (kanban t_473a6895, ported from CoreSwift/ADASwift): a real
    // `workspaces` table with exactly one default per account, five routes (list, create, rename,
    // set default, delete), plan ceiling when a plan states one, and "keep at least one" refused
    // with its own sentence. It REPLACES the legacy three handlers that read `portfolio_companies`
    // as if it were a workspace list — this app's actual workspaces now live in their own table,
    // and Portfolio Companies keeps its own admin panel and its own routes.
    let workspace_routes = crate::workspaces::router(state.clone());

    // Customer feedback (kanban B209, t_2b4e36f9): POST captures idea/bug/complaint from any
    // signed-in user, GET is the platform-operator-only queue. Nested beside workspaces so the
    // path is /api/v1/feedback.
    let feedback_routes = crate::feedback::router(state.clone());

    // The private inbox (multi-address mail on the customer's own domain): domains, mailboxes,
    // messages, folders, labels, signature and send, plus the mail client's own host. Each
    // sub-router carries the app's auth middleware itself, exactly as the ported code expects.
    let private_email_routes = crate::private_email::router(state.clone());
    // NOTE (kanban t_f42d6527): five `/{id}/…` registrations used to sit here — GET `/{id}/agents`,
    // GET `/{id}/tickets`, PATCH `/{id}/tickets/{ticket_id}/status`, GET+POST `/{id}/provider-keys`
    // and DELETE `/{id}/provider-keys/{provider}`. They are DELETED, per route:
    //   * no served surface called any of them (`grep -rn` over www-app/, www-admin/ and the
    //     marketing www/ root = 0 hits, and each repo copy is byte-identical to the served one),
    //   * their `{id}` path segment was never read by any handler (all of them take
    //     `?workspace_id=`), so they never did what their path claimed,
    //   * each duplicated a live route: GET /api/v1/agents is the SAME handler (agent_routes below),
    //     GET/POST/DELETE /api/v1/provider-keys is the richer implementation all three served
    //     surfaces use, and GET /api/v1/tickets serves support tickets from `tickets` — the deleted
    //     one read `agent_tickets`, which no code in this app ever INSERTs.
    // The correct way to ask for one workspace's agents is GET /api/v1/agents?workspace_id={id}.

    let agent_routes = Router::new()
        .route(
            "/",
            get(handlers::agent_handler::list_agents).post(handlers::agent_handler::create_agent),
        )
        .route("/{id}", delete(handlers::agent_handler::delete_agent));

    // The per-tenant customer-agent tier (ARCHITECTURE 4.21, kanban t_278dcf7d). Read-only shipped
    // skills, a tenant-scoped memory store, and a run that makes exactly ONE outbound call — the
    // tenant's OWN BYOK provider. No route, queue, MCP tool or key here reaches our platform bots.
    let customer_agent_routes = Router::new()
        .route("/skills", get(crate::customer_agent::list_skills))
        .route(
            "/agents",
            get(crate::customer_agent::list_agents).post(crate::customer_agent::create_agent),
        )
        .route(
            "/memory",
            get(crate::customer_agent::list_memories).post(crate::customer_agent::remember),
        )
        .route("/memory/{id}", delete(crate::customer_agent::forget))
        .route("/claim", post(crate::customer_agent::claim))
        .route("/release", post(crate::customer_agent::release))
        .route("/work", post(crate::customer_agent::enqueue))
        .route("/run", post(crate::customer_agent::run));

    let dashboard_routes = Router::new()
        .route(
            "/workspace",
            get(handlers::paperclip_handler::workspace_dashboard),
        )
        .route(
            "/timeline",
            get(handlers::paperclip_handler::activity_timeline),
        )
        .route("/stats", get(handlers::dashboard_handler::dashboard_stats))
        // `/activity` (GET, audit_logs) and `/data` (POST, push_dashboard_data) were deleted by
        // kanban t_3a8ccd2a: `audit_logs` is written by nothing in this app (0 rows, 0 INSERTs) so
        // `/activity` could only ever answer [], and `/data` had no reachable caller at all.
        // See /opt/swift/audits/t_3a8ccd2a/REPORT.md.
        .route(
            "/widgets",
            get(handlers::industry_handler::get_dashboard_widgets),
        )
        .route(
            "/push-widget-data",
            post(handlers::industry_handler::push_widget_data),
        )
        // Dashboard Tabs (Brand Monitor, Competitor Watch, Prospecting)
        .route(
            "/tabs",
            get(handlers::dashboard_tabs_handler::get_dashboard_tabs),
        )
        .route(
            "/brand-monitor",
            get(handlers::dashboard_tabs_handler::list_brand_monitors)
                .post(handlers::dashboard_tabs_handler::create_brand_monitor),
        )
        .route(
            "/brand-monitor/{id}",
            delete(handlers::dashboard_tabs_handler::delete_brand_monitor),
        )
        .route(
            "/brand-monitor/{id}/results",
            get(handlers::dashboard_tabs_handler::get_brand_monitor_results),
        )
        .route(
            "/competitor-watch",
            get(handlers::dashboard_tabs_handler::list_competitor_watches)
                .post(handlers::dashboard_tabs_handler::create_competitor_watch),
        )
        .route(
            "/competitor-watch/{id}",
            delete(handlers::dashboard_tabs_handler::delete_competitor_watch),
        )
        .route(
            "/competitor-watch/{id}/changes",
            get(handlers::dashboard_tabs_handler::get_competitor_changes),
        )
        .route(
            "/prospecting",
            get(handlers::dashboard_tabs_handler::list_prospectings)
                .post(handlers::dashboard_tabs_handler::create_prospecting),
        )
        .route(
            "/prospecting/{id}",
            delete(handlers::dashboard_tabs_handler::delete_prospecting),
        )
        .route(
            "/prospecting/{id}/results",
            get(handlers::dashboard_tabs_handler::get_prospecting_results),
        );

    let api_key_routes = Router::new()
        .route(
            "/",
            get(handlers::api_key_handler::list_api_keys)
                .post(handlers::api_key_handler::create_api_key),
        )
        .route(
            "/{id}",
            put(handlers::api_key_handler::update_api_key)
                .delete(handlers::api_key_handler::delete_api_key),
        )
        // The PROGRAMMATIC credential (`api_keys`, the row a Bearer call authenticates with) became
        // retrievable and rotatable (kanban t_6c39f2b6): view it again behind the account password
        // (audited) or rotate it atomically.
        .route(
            "/{id}/reveal",
            post(handlers::api_key_handler::reveal_api_key),
        )
        .route(
            "/{id}/regenerate",
            post(handlers::api_key_handler::regenerate_api_key),
        );

    let portfolio_routes = Router::new()
        .route(
            "/",
            get(handlers::portfolio_handler::list_portfolio_companies)
                .post(handlers::portfolio_handler::create_portfolio_company),
        )
        .route(
            "/{id}",
            get(handlers::portfolio_handler::get_portfolio_company)
                .put(handlers::portfolio_handler::update_portfolio_company)
                .delete(handlers::portfolio_handler::delete_portfolio_company),
        );

    let integration_routes = Router::new()
        .route(
            "/",
            get(handlers::integration_target_handler::list_integration_targets)
                .post(handlers::integration_target_handler::create_integration_target),
        )
        .route(
            "/{id}",
            put(handlers::integration_target_handler::update_integration_target)
                .delete(handlers::integration_target_handler::delete_integration_target),
        );

    let dispatch_routes = Router::new().route(
        "/",
        post(handlers::integration_dispatch_handler::dispatch_integration),
    );

    let invoice_routes = Router::new()
        .route("/", get(handlers::invoice_handler::list_invoices))
        .route("/{id}", get(handlers::invoice_handler::get_invoice));

    // Protected routes with auth middleware

    let leads_routes = Router::new()
        .route(
            "/",
            get(handlers::leads_handler::list).post(handlers::leads_handler::create),
        )
        .route(
            "/{id}",
            get(handlers::leads_handler::get)
                .put(handlers::leads_handler::update)
                .delete(handlers::leads_handler::delete),
        );

    let tag_groups_routes = Router::new()
        .route(
            "/",
            get(handlers::tag_groups_handler::list).post(handlers::tag_groups_handler::create),
        )
        .route(
            "/{id}",
            get(handlers::tag_groups_handler::get)
                .put(handlers::tag_groups_handler::update)
                .delete(handlers::tag_groups_handler::delete),
        );

    let tickets_routes = Router::new()
        .route(
            "/",
            get(handlers::tickets_handler::list).post(handlers::tickets_handler::create),
        )
        .route(
            "/{id}",
            get(handlers::tickets_handler::get)
                .put(handlers::tickets_handler::update)
                .delete(handlers::tickets_handler::delete),
        );

    // REMOVED (kanban t_00e7b709): the `/api/v1/email-templates` family
    // (`handlers::email_templates_handler`) had no working arm. Its INSERT omitted the NOT NULL
    // `template_type`/`subject`, so every authenticated caller got `500 Database error` and no row
    // (rehearsed rolled back on the live DB: `23502`). Its reads decoded `aid` as Uuid while
    // migration 070 made the system scope `aid IS NULL`, so list answered `200 {"items":[]}` over a
    // table with rows and get/put answered 500; its DELETE was unguarded and removed a system-wide
    // template for ANY authenticated user. `src/email.rs` resolves templates globally
    // (`template_type = $1 AND (is_default = true OR is_default IS NULL)`), so there is no
    // per-account email-template feature to serve — the one create path is the super-admin-gated
    // `/api/v1/admin/email-templates` family in `handlers::admin_settings_handler`, which is what
    // the served admin guide documents (the console's Communications -> Email Templates panel that
    // called this family was removed in the same change).

    let webhooks_routes = Router::new()
        .route(
            "/",
            get(handlers::webhooks_handler::list).post(handlers::webhooks_handler::create),
        )
        .route(
            "/{id}",
            get(handlers::webhooks_handler::get)
                .put(handlers::webhooks_handler::update)
                .delete(handlers::webhooks_handler::delete),
        );

    let surfaces_routes = Router::new()
        .route(
            "/",
            get(handlers::surfaces_handler::list).post(handlers::surfaces_handler::create),
        )
        .route(
            "/{id}",
            get(handlers::surfaces_handler::get)
                .put(handlers::surfaces_handler::update)
                .delete(handlers::surfaces_handler::delete),
        );

    let brand_monitor_routes = Router::new()
        .route(
            "/",
            get(handlers::brand_monitor_handler::list_brand_monitors)
                .post(handlers::brand_monitor_handler::create_brand_monitor),
        )
        .route(
            "/{id}",
            delete(handlers::brand_monitor_handler::delete_brand_monitor),
        )
        .route(
            "/search",
            post(handlers::brand_monitor_handler::search_brand_mentions),
        );

    let competitor_routes = Router::new()
        .route(
            "/",
            get(handlers::competitor_watch_handler::list_competitors)
                .post(handlers::competitor_watch_handler::create_competitor),
        )
        .route(
            "/{id}",
            put(handlers::competitor_watch_handler::update_competitor)
                .delete(handlers::competitor_watch_handler::delete_competitor),
        )
        .route(
            "/{id}/check",
            post(handlers::competitor_watch_handler::check_competitor),
        )
        // What the checks have found over time (migration 102). Without this the console could only
        // ever show the LATEST snapshot pair, because the check overwrites it.
        .route(
            "/{id}/changes",
            get(handlers::competitor_watch_handler::list_competitor_changes),
        );

    let prospecting_routes = Router::new()
        .route(
            "/search",
            post(handlers::prospecting_handler::search_businesses),
        )
        .route(
            "/enrich",
            post(handlers::prospecting_handler::enrich_business),
        );

    // The five data feeds `industry_data_sources` seeds for every industry. Until this router
    // existed all five answered 404 while the console listed 115 active sources pointing at them
    // (measured live 2026-11-06). Each reads a store this app already keeps, scoped by the token's
    // own account — there is no account id in the path.
    let satellite_routes = Router::new()
        .route(
            "/market-research",
            get(handlers::satellite_handler::market_research),
        )
        .route("/news", get(handlers::satellite_handler::news))
        .route(
            "/competitors",
            get(handlers::satellite_handler::competitors),
        )
        .route("/leads", get(handlers::satellite_handler::leads))
        .route("/trends", get(handlers::satellite_handler::trends));

    let bridge_routes = Router::new()
        .route("/ingest", post(handlers::bridge_handler::ingest_data))
        .route("/commands", get(handlers::bridge_handler::get_commands))
        .route(
            "/commands/ack",
            post(handlers::bridge_handler::acknowledge_command),
        )
        .route("/status", get(handlers::bridge_handler::bridge_status))
        .route(
            "/research",
            get(handlers::research_handler::list_research_items)
                .post(handlers::research_handler::push_research),
        )
        .route(
            "/events",
            get(handlers::research_handler::stream_research_events),
        )
        .route("/collect", post(handlers::research_handler::collect_now));

    let n8n_routes = Router::new()
        .route(
            "/trigger",
            post(handlers::n8n_proxy_handler::trigger_n8n_workflow),
        )
        .route(
            "/health",
            get(handlers::n8n_proxy_handler::check_n8n_health),
        )
        // The mirrored AI Action step's callback (kanban t_9f556c5c). Bearer-authenticated, like
        // every other step callback the mirror emits: the account is the caller's, so a graph
        // holder cannot run a step against another tenant's provider key.
        .route(
            "/ai-action",
            post(handlers::instance_handler::n8n_ai_action),
        );

    let provider_keys_routes = Router::new()
        .route(
            "/",
            get(handlers::provider_keys_handler::list_provider_keys)
                .post(handlers::provider_keys_handler::upsert_provider_key),
        )
        .route(
            "/{provider}",
            delete(handlers::provider_keys_handler::delete_provider_key),
        )
        .route(
            "/{provider}/test",
            post(handlers::coreswift_integration_handler::test_provider_key),
        );

    let integration_center_routes = Router::new()
        .route(
            "/",
            get(handlers::integration_center_handler::get_destinations),
        )
        .route(
            "/values",
            get(handlers::integration_center_handler::get_destination_values),
        );

    // The `user_integrations` CRUD family that used to be built here — GET/POST "/", GET "/native",
    // POST "/native/{provider}", DELETE "/{provider}" and POST "/health-check" — is RETIRED (kanban
    // t_cb839034). It wrote a BYOK store that no delivery path in this crate read (0 rows live;
    // `forward_dispatch`, `src/ai_llm.rs` and `src/execution.rs` all read `provider_keys`, which the
    // admin console's Provider Keys panel writes), and its only console reader was a dead panel
    // whose Test/Remove buttons were bound to nothing. The table goes with it
    // (migrations/076_retire_user_integrations.sql). What stays is the canonical CoreSwift spoke and
    // the step-provider resolver below.
    let user_integration_routes = Router::new()
        // ── Canonical CoreSwift spoke (fleet standard paths) ──
        .route(
            "/coreswift/status",
            get(handlers::coreswift_integration_handler::coreswift_status),
        )
        .route(
            "/coreswift/lists",
            get(handlers::coreswift_integration_handler::coreswift_lists),
        )
        .route(
            "/coreswift/push",
            post(handlers::coreswift_integration_handler::coreswift_push),
        )
        .route(
            "/coreswift/sync",
            put(handlers::coreswift_integration_handler::coreswift_sync_put),
        )
        .route(
            "/coreswift/fields",
            get(handlers::coreswift_integration_handler::coreswift_fields),
        )
        .route(
            "/coreswift/whoami",
            get(handlers::coreswift_integration_handler::coreswift_whoami),
        )
        .route(
            "/resolve",
            get(handlers::user_integration_handler::resolve_step_provider),
        );

    let rendition_routes = Router::new()
        .route(
            "/",
            get(handlers::rendition_handler::list_renditions)
                .post(handlers::rendition_handler::create_rendition),
        )
        .route(
            "/{id}",
            get(handlers::rendition_handler::get_rendition)
                .put(handlers::rendition_handler::update_rendition)
                .delete(handlers::rendition_handler::delete_rendition),
        )
        .route(
            "/summary",
            get(handlers::rendition_handler::rendition_summary),
        )
        .route(
            "/purge-expired",
            post(handlers::rendition_handler::purge_expired_renditions),
        )
        .route(
            "/stitch",
            post(handlers::rendition_handler::create_stitch_group),
        )
        .route(
            "/workflow/{workflow_id}",
            get(handlers::rendition_handler::list_workflow_renditions),
        );

    let provider_category_routes = Router::new()
        .route(
            "/",
            get(handlers::rendition_handler::list_provider_categories),
        )
        .route(
            "/{category}",
            get(handlers::rendition_handler::get_category_providers),
        );

    let step_type_category_routes = Router::new().route(
        "/{category}",
        get(handlers::rendition_handler::get_step_types_for_category),
    );

    let user_key_routes = Router::new()
        .route(
            "/",
            get(handlers::integration_center_handler::list_user_keys),
        )
        .route(
            "/generate",
            post(handlers::integration_center_handler::generate_user_key),
        )
        .route(
            "/{id}",
            delete(handlers::integration_center_handler::revoke_user_key),
        )
        // View the SAME key again (re-auth + audit) and rotate it atomically (kanban t_7863696b).
        .route(
            "/{id}/reveal",
            post(handlers::integration_center_handler::reveal_user_key),
        )
        .route(
            "/{id}/regenerate",
            post(handlers::integration_center_handler::regenerate_user_key),
        );

    // ── Notify (kanban t_d3ff37ef) ──
    // What a Notify step may be set up with: the channels this install can REALLY deliver on, and
    // the account's own people it may reach. Both JWT-scoped to the caller's account.
    let notify_routes = Router::new()
        .route("/channels", get(handlers::notify_handler::notify_channels))
        .route(
            "/recipients",
            get(handlers::notify_handler::notify_recipients),
        )
        // ConsentLayer sender checks (kanban t_279c1e69): the newest answers the shared consent
        // service gave this account's Notify sends — the same rows the Instances screen shows.
        .route("/consent-checks", get(crate::consent_check::list_checks));

    // ── Admin routes (protected by admin middleware) ──
    let admin_routes = Router::new()
        // Credit packs the OPERATOR sells (cron run 2026-11-20). The customer console already
        // lists these packs and files a `credit_pack_request` ticket to obtain one, but the only
        // writers of `credit_packages` were the seed migration and hand-run SQL — re-pricing a
        // pack meant editing production tables. Nested under `/api/v1/admin`, so a workspace token
        // is refused like every other admin route; DELETE retires a pack instead of removing the
        // row a request ticket still references.
        .route(
            "/credit-packages",
            get(handlers::credit_handler::admin_list_credit_packages)
                .post(handlers::credit_handler::admin_create_credit_package),
        )
        .route(
            "/credit-packages/{id}",
            put(handlers::credit_handler::admin_update_credit_package)
                .delete(handlers::credit_handler::admin_deactivate_credit_package),
        )
        // The operator's invoice ledger (2026-11-23). `invoices` and the customer's read door have
        // existed since migration 010, but nothing could RAISE a row, so a workspace that asked to
        // buy could not be billed at all while card payments are off. ADASwift (migration 036) and
        // FunnelSwift (migration 140) already carry this rail; this is the WorkflowSwift side.
        // Nested under `/api/v1/admin`, so a workspace token is refused like every other admin
        // route, and each handler states the predicate itself.
        .route(
            "/invoices",
            get(handlers::invoice_handler::admin_list_invoices)
                .post(handlers::invoice_handler::admin_create_invoice),
        )
        .route(
            "/invoices/{id}",
            put(handlers::invoice_handler::admin_update_invoice),
        )
        // Usage dashboard
        .route(
            "/usage",
            get(handlers::admin_settings_handler::admin_usage_dashboard),
        )
        // Settings
        .route(
            "/settings",
            get(handlers::admin_settings_handler::list_settings),
        )
        .route(
            "/settings/email/test",
            post(handlers::admin_settings_handler::test_email_settings),
        )
        // The send HISTORY behind the one-line `last_send_*` status on the Email Provider panel
        // (migration 091, 2026-10-18): a refused credentials mail used to be erased by the next
        // successful send. Platform-admin only, same gate as the settings it explains.
        .route(
            "/email-log",
            get(handlers::admin_settings_handler::email_log),
        )
        // The operator's remedy beside that history (2026-10-31): a customer who never received
        // their credentials mail has NO working self-serve path — the "forgot password" mail fails
        // the same way, because no mail from this app reaches them. This mints a fresh reset link
        // for the address on the log row and sends it through the same sender the public flow uses.
        // Parity with FunnelSwift / ADASwift / IncentiveSwift / MissedCall Respondr.
        .route(
            "/email-log/send-reset",
            post(handlers::admin_settings_handler::admin_send_reset),
        )
        // The SMS provider's own proof-of-configuration (kanban t_d3ff37ef), the sibling of the
        // email test above.
        .route(
            "/settings/sms/test",
            post(handlers::admin_settings_handler::test_sms_settings),
        )
        .route(
            "/settings/{key}",
            get(handlers::admin_settings_handler::get_setting)
                .put(handlers::admin_settings_handler::update_setting),
        )
        // HOW A CUSTOMER PAYS YOU (2026-11-16, fleet parity with FunnelSwift/IncentiveSwift/ADASwift).
        // `payment_providers` holds ZERO rows on this installation, so a plan REQUEST is the buying
        // path — and until this route nothing in the product told a customer where to send the
        // money. The operator's own words, stored platform-wide in `admin_settings` key `billing`;
        // read back by `GET /api/v1/checkout/status` (the plan screen) and by the plan-request
        // receipt mail. Nested under `/api/v1/admin`, so a workspace token is refused like every
        // other admin route.
        .route(
            "/billing-settings",
            get(handlers::billing_settings_handler::get_billing_settings)
                .put(handlers::billing_settings_handler::update_billing_settings),
        )
        // Tag → free account: the master toggle + the in-app free-plan picker (design §3.3,
        // kanban t_ede5f6ed). Two keys of `admin_settings`
        // (`provision_from_tags_enabled`, `provision_entry_plan_slug`) that the receiver reads;
        // this is the console surface David turns the feature on from.
        .route(
            "/provisioning-settings",
            get(handlers::provision_handler::get_provisioning_settings)
                .put(handlers::provision_handler::update_provisioning_settings),
        )
        // Retention policy
        .route(
            "/retention",
            get(handlers::admin_settings_handler::get_retention_policy)
                .put(handlers::admin_settings_handler::update_retention_policy),
        )
        // Feature definitions
        .route(
            "/feature-definitions",
            get(handlers::admin_settings_handler::list_feature_definitions),
        )
        // The OPERATOR's cross-tenant support queue (2026-10-19). The customer's own /tickets is
        // tenant-scoped (`WHERE aid = $1`), so the plan request a customer files from their Plan &
        // Billing screen landed in that workspace and was invisible to the operator unless he
        // impersonated it (measured live: 201 filed, super-admin list 200 without it, this path
        // 404). Read = every workspace newest-first with the workspace name; write = status only.
        .route("/tickets", get(handlers::tickets_handler::list_all))
        .route(
            "/tickets/{id}",
            put(handlers::tickets_handler::admin_update_status),
        )
        // Plan management (full admin CRUD)
        .route(
            "/plans",
            get(handlers::admin_settings_handler::admin_list_plans)
                .post(handlers::admin_settings_handler::admin_create_plan),
        )
        .route(
            "/plans/{id}",
            put(handlers::admin_settings_handler::admin_update_plan_full)
                .delete(handlers::admin_settings_handler::admin_delete_plan),
        )
        // Re-open every plan's stored payment page NOW (2026-11-13). A link is proven once, at
        // save time, and never looked at again — a retired provider slug leaves a plan reading
        // sellable while its Upgrade press lands on a 404. Reports only, writes nothing.
        .route(
            "/plans/payment-pages/check",
            post(handlers::admin_settings_handler::check_plan_payment_pages),
        )
        // Account management
        .route(
            "/accounts",
            get(handlers::admin_settings_handler::admin_list_accounts),
        )
        // The BULK arm of the wipe below (kanban t_265ce9f9). Registered as its own literal route,
        // so `/accounts/bulk-delete` can never be read as `/accounts/{id}`.
        .route(
            "/accounts/bulk-delete",
            post(handlers::admin_settings_handler::admin_bulk_delete_accounts),
        )
        .route(
            "/accounts/{id}",
            delete(handlers::admin_settings_handler::admin_delete_account),
        )
        .route(
            "/accounts/create",
            post(handlers::admin_settings_handler::admin_create_account),
        )
        // The operator's remedy for "I never got the email and I can't sign in" (2026-11-05).
        // `users.password_undelivered` marks that state and `/accounts` publishes it on the row
        // (`owner_credentials_undelivered`); this mints a new password, mails it and clears the
        // latch. POST, not PUT: the call mints a NEW credential, so a retry is a new password
        // rather than an idempotent write.
        .route(
            "/accounts/{id}/resend-credentials",
            post(handlers::admin_settings_handler::admin_resend_credentials),
        )
        // The repair door for a workspace that has NO login at all (2026-11-14). `resend-credentials`
        // above needs an owner row to act on, and the Users screen needs a row to show, so a
        // workspace that was never given a `users` row had no repair anywhere in the console — the
        // operator's only move was a psql session. This mints that first owner (role `user`, the
        // same shape every signup door mints), its keys in the same transaction, and mails the
        // credentials. POST for the same reason as the route above: the call mints a NEW credential.
        .route(
            "/accounts/{id}/owner",
            post(handlers::admin_settings_handler::admin_create_account_owner),
        )
        .route(
            "/accounts/{id}/retention",
            put(handlers::admin_settings_handler::admin_set_account_retention),
        )
        // The operator's CREDIT ADJUSTMENT (2026-11-09). A `credit_pack_request` ticket is resolved
        // by granting its pack (`tickets_handler::admin_update_status`), but nothing could CORRECT a
        // balance — a refund, a goodwill top-up, or reversing a grant made to the wrong workspace —
        // while the customer's own `/credits/deduct` is tenant-scoped and can only spend. This
        // writes the same `credit_transactions` row every other movement writes, so the balance the
        // run gate enforces and the history the customer reads stay one ledger.
        .route(
            "/accounts/{id}/credits",
            post(handlers::admin_settings_handler::admin_adjust_credits),
        )
        // Entitlement: moving an account onto a plan. The only supported path — there is no
        // self-serve checkout (`billing.enabled = false`), and without this an account stuck on
        // a tier that denies `api_access` could never be moved off it.
        .route(
            "/accounts/{id}/plan",
            put(handlers::admin_settings_handler::admin_assign_plan),
        )
        // The operator's SUSPENSION switch (kanban t_7f53bd68). `accounts.is_active` was written by
        // signup and read by nothing, so the console's Active/Inactive badge described a flag no
        // credential path consulted; both credential paths enforce it now, and this is the only
        // writer. PUT because it sets a state (idempotent either direction), not because it mints
        // anything.
        .route(
            "/accounts/{id}/active",
            put(handlers::admin_settings_handler::admin_set_account_active),
        )
        // ── The template LIBRARY (kanban t_e923a89b, David 2026-12-08) ──────────────────────
        // Which PLAN TIER each library template needs, and how many accounts hold a copy of it.
        // Template rows are records (migration 144), so changing a tier here is a data change and
        // needs no deploy. PUT sets a state (idempotent), and the handler re-provisions every
        // account in the same call, so lowering a tier hands the template to the accounts that now
        // qualify without waiting for their next plan change.
        .route(
            "/template-library",
            get(handlers::account_template_handler::admin_list_template_library),
        )
        .route(
            "/template-library/{id}",
            put(handlers::account_template_handler::admin_set_template_tier),
        )
        // The repair door: give ONE account whatever its current plan allows and it does not hold.
        // Same function the signup and plan-change triggers call, so the operator's click and the
        // automatic path can never disagree.
        .route(
            "/accounts/{aid}/template-library/provision",
            post(handlers::account_template_handler::admin_provision_account_templates),
        )
        // Email templates (admin-only CRUD)
        .route(
            "/email-templates",
            get(handlers::admin_settings_handler::admin_list_email_templates)
                .post(handlers::admin_settings_handler::admin_create_email_template),
        )
        // Which types exist, what each one fills, and whether it is editable — the console's
        // merge-field guide. Static segment, so it wins over `/email-templates/{id}`.
        .route(
            "/email-templates/types",
            get(handlers::admin_settings_handler::admin_email_template_types),
        )
        .route(
            "/email-templates/{id}",
            put(handlers::admin_settings_handler::admin_update_email_template)
                .delete(handlers::admin_settings_handler::admin_delete_email_template),
        )
        // Industry Source Management
        .route(
            "/industry-sources",
            get(handlers::industry_sources_handler::list_industry_sources)
                .post(handlers::industry_sources_handler::upsert_industry_source),
        )
        .route(
            "/industry-sources/seed",
            post(handlers::industry_sources_handler::seed_industry_sources),
        )
        .route(
            "/industry-sources/{id}",
            delete(handlers::industry_sources_handler::delete_industry_source),
        )
        .route(
            "/site",
            get(handlers::site_handler::get_site).put(handlers::site_handler::update_site),
        )
        // Onboarding questionnaire administration (kanban t_dbdeab02). The form and its
        // questions are DATA, edited here + in the admin console + the MCP door; publishing
        // is explicit and an account keeps the version it answered.
        .route(
            "/onboarding",
            get(handlers::onboarding_handler::admin_get_form),
        )
        .route(
            "/onboarding/questions",
            post(handlers::onboarding_handler::admin_create_question),
        )
        .route(
            "/onboarding/questions/{id}",
            put(handlers::onboarding_handler::admin_update_question)
                .delete(handlers::onboarding_handler::admin_delete_question),
        )
        .route(
            "/onboarding/reorder",
            post(handlers::onboarding_handler::admin_reorder_questions),
        )
        .route(
            "/onboarding/publish",
            post(handlers::onboarding_handler::admin_publish_form),
        )
        .route(
            "/onboarding/answers",
            get(handlers::onboarding_handler::admin_get_answers),
        );

    let protected_routes = Router::new()
        .nest("/auth", auth_protected)
        // The fleet-standard usage read (2026-11-18). `GET /api/v1/me/usage` is the path the
        // other four apps serve and the path the fleet's own tools document (see the
        // phantom-relation / plan-gating skills), but here the handler was reachable ONLY as
        // `GET /api/v1/auth/me/usage` — so a consumer pointed at the standard path got a bare
        // 404 on this app alone. Same handler, same auth: an anonymous caller is still refused
        // 401 at the boundary, and `/auth/me/usage` stays in place for this app's console.
        .route("/me/usage", get(auth::get_usage))
        // The template LIBRARY's read door: everything this account's plan allows, plus the locked
        // entries WITH the sentence that says what plan they need (kanban t_e923a89b).
        .route(
            "/template-library",
            get(handlers::account_template_handler::list_template_library),
        )
        // The door that SPEAKS the plan gate: a template this account's plan includes is taken into
        // the account here; one a bigger plan includes is refused 402 with the sentence naming it.
        .route(
            "/template-library/{id}/claim",
            post(handlers::account_template_handler::claim_library_template),
        )
        .nest("/accounts", account_routes)
        .nest("/onboarding", onboarding_routes)
        .nest("/users", user_routes)
        .nest("/notify", notify_routes)
        .nest("/templates", template_routes)
        .nest("/account-templates", account_template_routes)
        .nest("/legal-library", legal_library_routes)
        .nest("/workflows", workflow_routes)
        .nest("/instances", instance_routes)
        .nest("/tags", tag_routes)
        .nest("/clients", client_routes)
        .nest("/dashboards", dashboard_entity_routes)
        .nest("/plans", plan_routes)
        .nest("/credits", credit_routes)
        .nest("/workspaces", workspace_routes)
        .nest("/feedback", feedback_routes)
        .nest("/private-email", private_email_routes)
        .nest("/agents", agent_routes)
        .nest("/agent", customer_agent_routes)
        .nest("/automations", automation_routes)
        .nest("/dashboard", dashboard_routes)
        .nest("/api-keys", api_key_routes)
        .nest("/portfolio-companies", portfolio_routes)
        .nest("/integration-targets", integration_routes)
        .nest("/integration-dispatch", dispatch_routes)
        // REMOVED (kanban t_fa169e94): `.nest("/step-integrations", step_integration_routes)` and
        // `.nest("/available-integrations", available_integration_routes)` are gone with
        // `handlers::step_integration_handler`. A step dispatches through its own
        // `workflow_steps.integration_target_id` column — read by src/execution.rs and by
        // POST /integration-dispatch above — which is the mechanism that carries the app's real
        // dispatch config. See migrations/067_drop_orphaned_step_integrations.sql.
        .nest("/invoices", invoice_routes)
        .nest("/leads", leads_routes)
        .nest("/tag-groups", tag_groups_routes)
        .nest("/tickets", tickets_routes)
        .nest("/webhooks", webhooks_routes)
        .nest("/surfaces", surfaces_routes)
        .nest("/brand-monitors", brand_monitor_routes)
        .nest("/competitors", competitor_routes)
        .nest("/prospecting", prospecting_routes)
        .nest("/satellite", satellite_routes)
        .nest("/bridge", bridge_routes)
        .nest("/n8n", n8n_routes)
        .nest("/provider-keys", provider_keys_routes)
        // Three selectable payment-processor slots (kanban t_4bdff519). Nested here, beside
        // `/provider-keys`, so it inherits the app's auth + per-account rate limit + body-read
        // deadline; the sub-router adds no layer of its own.
        .nest(
            "/payment-processors",
            crate::payment_processors::router(state.clone()),
        )
        .nest("/integration-destinations", integration_center_routes)
        .nest("/integrations", user_integration_routes)
        .nest("/renditions", rendition_routes)
        .nest("/provider-categories", provider_category_routes)
        .nest("/step-types", step_type_category_routes)
        .nest("/user-keys", user_key_routes)
        // The Integration Center catalogue (David fleet rule 2026-12-15). Authenticated: the
        // connected state is THIS account's own stored keys, taken from the token — no id in the
        // path to spoof. Narrow by design: only the providers this app actually reads a key for.
        .route(
            "/integration-center",
            get(handlers::integration_center_handler::catalogue),
        )
        // Per-account email branding (kanban t_c3cfe7ba). Authenticated: the caller's OWN account
        // is taken from the token, so there is no id in the path to spoof. `logo_url` is written
        // only by the logo endpoints; `put_branding` preserves it when the panel echoes name/colour.
        .route(
            "/settings/branding",
            get(handlers::branding_handler::get_branding)
                .put(handlers::branding_handler::put_branding),
        )
        // The provider's delivery-events address, read by the operator's do-not-mail card so it can
        // be pasted into the provider once (2026-11-22). PRIVATE: it hands out a capability URL, so
        // the boundary must refuse an anonymous caller before the handler runs.
        .route(
            "/settings/do-not-mail/webhook",
            get(crate::compliance_events::webhook_url),
        )
        .route(
            "/settings/branding/logo",
            post(handlers::branding_handler::upload_logo)
                .delete(handlers::branding_handler::delete_logo),
        )
        // Fleet-canonical describe endpoint for the CoreSwift field mapper
        // (spec §2). PRIVATE: not in route_policy's public/internal lists, so an
        // anonymous caller is refused 401 at the boundary; the canonical handler
        // gates admin-only (admin session OR the admin's own API key -> 200,
        // anything else authenticated -> 403).
        .route(
            "/integration/schema",
            get(crate::integration_schema::integration_schema),
        )
        // The caller's OWN in-inbox branding preview (cron 2026-10-24, parity with FunnelSwift,
        // IncentiveSwift and ADASwift). No body and no recipient: the address is read from the
        // caller's own user row, so this cannot be used as a relay. A reserved test address answers
        // `sent:false` with the reason rather than claiming a send (see
        // `branding_handler::preview_email`).
        .route(
            "/settings/branding/preview",
            post(handlers::branding_handler::preview_email),
        )
        // The exact mail this account's branding produces, RENDERED BY THE SERVER and returned
        // (cron 2026-10-28, parity with FunnelSwift / IncentiveSwift / ADASwift). Nothing is mailed:
        // the card's drawn sample can describe a header the mailer never emits, and this is the
        // answer to "what will my recipient actually see?". Recipient is the caller's own address.
        .route(
            "/settings/branding/preview-body",
            get(handlers::branding_handler::preview_body),
        )
        // The customer's OWN copy of what this workspace holds (cron 2026-11-15, parity with
        // FunnelSwift `/api/v1/account/export`). The account is taken from the token, so there is
        // no id to spoof, and the document carries no secret that could be replayed to sign in.
        .route(
            "/account/export",
            get(handlers::account_export::export_account),
        )
        .route(
            "/impersonate",
            post(crate::handlers::admin_settings_handler::admin_impersonate),
        )
        .route(
            "/stop-impersonation",
            post(crate::handlers::admin_settings_handler::admin_stop_impersonation),
        )
        // Checkout / Payment routes
        .route(
            "/checkout/create",
            post(handlers::checkout_handler::create_checkout_session),
        )
        // What the till can do on THIS install (2026-11-07): the buyer's Plans screen asks before it
        // offers a purchase, so a tier with a hosted payment page — or a live provider — is actually
        // sellable from the console instead of only requestable. Same auth class as `create`: not in
        // route_policy::PUBLIC_ROUTES, so an anonymous caller is refused at the boundary.
        .route(
            "/checkout/status",
            get(handlers::checkout_handler::checkout_status),
        )
        // The thank-you page's OWN lookup (2026-11-14) lives on `public_routes` below, NOT here:
        // `auth_middleware` is unconditional on this router, so a route registered here answers 401
        // to an anonymous caller no matter what `route_policy` says (measured 2026-11-14 on the
        // first attempt: `/api/v1/checkout/session/<uuid>` answered 401 with the policy entry in the
        // binary). The provider redirect that opens that page carries no session.
        // The two bridge LISTINGS (kanban t_061a4e26, then t_9aee74f9). They were anonymous: the
        // handlers took only `State` and read /opt/ai-bridge/{inbound,outbound}/*.json off the host
        // filesystem, so an anonymous caller listed those files' parsed contents. Every caller
        // presents a credential (`www-admin/index.html::renderBridge` goes through the panel's
        // `api()` helper, which adds `Authorization: Bearer <jwt>`;
        // `/opt/swift/bin/ws-admin-api-sweep.py` mints a super-admin token), so the paths moved
        // here unchanged and both callers are unaffected. `bridge-ping` (a constant `{"status":"bridge-ok"}`) stays public.
        //
        // t_9aee74f9: being on `protected_routes` only proved SOME credential was present — a
        // signed-in tenant of any account still listed the platform-wide queue, because the
        // handlers take no `aid` (the directory has no tenant column). Both now call
        // `bridge_handler::can_read_bridge_queue`, which answers `403` to anything but the operator
        // flag, so the route table's authorisation is the handler's, not this nesting.
        .route(
            "/bridge-tasks",
            get(handlers::bridge_handler::list_inbound_tasks),
        )
        .route(
            "/bridge-results",
            get(handlers::bridge_handler::list_outbound_results),
        )
        .route(
            "/checkout/sessions",
            get(handlers::checkout_handler::list_checkout_sessions),
        )
        .route(
            "/payment-providers",
            get(handlers::checkout_handler::list_payment_providers)
                .post(handlers::checkout_handler::upsert_payment_provider),
        )
        .route(
            "/payment-providers/{provider_type}",
            delete(handlers::checkout_handler::delete_payment_provider),
        )
        // kanban t_48e4dd2a — the operator's own key check (FunnelSwift precedent: t_6a192c06,
        // commit b153f98). A read-only provider call that answers whether a payment key works
        // BEFORE a customer finds out for them. PRIVATE by default: it is not in
        // route_policy::PUBLIC_ROUTES, so an anonymous caller is refused at the boundary.
        .route(
            "/payment-providers/{provider_type}/test",
            post(handlers::checkout_handler::test_payment_provider),
        )
        .nest(
            "/admin",
            admin_routes
                .route(
                    "/do-not-mail",
                    get(crate::compliance::list_suppressions)
                        .post(crate::compliance::add_suppression),
                )
                .route(
                    "/do-not-mail/{address}",
                    delete(crate::compliance::remove_suppression),
                )
                .route("/do-not-mail.csv", get(crate::compliance::suppressions_csv)),
        )
        // Layer order: in axum the LAST `.layer()` is the OUTERMOST, so the request path is
        // pre_auth_rate_limit -> auth -> per-account rate limit -> handler.
        //
        // The pre-auth limiter is first on purpose: `rate_limit_middleware` needs `Claims`,
        // which `auth_middleware` only produces after it has verified the credential — and
        // for an API key that verification is an Argon2 check over stored hashes. With auth
        // outermost, an unauthenticated caller could drive that work at full request rate
        // and only be throttled after the fact (measured: ~100 ms of CPU per request that
        // merely looked like an API key). Throttling now happens before any credential is
        // touched.
        // Body-read deadline (kanban t_e7cba83e), INNERMOST on purpose. This `.layer()` is the
        // first of the four, and in axum the first is the innermost, so every credential guard
        // below sits OUTSIDE it: an unauthenticated caller is still answered 401 by the pre-auth
        // limiter / auth layer without the body being read, exactly as before. The deadline
        // starts only once a request has passed those checks and its handler is about to read the
        // body it declared — which is the unbounded hold this closes for authenticated callers
        // too.
        .layer(axum::middleware::from_fn_with_state(
            body_read_deadline,
            crate::rate_limit::body_read_deadline_middleware,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::rate_limit::rate_limit_middleware,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::rate_limit::pre_auth_rate_limit_middleware,
        ))
        // Malformed path ids answer this app's JSON 404, not axum's parser sentence (measured live
        // 2026-10-26: `/tickets/{id}` and `/workflows/{id}/steps` still said `Invalid URL: Cannot
        // parse …`, while eleven sibling id routes already answered cleanly). Sits outside auth and
        // outside every handler, because the `Path<Uuid>` refusal is raised by a handler's own
        // extractor — per-handler fixes left exactly these two behind. See `src/path_rejection.rs`.
        .layer(axum::middleware::from_fn(
            crate::path_rejection::path_rejection_is_not_found,
        ))
        // OUTERMOST, and last for that reason (card t_39cea779). `body_read_deadline` above reads
        // the body through the same `Bytes` extractor, so the limit it applies is the request's
        // `DefaultBodyLimit` extension — and that extension only exists if the layer that inserts
        // it runs BEFORE the deadline. A per-route `DefaultBodyLimit` inside the route (or on
        // `auth_protected`) would sit INSIDE this router's layers and never be seen, which is
        // exactly the trap that made a 2 MB+ profile picture answer an unreadable text/plain 413.
        // Raised just above the avatar cap so a body that is merely OVER the cap reaches the
        // handler's own JSON 400 instead.
        .layer(axum::extract::DefaultBodyLimit::max(
            crate::auth::MAX_AVATAR_BYTES + 64 * 1024,
        ));

    // Public routes that READ a request body, and therefore carry the body-read deadline
    // (kanban t_e7cba83e).
    //
    // These eight are exactly the public routes whose handler cannot answer before the body has
    // been read: `Json` / `Bytes` extractors run before the handler body, so the `X-Internal-Key`
    // / signature check inside `instance_callback`, the `internal/*` handlers, `/incoming`,
    // `stripe_webhook` and `paypal_webhook` all happen *after* the body arrives. A client that
    // sends a request head and then stops used to park a task, a connection and a partially-read
    // body buffer for ever on each of them. **A new public route that reads a body belongs in
    // this sub-router** — that is the maintenance rule, because the layer is mounted here rather
    // than on the whole public router for two measured reasons:
    //
    //   * `/health`, `/internal/dashboard-data-seed` (which reads no body and so answers its key
    //     check immediately) and the GET listing routes answer without any body read at all;
    //     mounting the deadline over them would make them wait for a body they never wanted —
    //     turning a fast 200/401 into a 30 s 408.
    //   * the four password-auth routes are nested separately and keep their own, stricter bound
    //     (the in-flight ceiling's 15 s 429, `b1b93a4`), which the deadline must not pre-empt.
    let public_body_routes = Router::new()
        // The contact page's filing arm (2026-11-06). A visitor who is NOT signed in posts here; the
        // ticket carries no workspace (migration 101) and lands in the operator's support queue. It
        // READS A BODY, so it belongs in this sub-router.
        .route(
            "/public/support-request",
            post(handlers::tickets_handler::create_public),
        )
        // Reading the team's ANSWER to that message (2026-11-06). The asker has no workspace and no
        // Tickets screen, so without this the answer exists only on a row they cannot load. Reads a
        // body (the ticket id + the address filed with), so it belongs in THIS sub-router.
        .route(
            "/public/support-answer",
            post(handlers::tickets_handler::support_answer),
        )
        // n8n writes its execution result back here. Self-authenticating: either
        // X-Internal-Key (n8n) or a user JWT scoped to the instance's account.
        .route(
            "/instances/{id}/callback",
            post(handlers::instance_handler::instance_callback),
        )
        .route(
            "/internal/portfolio-companies",
            post(handlers::portfolio_handler::internal_create_portfolio_company),
        )
        // The mirror's own failure report (kanban t_07c33d98). Self-authenticating with
        // X-Internal-Key, exactly like the routes around it: a failed graph run has no user
        // token to present. Reads a body, so it belongs in THIS sub-router.
        .route(
            "/n8n/run-outcome",
            post(handlers::instance_handler::n8n_run_outcome),
        )
        // A Notify step's email/SMS send (kanban t_d3ff37ef). Self-authenticating with
        // X-Internal-Key, exactly like the routes around it: the generated graph's httpRequest
        // node calls this, and a run triggered externally has no user token to present. Reads a
        // body, so it belongs in THIS sub-router.
        .route(
            "/notify/dispatch",
            post(handlers::notify_handler::notify_dispatch),
        )
        .route(
            "/internal/portfolio-sync",
            post(handlers::portfolio_sync_handler::portfolio_sync_internal),
        )
        // ── FunnelSwift tag → free account (design §3.1, kanban t_ede5f6ed) ────────────────────
        // Caller: FunnelSwift's tag orchestrator (`FunnelSwift/src/app_provision.rs`, card
        // t_847f9d63); contract: the FROZEN internal shape in
        // /opt/swift/docs/tag-to-free-account-design-2026-10-06.md §3.1. The credential is the
        // shared `x-internal-key` (also demanded at `auth::boundary`), checked inside the handler.
        //
        // This REPLACES the 2026-09-25 deletion note ("do not re-add one without a caller AND a
        // target route that accepts the body", t_79d7d1d2). Both conditions now hold, and the
        // objection that deleted the old handler is answered by construction: the old one wrote
        // into `clients`/`accounts` keyed off "the oldest account in the DB", whereas this route
        // names no tenant at all — it resolves its plan in-app and mints its OWN account for the
        // contact address the caller sends, through the one shared signup core
        // (`auth::signup::create_account`). Reads a body, so it belongs in THIS sub-router.
        // The affiliate provisioning receiver (contract 2026-12-11): FunnelSwift posts a
        // provisioned account here with no shared key — the credential is a HMAC-SHA256 over
        // `X-Timestamp` + "." + raw body, verified inside the handler (see
        // `handlers::affiliate_provision`). A receiver surface, never a data surface.
        .route(
            "/internal/provision",
            post(handlers::affiliate_provision::provision),
        )
        .route(
            "/internal/provision-free-account",
            post(handlers::provision_handler::provision_free_account),
        )
        .route(
            "/internal/tags/assign",
            post(handlers::internal_handler::internal_assign_tag),
        )
        .route(
            "/internal/tags/delete",
            post(handlers::internal_handler::internal_remove_tag),
        )
        .route(
            "/incoming",
            post(handlers::incoming_handler::receive_incoming),
        )
        // Public webhooks (no auth — signature verification is done in the handler)
        .route(
            "/webhooks/stripe",
            post(handlers::checkout_handler::stripe_webhook),
        )
        .route(
            "/webhooks/paypal",
            post(handlers::checkout_handler::paypal_webhook),
        )
        // Payment-processor receivers (kanban t_4bdff519). Anonymous by necessity: the provider
        // posts with no session and its OWN signature is the credential, verified BEFORE the body is
        // parsed (see `payment_processors::webhooks`). A signed event is RECORDED, never acted on.
        .route(
            "/webhooks/payment/stripe",
            post(crate::payment_processors::webhooks::stripe),
        )
        .route(
            "/webhooks/payment/nmi",
            post(crate::payment_processors::webhooks::nmi),
        )
        .route(
            "/webhooks/payment/epi",
            post(crate::payment_processors::webhooks::epi),
        )
        .layer(axum::middleware::from_fn_with_state(
            body_read_deadline,
            crate::rate_limit::body_read_deadline_middleware,
        ));

    // Public routes (no auth) that do not read a body, plus the bounded password-auth routes.
    //
    // Everything registered HERE answers a caller with no credential at all — the boundary is
    // `public_routes` having no auth layer, so membership is the whole decision. The committed list
    // that decides it is `src/auth/route_policy.rs::PUBLIC_ROUTES`, and
    // `src/auth/boundary.rs::require_credential` (mounted outside the routing layers in main.rs)
    // refuses an anonymous caller to anything not on it. **A route added here without a
    // route_policy entry answers 401, not its handler** (kanban t_061a4e26).
    //
    // NOTE (kanban t_061a4e26): `/bridge-tasks` and `/bridge-results` USED to be registered here.
    // Both take only `State` — no extractor, no key check — and read
    // /opt/ai-bridge/{inbound,outbound}/*.json off the host filesystem, so an anonymous caller could
    // list those files' parsed contents. Neither has an anonymous caller: `www-admin/index.html`
    // reads them through its `api()` helper (which attaches `Authorization: Bearer <jwt>`) and the
    // fleet's own `/opt/swift/bin/ws-admin-api-sweep.py` mints a super-admin token. They are now on
    // `protected_routes` — same paths, so both callers are unchanged — and (t_9aee74f9) each handler
    // refuses anything but the operator flag, because the queue they read is platform-wide.
    let public_routes = Router::new()
        .nest("/auth", auth_public)
        .route("/health", get(health_check))
        // The account's email-branding logo, served to a bare `<img src>` in a mail client that
        // carries no credential (kanban t_c3cfe7ba). Anonymous by construction and narrow by
        // design: one account's stored bytes, keyed by an unguessable uuid, under the content type
        // sniffed at upload time; 404 when there is no logo. The authenticated read/write twins
        // (`/settings/branding*`) stay on `protected_routes`.
        .route(
            "/branding/logo/{account_id}",
            get(handlers::branding_handler::get_logo),
        )
        // The ONE shared legal page per doc kind (fleet standard 2026-12-15). Public by design —
        // the text is published legal text and a mail footer links here with no session. Narrow by
        // design: reads one account's one doc, returns only the resolved title/body.
        .route(
            "/legal/{slug}",
            get(handlers::legal_library::shared_legal_page),
        )
        .route(
            "/extension.zip",
            get(handlers::extension_download_handler::download_extension),
        )
        .route(
            "/internal/dashboard-data-seed",
            post(handlers::internal_handler::seed_dashboard_data),
        )
        .route("/bridge-ping", get(handlers::bridge_handler::ping_bridge))
        .route(
            "/provider-presets",
            get(handlers::integration_dispatch_handler::list_provider_presets),
        )
        .route(
            "/available-providers",
            get(handlers::provider_keys_handler::list_available_providers),
        )
        .route(
            "/industries",
            get(handlers::industry_handler::list_industries),
        )
        // The marketing pricing page's own price list (2026-10-30). Anonymous by design: it is
        // read before any account exists, and it carries nothing but slug, name and the two
        // amounts — see `plan_handler::public_list_plans`.
        .route(
            "/public/plans",
            get(handlers::plan_handler::public_list_plans),
        )
        // The thank-you page's own lookup (2026-11-14). `checkout/create` hands the payment provider
        // the relative `/thank-you.html`, so the buyer comes back to the APP host with no session and
        // that page asks this route what happened. Public by construction (the redirect carries no
        // credential) and narrow by design: presentation-safe fields of ONE checkout whose id is an
        // unguessable uuid — never an account id, user id, provider session id or metadata. The
        // listing (`/checkout/sessions`) stays on `protected_routes`.
        .route(
            "/checkout/session/{id}",
            get(handlers::checkout_handler::get_checkout_session_public),
        )
        .merge(public_body_routes)
        // The opt-out the workflow notification mail carries (2026-11-20). Anonymous by necessity —
        // the token in the message IS the credential — and mounted here, not in the module, so the
        // route literal the `route_policy` census scans can see it.
        .route(
            "/public/unsubscribe/{token}",
            get(crate::compliance::show_unsubscribe).post(crate::compliance::one_click),
        )
        .route(
            "/public/unsubscribe",
            post(crate::compliance::one_click_body),
        );

    // Combine: public + protected merged
    let api_v1 = Router::new().merge(public_routes).merge(protected_routes);

    // The fleet-standard mint surface (P1c, card t_29efde4c) — `/api/personal-api-keys`. The five
    // routes delegate to the SAME handlers the `/api/v1/api-keys` surface uses (one credential
    // implementation, two paths). The protected router is nested at `/api/v1`, so this canonical
    // path is mounted on the ROOT router below and carries the SAME `auth_middleware` layer the
    // protected router carries — without it the handlers have no `Claims` extension and every call
    // 500s. It is NOT under `/api/v1`, so `auth::route_policy::is_guarded_path` does not cover it;
    // this layer is the boundary for it (anonymous -> 401 before any handler runs).
    let personal_api_keys_routes =
        crate::personal_api_keys::router().layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ));

    // ── Mailgun inbound delivery (kanban t_473a6895, ported from CoreSwift) ────────────────────
    // ANONYMOUS BY NECESSITY: the provider posts here with no session; the credential is the
    // per-domain signing key the handler verifies against `timestamp` + `token`. Mounted on the
    // FINISHED router, outside the `/api/v1` nest's own body envelope, because a message with an
    // attachment is posted as multipart carrying the file's bytes and the 5 MB envelope that guards
    // every other route would refuse it before the handler ran. The wider limit is scoped to THIS
    // one path; the body-read deadline still applies, so a stalled upload cannot park the receiver.
    let mailgun_router = Router::new()
        // Nested (rather than a flat full-path `.route`) so the mounted literal stays relative to
        // its prefix, exactly like every other route in this file — `route_policy`'s census test
        // proves each allowlist entry names a literal this router really mounts.
        .nest(
            "/api/v1/webhooks/mailgun",
            Router::new()
                .route(
                    "/inbound",
                    post(crate::private_email::webhook_handler::inbound_webhook),
                )
                // The provider's DELIVERY events (2026-11-22): a hard bounce, a spam complaint and a
                // list unsubscribe, posted with no session like every provider webhook. The credential
                // is a secret this app generates and carries IN THE PATH (`mailgun_events_token`),
                // compared in constant time before anything is written; a wrong token is a 403 and
                // records nothing. Listed in `auth::route_policy::PUBLIC_ROUTES`, beside the inbound
                // receiver.
                .route(
                    "/events/{token}",
                    post(crate::compliance_events::events_webhook),
                ),
        )
        .layer(axum::middleware::from_fn_with_state(
            body_read_deadline,
            crate::rate_limit::body_read_deadline_middleware,
        ))
        .layer(axum::extract::DefaultBodyLimit::max(25 * 1024 * 1024));

    // SendGrid Inbound Parse — the OTHER receiver a domain can pick (measured 2026-11-14: the
    // handler and its named router existed, the console handed a SendGrid-hosted customer a
    // `…/api/v1/webhooks/sendgrid/inbound/<token>` URL, and nothing mounted the router, so that URL
    // answered a router 404 and the inbox could receive nothing). SendGrid signs nothing — the
    // unguessable per-domain token IN THE PATH is the credential, so the path is in
    // `auth::route_policy::PUBLIC_ROUTES` beside the Mailgun one.
    let sendgrid_router = Router::new().nest(
        "/api/v1/webhooks/sendgrid",
        crate::private_email::webhook_handler::sendgrid_router(body_read_deadline),
    );

    Router::new()
        .route("/", get(health_check))
        .nest("/api/v1", api_v1)
        // The fleet-standard mint surface (P1c, card t_29efde4c). Mounted on the ROOT router (the
        // protected router lives under `/api/v1`) with the app's own auth middleware already applied
        // to the sub-router above, so the five handlers below run with a `Claims` extension exactly
        // like their `/api/v1/api-keys` twins.
        .nest("/api/personal-api-keys", personal_api_keys_routes)
        // A malformed BODY answers this app's JSON with a sentence a customer can act on
        // (measured live 2026-10-26: `/api/v1/auth/{register,login,forgot-password}` answered
        // `text/plain` carrying "Failed to deserialize the JSON body into the target type:
        // missing field `name`", so a console doing `await r.json()` threw instead of showing a
        // message). Sibling of `path_rejection`, and mounted HERE — on the finished router, after
        // the `nest` — because `Router::layer` only wraps the routes already registered on that
        // router: the auth routes live on `public_routes`, so the same call placed inside the
        // protected sub-router wrapped nothing they use (measured: the first deploy changed no
        // behaviour at all). It only touches a 400/413/415/422 whose body is text/plain, so every
        // `AppError` response and every success passes through untouched.
        .layer(axum::middleware::from_fn(
            crate::body_rejection::body_rejection_is_app_json,
        ))
        // ── Mailgun inbound delivery (kanban t_473a6895) — the router built above ──────────────
        .merge(mailgun_router)
        .merge(sendgrid_router)
        .with_state(state.clone())
        // ── The product's own MCP door (kanban t_6364d995) — POST /mcp ─────────────────────────
        // Merged AFTER `with_state` because the door carries its OWN state (the built door, which
        // holds the tool registry and the audit sink): an already-stated `Router<()>` cannot be
        // merged with a `Router<AppState>`. The door authenticates with the app's own `api_keys`
        // resolver on every call and lives outside `/api/v1`, so the default-deny credential
        // boundary (`auth::route_policy::is_guarded_path`) does not cover it by construction —
        // which is exactly why the door must answer `401 / -32001` itself, not the boundary.
        .merge(crate::mcp::router(&state))
}

// Rewritten 2026-10-22 (cron): this returned a CONSTANT 200 `{"status":"ok"}` - no state,
// no query, so it could not fail. With the database gone or the pool exhausted the container
// still reported healthy, which makes the green light an assertion nobody measured. It now
// round-trips `SELECT 1` (bounded, so a hung database cannot hang the healthcheck) and answers
// 503 with `database:"unreachable"` when that fails, so a watchdog can tell a serving app from
// a broken one. Public by necessity (a healthcheck carries no credential) and it reads no row.
async fn health_check(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
) -> impl axum::response::IntoResponse {
    let db_ok = db_answers(&state.db).await;

    let body = serde_json::json!({
        "status": if db_ok { "ok" } else { "degraded" },
        "service": "workflowswift-api",
        "database": if db_ok { "ok" } else { "unreachable" },
        "version": env!("CARGO_PKG_VERSION")
    });

    if db_ok {
        (axum::http::StatusCode::OK, axum::Json(body))
    } else {
        (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(body),
        )
    }
}

/// Does the database actually answer? The ONE question the healthcheck asks.
///
/// Bounded to 3 s: a pool whose server has gone away would otherwise wait out sqlx's own
/// acquire timeout, and a healthcheck that hangs is indistinguishable from an app that hangs.
/// `pub(crate)` so the failure arm can be proven in a unit test with a pool that cannot
/// connect - without that leg, a handler that always answered `true` would look identical.
pub(crate) async fn db_answers(db: &sqlx::PgPool) -> bool {
    let probe = sqlx::query_scalar::<_, i32>("SELECT 1").fetch_one(db);
    matches!(
        tokio::time::timeout(std::time::Duration::from_secs(3), probe).await,
        Ok(Ok(_))
    )
}

#[cfg(test)]
mod health_probe_tests {
    use super::db_answers;

    /// The failure arm must be REACHABLE. A lazy pool pointing at a closed port cannot
    /// answer, so the healthcheck must report it. This is what makes the live 200 an
    /// assertion rather than a constant.
    #[tokio::test]
    async fn an_unreachable_database_answers_false() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(250))
            .connect_lazy("postgres://nobody:nobody@127.0.0.1:1/nothing")
            .expect("lazy pool");
        assert!(!db_answers(&pool).await);
    }
}
