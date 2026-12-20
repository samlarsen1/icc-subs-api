# Security

Subs handles payments and children's records for Ickleford Cricket Club.

## Reporting a problem

Please do not open a public issue for a security problem. Use GitHub's private
"Report a vulnerability" button on this repository's Security tab.

## Rules for this repository

- This repository is public. Never commit secrets, tokens, account IDs, member data or real
  fixtures. Test data must be invented.
- `.env` files are never committed. Only `.env.example` with placeholders.
- Card data never touches this code. Payments go through Stripe-hosted fields.
- Full standards: `icc-subs-hq/PLAN.md`, sections 7 to 9.
