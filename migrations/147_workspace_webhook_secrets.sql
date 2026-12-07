-- Outbound contract §6B/§7: a per-workspace secret that signs outbound webhook deliveries, so the
-- receiver can prove a payload is really from this app. Stored app-encrypted (crate::secret_box,
-- AES-256-GCM under SHA256(master || ":" || aid)) — never plaintext at rest, never in git, never in
-- a log line. One row per workspace; the secret is minted on first use and opened only at sign time.
CREATE TABLE IF NOT EXISTS workspace_webhook_secrets (
    aid        uuid PRIMARY KEY,
    secret     text NOT NULL,   -- SEALED (crate::secret_box::seal)
    created_at timestamptz NOT NULL DEFAULT now()
);
