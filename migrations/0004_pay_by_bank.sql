-- Pay by Bank, through Stripe like cards. The bank can confirm after the payer is back in Subs.

ALTER TABLE checkout ADD COLUMN method TEXT NOT NULL DEFAULT 'card'
  CHECK (method IN ('card', 'bank'));

-- 'processing': the payer has approved it, and an 'open' checkout is waiting for their bank.
-- 'failed': the money did not arrive, so the checkout is 'expired'.
ALTER TABLE checkout ADD COLUMN bank_state TEXT CHECK (bank_state IN ('processing', 'failed'));

-- The same table, also allowing 'bank'. SQLite cannot change a CHECK in place.
CREATE TABLE payment_new (
  id                 TEXT PRIMARY KEY,
  person_id          TEXT NOT NULL REFERENCES person(id),
  -- null when the charge was already paid, so the money is owed back
  charge_id          TEXT UNIQUE REFERENCES charge(id),
  amount_pence       INTEGER NOT NULL CHECK (amount_pence >= 0),
  method             TEXT NOT NULL CHECK (method IN ('card', 'bank', 'cash')),
  stripe_session_id  TEXT REFERENCES checkout(stripe_session_id),  -- card and bank payments only
  recorded_by        TEXT REFERENCES account(id),  -- cash payments: who marked it
  created_at         TEXT NOT NULL,
  UNIQUE (stripe_session_id, person_id),
  CHECK ((method IN ('card', 'bank') AND stripe_session_id IS NOT NULL AND recorded_by IS NULL)
      OR (method = 'cash' AND stripe_session_id IS NULL AND recorded_by IS NOT NULL))
);

INSERT INTO payment_new
  SELECT id, person_id, charge_id, amount_pence, method, stripe_session_id, recorded_by, created_at
  FROM payment;
DROP TABLE payment;
ALTER TABLE payment_new RENAME TO payment;
CREATE INDEX payment_person ON payment(person_id);
