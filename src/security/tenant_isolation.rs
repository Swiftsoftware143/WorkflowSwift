//! Cross-tenant read-surface census (PART B step 6, kanban t_e99c4996).
//!
//! A source census that pins every tenant-scoped `list_*` handler and single-row read door to
//! the predicate that keeps it inside its caller's tenant. The DB layer (FORCE RLS, PART B
//! step 5) already backstops isolation, which means a handler whose `WHERE tenant_id = $N` is
//! dropped keeps *appearing* correct — RLS silently hides the other tenant's rows. The census
//! below is the layer that catches that dropped predicate at CI time, before the RLS backstop
//! becomes the only thing standing between a tenant and the fleet's data.
//!
//! Scope classes:
//!   * `Tenant`  — the query itself carries `WHERE tenant_id = $N` (or reads through a shared
//!                tenant-scoped constant, named by `const_ref`). Dropping that predicate is the
//!                exact defect this census exists to catch.
//!   * `User`    — scoped by `WHERE user_id = $N` (the caller's own user id); the table carries
//!                `tenant_id` and FORCE RLS is the tenant boundary, so the predicate here is the
//!                user-level one. The census asserts that predicate is present.
//!   * `Parent`  — a child table with no `tenant_id` column (deferred, kanban t_2f4da08c) whose
//!                read is gated by first proving ownership of the parent row
//!                (`WHERE id = $1 AND tenant_id = $2`). The census asserts that ownership gate.
//!   * `Global`  — a genuinely shared catalogue/config surface (documented exempt in migration
//!                154). Not tenant-scoped by design; listed so the census is complete.
//!   * `Admin`   — an operator/super-admin surface, cross-tenant by design and refused to tenant
//!                sessions by the auth guard. Listed for completeness; gating is asserted
//!                behaviourally by scripts/arch/cross-tenant-isolation.py, not here.

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Class {
        Tenant,
        User,
        Parent,
        Global,
        Admin,
    }

    struct Door {
        /// The handler function name — the thing a developer edits when they drop a WHERE.
        fn_name: &'static str,
        /// When the tenant predicate lives in a file-local constant rather than the handler body
        /// (e.g. `list_invoices` reads `CUST_BY_AID`), name that constant here; the census checks
        /// the constant for the predicate and still confirms the handler itself exists.
        const_ref: Option<&'static str>,
        /// Source file relative to `src/` (the crate root is resolved via CARGO_MANIFEST_DIR).
        file: &'static str,
        class: Class,
        /// Required substring inside the function/constant body for `Tenant`/`User`/`Parent`.
        needle: Option<&'static str>,
        note: &'static str,
    }

    // The full read surface from the PART B audit: 38 `list_*` handlers (39 with
    // `list_workflow_renditions`) plus the single-row read doors (dashboards/usage/exports/
    // invoices/instances). Order mirrors the audit's signed list.
    const DOORS: &[Door] = &[
        Door {
            fn_name: "list_agents",
            const_ref: None,
            file: "handlers/agent_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "agent_profiles",
        },
        Door {
            fn_name: "list_all",
            const_ref: None,
            file: "handlers/tickets_handler.rs",
            class: Class::Admin,
            needle: None,
            note: "tickets — require_super_admin, cross-tenant by design",
        },
        Door {
            fn_name: "list_api_keys",
            const_ref: None,
            file: "handlers/api_key_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "api_keys",
        },
        Door {
            fn_name: "list_automations",
            const_ref: None,
            file: "handlers/automation_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "automations",
        },
        Door {
            fn_name: "list_available_providers",
            const_ref: None,
            file: "handlers/provider_keys_handler.rs",
            class: Class::Global,
            needle: None,
            note: "available_providers catalogue",
        },
        Door {
            fn_name: "list_brand_monitors",
            const_ref: None,
            file: "handlers/dashboard_tabs_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "brand_monitor_items",
        },
        Door {
            fn_name: "list_checkout_sessions",
            const_ref: None,
            file: "handlers/checkout_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "checkout_sessions",
        },
        Door {
            fn_name: "list_clients",
            const_ref: None,
            file: "handlers/agent_entities_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "clients",
        },
        Door {
            fn_name: "list_competitor_changes",
            const_ref: None,
            file: "handlers/competitor_watch_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "competitor_changes (after competitor ownership gate)",
        },
        Door {
            fn_name: "list_competitor_watches",
            const_ref: None,
            file: "handlers/dashboard_tabs_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "competitor_watch_items",
        },
        Door {
            fn_name: "list_competitors",
            const_ref: None,
            file: "handlers/competitor_watch_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "competitors",
        },
        Door {
            fn_name: "list_credit_packages",
            const_ref: None,
            file: "handlers/credit_handler.rs",
            class: Class::Global,
            needle: None,
            note: "credit_packages catalogue (is_active)",
        },
        Door {
            fn_name: "list_dashboards",
            const_ref: None,
            file: "handlers/agent_entities_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "dashboards",
        },
        Door {
            fn_name: "list_feature_definitions",
            const_ref: None,
            file: "handlers/admin_settings_handler.rs",
            class: Class::Admin,
            needle: None,
            note: "plan_feature_definitions — admin settings",
        },
        Door {
            fn_name: "list_inbound_tasks",
            const_ref: None,
            file: "handlers/bridge_handler.rs",
            class: Class::Admin,
            needle: None,
            note: "bridge filesystem queue — operator surface",
        },
        Door {
            fn_name: "list_industries",
            const_ref: None,
            file: "handlers/industry_handler.rs",
            class: Class::Global,
            needle: None,
            note: "template_categories catalogue",
        },
        Door {
            fn_name: "list_industry_sources",
            const_ref: None,
            file: "handlers/industry_sources_handler.rs",
            class: Class::Global,
            needle: None,
            note: "industry_data_sources catalogue",
        },
        Door {
            fn_name: "list_instance_logs",
            const_ref: None,
            file: "handlers/instance_handler.rs",
            class: Class::Parent,
            needle: Some("tenant_id = $"),
            note: "workflow_execution_logs — gated by parent instance ownership",
        },
        Door {
            fn_name: "list_instances",
            const_ref: None,
            file: "handlers/instance_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "workflow_instances",
        },
        Door {
            fn_name: "list_integration_targets",
            const_ref: None,
            file: "handlers/integration_target_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "integration_targets",
        },
        Door {
            fn_name: "list_invoices",
            const_ref: Some("CUST_BY_AID"),
            file: "handlers/invoice_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "invoices (CUST_BY_AID)",
        },
        Door {
            fn_name: "list_outbound_results",
            const_ref: None,
            file: "handlers/bridge_handler.rs",
            class: Class::Admin,
            needle: None,
            note: "bridge filesystem queue — operator surface",
        },
        Door {
            fn_name: "list_payment_providers",
            const_ref: None,
            file: "handlers/checkout_handler.rs",
            class: Class::Global,
            needle: None,
            note: "payment_providers catalogue",
        },
        Door {
            fn_name: "list_plans",
            const_ref: None,
            file: "handlers/plan_handler.rs",
            class: Class::Global,
            needle: None,
            note: "plan_tiers catalogue",
        },
        Door {
            fn_name: "list_portfolio_companies",
            const_ref: None,
            file: "handlers/portfolio_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "portfolio_companies",
        },
        Door {
            fn_name: "list_prospectings",
            const_ref: None,
            file: "handlers/dashboard_tabs_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "prospecting_items",
        },
        Door {
            fn_name: "list_provider_categories",
            const_ref: None,
            file: "handlers/rendition_handler.rs",
            class: Class::Global,
            needle: None,
            note: "available_providers catalogue",
        },
        Door {
            fn_name: "list_provider_keys",
            const_ref: None,
            file: "handlers/provider_keys_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "provider_keys",
        },
        Door {
            fn_name: "list_provider_presets",
            const_ref: None,
            file: "handlers/integration_dispatch_handler.rs",
            class: Class::Global,
            needle: None,
            note: "integration_provider_presets catalogue",
        },
        Door {
            fn_name: "list_renditions",
            const_ref: None,
            file: "handlers/rendition_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "account_renditions (count query + RENDITION_SQL, all 64 variants tenant-scoped)",
        },
        Door {
            fn_name: "list_settings",
            const_ref: None,
            file: "handlers/admin_settings_handler.rs",
            class: Class::Admin,
            needle: None,
            note: "admin_settings — admin surface",
        },
        Door {
            fn_name: "list_tags",
            const_ref: None,
            file: "handlers/tag_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "tags",
        },
        Door {
            fn_name: "list_team_members",
            const_ref: None,
            file: "handlers/user_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "users (team_member role)",
        },
        Door {
            fn_name: "list_templates",
            const_ref: None,
            file: "handlers/template_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "workflow_templates (tenant + public, plan/industry gated)",
        },
        Door {
            fn_name: "list_transactions",
            const_ref: None,
            file: "handlers/credit_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "credit_transactions",
        },
        Door {
            fn_name: "list_user_keys",
            const_ref: None,
            file: "handlers/integration_center_handler.rs",
            class: Class::User,
            needle: Some("user_id = $"),
            note: "user_api_keys — user-scoped, tenant boundary is FORCE RLS",
        },
        Door {
            fn_name: "list_users",
            const_ref: None,
            file: "handlers/user_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "users",
        },
        Door {
            fn_name: "list_workflows",
            const_ref: None,
            file: "handlers/workflow_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "workflows",
        },
        Door {
            fn_name: "list_workflow_renditions",
            const_ref: None,
            file: "handlers/rendition_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "account_renditions (per workflow)",
        },
        // Single-row read doors (dashboards / usage / exports / invoices / instances).
        Door {
            fn_name: "dashboard_stats",
            const_ref: None,
            file: "handlers/dashboard_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "dashboards stats (counts by tenant)",
        },
        Door {
            fn_name: "count_usage",
            const_ref: None,
            file: "features.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "backs auth::get_usage (GET /me/usage)",
        },
        Door {
            fn_name: "export_instances",
            const_ref: None,
            file: "handlers/instance_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "GET /instances/export",
        },
        Door {
            fn_name: "get_instance",
            const_ref: None,
            file: "handlers/instance_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "GET /instances/{id}",
        },
        Door {
            fn_name: "get_invoice",
            const_ref: Some("CUST_BY_ID"),
            file: "handlers/invoice_handler.rs",
            class: Class::Tenant,
            needle: Some("tenant_id = $"),
            note: "GET /invoices/{id} (CUST_BY_ID)",
        },
    ];

    fn src_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")
    }

    /// Extracts a single declaration body from `src/<file>`: a function (`fn NAME(` … its top-level
    /// closing `}`) or a constant (`const NAME: … the terminating `;`). Panics with a clear message
    /// if the declaration is absent or unterminated.
    fn extract(file: &str, decl: &str) -> String {
        let src = std::fs::read_to_string(src_dir().join(file))
            .unwrap_or_else(|e| panic!("cannot read src/{}: {}", file, e));
        let start = src
            .find(decl)
            .unwrap_or_else(|| panic!("{}: no `{}` declared", file, decl));
        let is_fn = decl.starts_with("fn ");
        let (terminator, _len) = if is_fn { ("\n}", 2) } else { (";", 1) };
        let end = start
            + src[start..]
                .find(terminator)
                .unwrap_or_else(|| panic!("{}: `{}` has no terminator", file, decl))
            + 1;
        src[start..end].to_string()
    }

    #[test]
    fn every_tenant_scoped_read_door_carries_its_scope_predicate() {
        let mut failures: Vec<String> = Vec::new();
        let mut scoped = 0usize;
        let mut global = 0usize;
        let mut admin = 0usize;

        for door in DOORS {
            // Every door must exist — a rename or deletion must fail the census.
            let fn_body = extract(door.file, &format!("fn {}(", door.fn_name));
            match door.class {
                Class::Tenant | Class::User | Class::Parent => {
                    scoped += 1;
                    let needle = door.needle.expect("scoped door must name a needle");
                    // For a constant-backed handler the predicate lives in the constant, not the
                    // handler body; the handler itself is still confirmed to exist above.
                    let checked = match door.const_ref {
                        Some(c) => extract(door.file, &format!("const {}:", c)),
                        None => fn_body,
                    };
                    if !checked.contains(needle) {
                        failures.push(format!(
                            "{} ({}): missing scope predicate {:?} — {}",
                            door.fn_name, door.file, needle, door.note
                        ));
                    }
                }
                Class::Global => global += 1,
                Class::Admin => admin += 1,
            }
        }

        assert!(
            failures.is_empty(),
            "{} scoped read door(s) lost their scope predicate:\n{}",
            failures.len(),
            failures.join("\n")
        );

        // Sanity: the census must actually cover the surface, not silently shrink.
        assert_eq!(scoped, 31, "census lost scoped doors");
        assert_eq!(global, 8, "census lost global catalogue doors");
        assert_eq!(admin, 5, "census lost admin doors");
        assert_eq!(DOORS.len(), 44, "census lost doors");
    }
}
