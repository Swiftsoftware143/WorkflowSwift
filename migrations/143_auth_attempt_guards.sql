-- 143_auth_attempt_guards.sql — THE IN-APP SIGN-IN ATTEMPT GUARD (David, 2026-12-06, kanban t_f3b31802).
--
-- The measured problem: seven consecutive wrong passwords on POST /api/v1/auth/login answered 401
-- seven times, with the counter keyed on the CLIENT ADDRESS only, so the account was never learned.
-- The edge's `login_guard` (nginx, frontends repo commit 679c1fd) bounds ONE address's request rate
-- and is blind to an account. This table is the IN-APP half: a counter per ACCOUNT and per IP, with
-- increasing backoff, that survives a restart, a changed IP and a direct call to the app port.
--
-- One row per (scope, key_kind, key_hash). Scopes are separate buckets on purpose:
--   login       — failed SIGN-IN attempts
--   reset_mail  — requests to POST /api/v1/auth/forgot-password
--   reset_token — attempts at POST /api/v1/auth/reset-password
-- so hammering reset can never lock sign-in and hammering sign-in can never lock reset.
--
-- `key_hash` is sha256(lower(trim(email))) for key_kind='account' and sha256(ip) for key_kind='ip'.
-- The raw address is NEVER stored here: a counter table must not become an address list, and the
-- operator's audit trail is where a (masked) address belongs. The CHECK below enforces that shape at
-- the database, so no future writer can quietly start binding a plaintext address into this column.
CREATE TABLE IF NOT EXISTS public.auth_attempt_guards (
    scope             text        NOT NULL,
    key_kind          text        NOT NULL,
    key_hash          text        NOT NULL,
    -- Attempts since `window_started_at`. For `login` these are FAILED attempts only; for the two
    -- reset scopes every request counts, because a reset request has no right/wrong answer.
    attempts          integer     NOT NULL DEFAULT 0,
    window_started_at timestamptz NOT NULL DEFAULT now(),
    last_failure_at   timestamptz NOT NULL DEFAULT now(),
    locked_until      timestamptz,
    -- How many times this key has been locked while its offence history lives (decays after 24 h
    -- with no failure). 0 -> 15 min, 1 -> 30, 2 -> 60, 3 -> 120, 4+ -> 4 h.
    offence_count     integer     NOT NULL DEFAULT 0,
    created_at        timestamptz NOT NULL DEFAULT now(),
    updated_at        timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT auth_attempt_guards_pkey PRIMARY KEY (scope, key_kind, key_hash),
    CONSTRAINT auth_attempt_guards_scope_check
        CHECK (scope IN ('login', 'reset_mail', 'reset_token')),
    CONSTRAINT auth_attempt_guards_key_kind_check
        CHECK (key_kind IN ('account', 'ip')),
    CONSTRAINT auth_attempt_guards_key_hash_check
        CHECK (key_hash ~ '^[0-9a-f]{64}$'),
    CONSTRAINT auth_attempt_guards_attempts_check CHECK (attempts >= 0)
);

COMMENT ON TABLE public.auth_attempt_guards IS
    'IN-APP SIGN-IN ATTEMPT GUARD (kanban t_f3b31802): 5 attempts / 15 min per account and per IP, '
    'increasing backoff 15/30/60/120 min capped at 4 h, offence ladder decaying after 24 h without a '
    'failure. Keys are sha256 digests only — never a raw address.';

COMMENT ON COLUMN public.auth_attempt_guards.key_hash IS
    'sha256(lower(trim(email))) for key_kind=account, sha256(ip) for key_kind=ip. 64 lowercase hex.';

-- Operator visibility: "which keys are locked right now" is a single indexed read.
CREATE INDEX IF NOT EXISTS idx_auth_attempt_guards_locked
    ON public.auth_attempt_guards (locked_until)
    WHERE locked_until IS NOT NULL;

-- Retention sweep (rows older than 30 days are dropped on the next lock).
CREATE INDEX IF NOT EXISTS idx_auth_attempt_guards_stale
    ON public.auth_attempt_guards (last_failure_at);
