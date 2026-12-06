-- 142 — ONE EMAIL = ONE LOGIN: a case-insensitive UNIQUE index on users.email
-- (kanban t_e14c6243).
--
-- WHY. `users_aid_email_key UNIQUE (aid, email)` cannot stop one person from holding two logins on
-- ONE address: `aid` is a brand-new account id on every signup, so two signups of one address land
-- in different accounts and never collide on that composite. Measured live: "Marcus Reed" held two
-- workspaces (c63ef5e5 and 009510c2) two hours apart. The advisory lock in `create_account`
-- already serialises writers of one address, but a database-level UNIQUE on `lower(email)` is the
-- backstop EVERY door inherits — the loser's INSERT raises 23505 and the handlers map it to the
-- refusal sentence instead of minting a second account.
--
-- lower(email) makes the rule case-insensitive, matching the normalisation every door already
-- applies (crate::security::email_addr::normalize) and the pre-existing rows written before it.
--
-- CHECKED BEFORE LANDING (2026-12-06): zero rows share a lower(email), so the index creates
-- cleanly. If a duplicate ever slips in first, the statement below raises 23505 and — because the
-- runner applies each migration file as ONE batch and exits non-zero on failure — the deploy STOPS.
-- A duplicate must stop the deploy, never be silently indexed over.

CREATE UNIQUE INDEX IF NOT EXISTS users_email_lower_unique
    ON users (lower(email));
