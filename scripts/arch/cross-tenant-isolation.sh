#!/usr/bin/env bash
# cross-tenant-isolation.sh — ARCHITECTURE §6 rule 7 acceptance for WorkflowSwift (kanban t_e99c4996).
#
# Proves a tenant session cannot read another tenant's rows through any of the 39 list_* handlers
# or the single-row read doors. Connects ONLY as the app role (workflowswift_app) for every
# assertion — never a superuser. Seeding uses the owner role (MIGRATION_DATABASE_URL), setup only.
#
#   scripts/arch/cross-tenant-isolation.sh [base_url]
#
# Exit 0 all arms pass, 1 a failure, 2 cannot run.
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
exec python3 "$HERE/cross-tenant-isolation.py" "$@"
