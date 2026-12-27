-- Lets one person sign in several ways, and lets admins set up training sessions.

-- Each way of signing in, and the account it reaches. One account can have several.
CREATE TABLE login (
  auth_subject  TEXT PRIMARY KEY,           -- the identity provider's subject claim
  account_id    TEXT NOT NULL REFERENCES account(id),
  created_at    TEXT NOT NULL
);

INSERT INTO login (auth_subject, account_id, created_at)
  SELECT auth_subject, id, created_at FROM account;

CREATE INDEX login_account ON login(account_id);

-- Emails are stored in lower case, and only once the provider has verified them.
CREATE UNIQUE INDEX account_email ON account(email);

ALTER TABLE event ADD COLUMN ends_at TEXT;
ALTER TABLE event ADD COLUMN venue TEXT;
-- Members only see published events.
ALTER TABLE event ADD COLUMN status TEXT NOT NULL DEFAULT 'draft'
  CHECK (status IN ('draft', 'published'));
