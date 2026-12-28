# icc-subs-api

Rust API for Subs on Cloudflare Workers. Plan and standards: `../icc-subs-hq/PLAN.md`.

## Layout

- `crates/subs-domain`: pure business rules (money, ledger). No I/O. Tested natively.
- `crates/subs-worker`: the Worker. Routing, auth, D1, Stripe webhooks. Keep it thin.
- `migrations/`: numbered, forward-only D1 migrations.
- `seeds/`: invented example data, for an admin to delete in the app.
- `e2e/`: tests of the built Worker in Cloudflare's local runtime.
- `scripts/backup.mjs`: the nightly database backup. `BACKUPS.md` explains it and how to restore.
- `auth0/`: the Action that adds the verified email to access tokens.

## Commands

- `cargo test --workspace`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo build -p subs-worker --target wasm32-unknown-unknown --release`
- `npm run build && npm run test:e2e`

## Rules

- No `unwrap`, `expect`, `panic!` or `unsafe` outside tests (enforced by lints).
- Money is `subs_domain::money::Pence`. Never floats.
- New business rules go in `subs-domain` with tests first.
- Every endpoint needs a test that a different user is refused.
- Never call live Stripe, Auth0 or Play-Cricket from tests. Never read or write `.env`.
- The API shape is defined in `icc-subs-contract/openapi.yaml`. Change it there first,
  then `CONTRACT_VERSION` in `subs-worker/src/lib.rs`.
- Every change must also work with the app that is live now, and every migration with the API that
  is live now. Add first, and remove in a later release.
- Public repo: no secrets, account IDs or real member data, including in tests.
- Real session dates, times and venues live only in the database, never in this repo.
