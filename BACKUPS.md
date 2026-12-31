# Backups

Every night at about 02:17 UTC, `.github/workflows/backup.yml` copies the test site's database to
`backups/` in its private Google Cloud Storage bucket in London. The live site is added when it
opens.

- Each copy is restored into memory and checked before it is stored.
- Copies are deleted after 14 days. Google can recover a deleted one for 7 more days, then it is
  gone for good.
- The workflow can add copies. It cannot read, replace or delete them, or see the Terraform state
  in the same bucket. No Google key is stored anywhere.
- Copies hold children's names and members' email addresses. Never put one in a repo, an issue or
  a chat, and delete it from your machine as soon as you have finished.

If a backup fails, GitHub emails whoever last changed the schedule. Nothing yet tells you if a night is
skipped altogether, so look at the Actions tab now and then.

## Setting it up

1. In `icc-subs-infra`, run `scripts/setup-state.sh <project-id>`. It prints two values.
2. Add them to this repo's `staging` environment on GitHub as the secrets `BACKUP_BUCKET` and
   `GOOGLE_WORKLOAD_IDENTITY_PROVIDER`.
3. Run the **backup** workflow by hand from the Actions tab.

## Going back a few hours or days

If the database is there but its contents are wrong, use Cloudflare's own history first. It can go
back to any minute in the last 7 days, or 30 on the paid plan. It replaces everything since then,
including payments, so note the time and check Stripe for payments made after it.

```sh
npx wrangler d1 time-travel info icc-subs-staging --timestamp=2027-01-07T18:00:00Z
npx wrangler d1 time-travel restore icc-subs-staging --timestamp=2027-01-07T18:00:00Z
```

## Getting a copy

You need to be signed in to Google as the owner of the bucket.

```sh
gcloud storage ls gs://<bucket>/backups/
gcloud storage cp gs://<bucket>/backups/<name>.sql.gz .
node scripts/check-backup.mjs <name>.sql.gz
gunzip <name>.sql.gz
```

## Practising

This uses a separate database, so it cannot harm the site.

```sh
npx wrangler d1 create icc-subs-restore-test
npx wrangler d1 execute icc-subs-restore-test --remote --file <name>.sql
npx wrangler d1 execute icc-subs-restore-test --remote \
  --command "SELECT (SELECT count(*) FROM account) AS accounts, (SELECT count(*) FROM payment) AS payments"
npx wrangler d1 delete icc-subs-restore-test
rm <name>.sql
```

Run the same `SELECT` on `icc-subs-staging` and compare. Practise before the live site opens.

## Restoring a copy to the site

Only when the database is lost, or Cloudflare's history does not go back far enough.

1. Turn off the **deploy** and **backup** workflows in the Actions tab. A deploy would fill the new
   database with empty tables, and the copy would then be refused.
2. If the old database still exists, export it first, then delete it in Cloudflare.
3. In `icc-subs-infra`, plan and apply that environment. Terraform creates an empty database with
   the same name.
4. Put the copy in: `npx wrangler d1 execute icc-subs-staging --remote --file <name>.sql`
5. Turn both workflows back on, and run **deploy**. It connects the API to the new database.
6. Compare the payments with Stripe, and add anything made after the copy was taken.
7. Delete the copies on your machine.
