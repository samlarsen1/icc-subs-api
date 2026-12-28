-- An admin can block an account. It is kept, so that signing in again does not make a new one.

ALTER TABLE account ADD COLUMN blocked_at TEXT;                         -- null unless blocked
ALTER TABLE account ADD COLUMN blocked_by TEXT REFERENCES account(id);
