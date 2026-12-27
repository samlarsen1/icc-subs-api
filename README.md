# icc-subs-api

Subs API: Rust on Cloudflare Workers with D1, Stripe webhooks and Play-Cricket sync, for
Ickleford Cricket Club. The plan and standards are in
[icc-subs-hq](https://github.com/samlarsen1/icc-subs-hq).

Status: sign-in, accounts with roles, children, and training sessions that admins manage.
Payments and the Stripe webhook are not built yet.

## Getting started

```sh
rustup show                 # installs the toolchain and the wasm32 target
pre-commit install          # needs pre-commit 3.2 or later
npm ci                      # Cloudflare's local tools
cargo test --workspace      # the rules
npm run build && npm run test:e2e   # the built Worker, with an invented sign-in provider
```

## Running it on your machine

Copy the Auth0 settings and `BOOTSTRAP_ADMIN_EMAILS` from `.env.example` into your own `.env`,
and set up the Auth0 Action in `auth0/README.md`. Then:

```sh
npm run db:migrate          # creates the local database
npm run dev                 # http://localhost:8787/api/health
```

With `EXPO_PUBLIC_API_URL=/api` in `icc-subs-app/.env`, `npm run web` there uses this API.

`npm run db:seed-example` adds one invented draft session to edit or delete in the app. It
belongs to the first admin, so sign in to the app as an admin first.

See `CLAUDE.md` for layout and rules.
