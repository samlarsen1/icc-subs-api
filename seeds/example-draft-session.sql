-- Adds one invented training session, as a draft, for an admin to edit or delete in the app.
-- It belongs to the first admin, so nothing is added until an admin has signed in.
-- Running it again changes nothing while the example is still there.
INSERT INTO event
  (id, kind, title, starts_at, ends_at, venue, price_pence, status, created_by, created_at)
SELECT
  'example-draft-session',
  'junior_training',
  'Example nets session',
  strftime('%Y-%m-%dT18:00:00Z', 'now', '+30 days'),
  strftime('%Y-%m-%dT19:00:00Z', 'now', '+30 days'),
  'Example Sports Hall',
  600,
  'draft',
  account_id,
  strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
FROM account_role
WHERE role = 'admin'
ORDER BY granted_at
LIMIT 1
ON CONFLICT (id) DO NOTHING;
