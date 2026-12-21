-- Email.

-- The email settings an admin saved in the dashboard. One row at most. The secret (an SES secret
-- access key or an SMTP password) is sealed by the server with the master key.
CREATE TABLE mail_settings (
    id          INTEGER PRIMARY KEY CHECK (id = 1),
    provider    TEXT NOT NULL,                   -- ses | smtp
    config      TEXT NOT NULL,                   -- JSON, no secrets
    secret_enc  BLOB NOT NULL,
    updated_by  TEXT NOT NULL,                   -- username
    updated_at  INTEGER NOT NULL
) STRICT;

-- A change of one's own address waiting for the link mailed to the new address. One per account.
CREATE TABLE email_changes (
    user_id     TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    hash        TEXT NOT NULL UNIQUE,            -- sha256 of the link's token, hex
    new_email   TEXT NOT NULL COLLATE NOCASE,
    created_at  INTEGER NOT NULL,
    expires_at  INTEGER NOT NULL
) STRICT;

-- An invite sets the first password; a reset replaces one.
ALTER TABLE invites ADD COLUMN kind TEXT NOT NULL DEFAULT 'invite';   -- invite | reset

-- Whether the address is known to be the person's: an admin set it, or a link mailed to it was
-- opened. Reset links are mailed only to confirmed addresses. Addresses from before email existed
-- are not confirmed.
ALTER TABLE users ADD COLUMN email_confirmed INTEGER NOT NULL DEFAULT 0;
