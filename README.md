# icc-subs-api

Subs API: Rust on Cloudflare Workers with D1, Stripe webhooks and Play-Cricket sync, for
Ickleford Cricket Club. The plan and standards are in
[icc-subs-hq](https://github.com/samlarsen1/icc-subs-hq).

Status: early build. A `/health` route, access token checks on every other path, Stripe
signature checks, the money and ledger rules with tests, and the first
database migration. No accounts, payments or storage code yet.

## Getting started

```sh
rustup show                 # installs the toolchain and the wasm32 target
pre-commit install          # needs pre-commit 3.2 or later
cargo test --workspace
```

See `CLAUDE.md` for layout and rules.
