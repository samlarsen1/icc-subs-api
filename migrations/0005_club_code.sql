-- New members wait until they enter the club code, or a coach or admin approves them.

ALTER TABLE account ADD COLUMN approved_at TEXT;                         -- null while waiting
ALTER TABLE account ADD COLUMN approved_by TEXT REFERENCES account(id);  -- null if by club code

-- Everyone who is already here stays in.
UPDATE account SET approved_at = created_at;

-- Wrong club codes in a row, and when this account may try again.
ALTER TABLE account ADD COLUMN code_failures INTEGER NOT NULL DEFAULT 0;
ALTER TABLE account ADD COLUMN code_wait_until TEXT;

CREATE TABLE club_code (
  id            TEXT PRIMARY KEY,
  code          TEXT NOT NULL,
  active        INTEGER UNIQUE CHECK (active = 1),  -- null once cancelled, so only one is active
  created_by    TEXT NOT NULL REFERENCES account(id),
  created_at    TEXT NOT NULL,
  cancelled_at  TEXT
);
