# icc-subs-api

Subs API: Rust on Cloudflare Workers with D1, Stripe webhooks and Play-Cricket sync, for
Ickleford Cricket Club. The plan and standards are in
[icc-subs-hq](https://github.com/samlarsen1/icc-subs-hq).

Status: sign-in, accounts with roles, children, training sessions that admins manage, card
and bank payments through Stripe Checkout, and cash marked by coaches.

## Getting started

```sh
rustup show                 # installs the toolchain and the wasm32 target
pre-commit install          # needs pre-commit 3.2 or later
npm ci                      # Cloudflare's local tools
cargo test --workspace      # the rules
npm run build && npm run test:e2e   # the built Worker, with invented Auth0 and Stripe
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

## Online payments on your machine

Nothing needs setting up in Stripe for each session. The API creates a payment page from the
session's price each time someone pays, and Stripe's webhook records the payment.

1. In a Stripe [sandbox](https://docs.stripe.com/sandboxes) used only for local development, copy
   the secret key (`sk_test_...`) into your `.env` as `STRIPE_SECRET_KEY`. Live keys are refused
   unless `STRIPE_MODE` is `live`.
2. Install the [Stripe CLI](https://docs.stripe.com/stripe-cli), run `stripe login` and choose the
   same sandbox.
3. Stripe cannot reach your machine, so leave this running to pass its webhooks on:

   ```sh
   stripe listen --events checkout.session.completed,checkout.session.expired,checkout.session.async_payment_succeeded,checkout.session.async_payment_failed \
     --forward-to localhost:8787/api/stripe/webhook
   ```

4. Copy the `whsec_...` it prints into your `.env` as `STRIPE_WEBHOOK_SECRET`, then run
   `npm run db:migrate` and `npm run dev`.
5. Pay in the app with card `4242 4242 4242 4242`, any future date and any CVC.

To pay by bank, also turn on Pay by Bank in the sandbox's payment method settings. The bank can
confirm after the payer is back in the app, so the payment shows as processing until then.

If someone manages to pay twice, both payments are kept. The extra one has no `charge_id`, and is
owed back.

## Deploying

`.github/workflows/deploy.yml` updates the test site whenever `main` changes, or by hand from the
Actions tab. It migrates the database, deploys, then checks the API answers. The app creates the
hostname, so on a new site deploy `icc-subs-app` first. After that, the app waits for the API.

Settings go in this repo's `staging` environment on GitHub (**Settings > Environments**):

| Name | Kind | What it is |
|---|---|---|
| `SITE_HOST` | Variable | The site's hostname, without `https://`. |
| `CLOUDFLARE_API_TOKEN` | Secret | Needs Workers Scripts and D1 edit, and Workers Routes edit and Zone read on the domain. |
| `CLOUDFLARE_ACCOUNT_ID` | Secret | |
| `AUTH0_DOMAIN`, `AUTH0_AUDIENCE` | Secret | As in `.env.example`. |
| `BOOTSTRAP_ADMIN_EMAILS` | Secret | As in `.env.example`. |
| `STRIPE_SECRET_KEY` | Secret | From a Stripe sandbox used only for the test site. |
| `STRIPE_WEBHOOK_SECRET` | Secret | From a webhook in that sandbox, below. |
| `BACKUP_BUCKET`, `GOOGLE_WORKLOAD_IDENTITY_PROVIDER` | Secret | For the nightly backup. See `BACKUPS.md`. |

In the test site's sandbox, add a webhook to `https://<SITE_HOST>/api/stripe/webhook` with the
events `checkout.session.completed`, `checkout.session.expired`,
`checkout.session.async_payment_succeeded` and `checkout.session.async_payment_failed`. Its signing secret is not the
one `stripe listen` prints.

The database is copied every night. `BACKUPS.md` says where, and how to restore it.

See `CLAUDE.md` for layout and rules.
