-- Card payments through Stripe Checkout, for one or more people at once.

-- One attempt to pay by card. It holds the price at the time, so a later change to the event
-- cannot affect a payment already under way.
CREATE TABLE checkout (
  id                 TEXT PRIMARY KEY,
  account_id         TEXT NOT NULL REFERENCES account(id),
  event_id           TEXT NOT NULL REFERENCES event(id),
  amount_pence       INTEGER NOT NULL CHECK (amount_pence >= 0),  -- for each person
  stripe_session_id  TEXT UNIQUE,          -- null until Stripe has created it
  status             TEXT NOT NULL CHECK (status IN ('open', 'paid', 'expired')),
  created_at         TEXT NOT NULL,
  expires_at         TEXT NOT NULL
);

CREATE TABLE checkout_person (
  checkout_id  TEXT NOT NULL REFERENCES checkout(id),
  person_id    TEXT NOT NULL REFERENCES person(id),
  PRIMARY KEY (checkout_id, person_id)
);

CREATE INDEX checkout_event ON checkout(event_id);
CREATE INDEX checkout_person_person ON checkout_person(person_id);

-- One card payment can now cover several people, so a Stripe session appears once for each.
CREATE TABLE payment_new (
  id                 TEXT PRIMARY KEY,
  person_id          TEXT NOT NULL REFERENCES person(id),
  -- null when the charge was already paid, so the money is owed back
  charge_id          TEXT UNIQUE REFERENCES charge(id),
  amount_pence       INTEGER NOT NULL CHECK (amount_pence >= 0),
  method             TEXT NOT NULL CHECK (method IN ('card', 'cash')),
  stripe_session_id  TEXT REFERENCES checkout(stripe_session_id),  -- card payments only
  recorded_by        TEXT REFERENCES account(id),  -- cash payments: who marked it
  created_at         TEXT NOT NULL,
  UNIQUE (stripe_session_id, person_id),
  CHECK ((method = 'card' AND stripe_session_id IS NOT NULL AND recorded_by IS NULL)
      OR (method = 'cash' AND stripe_session_id IS NULL AND recorded_by IS NOT NULL))
);

INSERT INTO payment_new
  SELECT id, person_id, charge_id, amount_pence, method, stripe_session_id, recorded_by, created_at
  FROM payment;
DROP TABLE payment;
ALTER TABLE payment_new RENAME TO payment;
CREATE INDEX payment_person ON payment(person_id);
