-- Subs schema for the January slice. Money is integer pence. Times are UTC ISO-8601 text.
-- Migrations are forward-only: never edit a migration that has been applied.

CREATE TABLE account (
  id            TEXT PRIMARY KEY,           -- our own id
  auth_subject  TEXT NOT NULL UNIQUE,       -- the identity provider's subject claim
  email         TEXT NOT NULL,
  display_name  TEXT NOT NULL,
  created_at    TEXT NOT NULL
);

CREATE TABLE account_role (
  account_id  TEXT NOT NULL REFERENCES account(id),
  role        TEXT NOT NULL CHECK (role IN ('coach', 'treasurer', 'admin')),
  granted_by  TEXT REFERENCES account(id),  -- null for the bootstrap admins
  granted_at  TEXT NOT NULL,
  PRIMARY KEY (account_id, role)
);

CREATE TABLE person (
  id          TEXT PRIMARY KEY,
  first_name  TEXT NOT NULL,
  last_name   TEXT NOT NULL,
  -- null for adults
  age_group   TEXT CHECK (age_group IN ('U9', 'U10', 'U11', 'U12', 'U13', 'U14', 'U15', 'U16', 'U17')),
  account_id  TEXT REFERENCES account(id),  -- set when the person is the account holder
  created_at  TEXT NOT NULL
);

CREATE TABLE guardianship (
  account_id  TEXT NOT NULL REFERENCES account(id),
  person_id   TEXT NOT NULL REFERENCES person(id),
  created_at  TEXT NOT NULL,
  PRIMARY KEY (account_id, person_id)
);

CREATE TABLE event (
  id           TEXT PRIMARY KEY,
  kind         TEXT NOT NULL CHECK (kind IN ('junior_training', 'adult_training', 'match')),
  title        TEXT NOT NULL,
  starts_at    TEXT NOT NULL,
  price_pence  INTEGER NOT NULL CHECK (price_pence >= 0),
  created_by   TEXT NOT NULL REFERENCES account(id),
  created_at   TEXT NOT NULL
);

CREATE TABLE charge (
  id            TEXT PRIMARY KEY,
  person_id     TEXT NOT NULL REFERENCES person(id),
  event_id      TEXT REFERENCES event(id),
  amount_pence  INTEGER NOT NULL CHECK (amount_pence >= 0),
  created_at    TEXT NOT NULL,
  UNIQUE (person_id, event_id)              -- one charge per person per event
);

CREATE TABLE payment (
  id                 TEXT PRIMARY KEY,
  person_id          TEXT NOT NULL REFERENCES person(id),
  charge_id          TEXT REFERENCES charge(id),
  amount_pence       INTEGER NOT NULL CHECK (amount_pence >= 0),
  method             TEXT NOT NULL CHECK (method IN ('card', 'cash')),
  stripe_session_id  TEXT UNIQUE,           -- card payments only
  recorded_by        TEXT REFERENCES account(id),  -- cash payments: who marked it
  created_at         TEXT NOT NULL,
  CHECK ((method = 'card' AND stripe_session_id IS NOT NULL AND recorded_by IS NULL)
      OR (method = 'cash' AND stripe_session_id IS NULL AND recorded_by IS NOT NULL))
);

-- Every Stripe webhook event we have processed, so a repeat delivery is harmless.
CREATE TABLE stripe_event (
  id           TEXT PRIMARY KEY,            -- Stripe's event id
  type         TEXT NOT NULL,
  received_at  TEXT NOT NULL
);

-- Append-only record of role changes, cash marks and other sensitive actions.
CREATE TABLE audit_log (
  id          TEXT PRIMARY KEY,
  actor_id    TEXT NOT NULL REFERENCES account(id),
  action      TEXT NOT NULL,
  subject     TEXT NOT NULL,
  detail      TEXT,
  created_at  TEXT NOT NULL
);

CREATE INDEX charge_person ON charge(person_id);
CREATE INDEX payment_person ON payment(person_id);
CREATE INDEX event_starts ON event(starts_at);
CREATE INDEX audit_created ON audit_log(created_at);
