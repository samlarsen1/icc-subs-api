// Writes what `wrangler deploy` needs for one environment, from environment variables, so that
// no host, account or database id is committed. Run by .github/workflows/deploy.yml.
//
//   node scripts/deploy-config.mjs <staging|production> <secrets file to write>
import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const SECRETS = [
  'AUTH0_DOMAIN',
  'AUTH0_AUDIENCE',
  'BOOTSTRAP_ADMIN_EMAILS',
  'STRIPE_SECRET_KEY',
  'STRIPE_WEBHOOK_SECRET',
];
const worker = fileURLToPath(new URL('../crates/subs-worker/', import.meta.url));

const fail = (message) => {
  console.error(`error: ${message}`);
  process.exit(1);
};

const [environment, secretsFile] = process.argv.slice(2);
if (!['staging', 'production'].includes(environment) || !secretsFile) {
  fail('usage: deploy-config.mjs <staging|production> <secrets file to write>');
}
const missing = ['SITE_HOST', ...SECRETS].filter((name) => !process.env[name]?.trim());
if (missing.length > 0) fail(`not set in the ${environment} environment: ${missing.join(', ')}`);

const host = process.env.SITE_HOST.trim();
if (!/^[a-z0-9-]+(\.[a-z0-9-]+)+$/.test(host)) fail('SITE_HOST must be a bare hostname');

const databaseName = `icc-subs-${environment}`;
/** D1_DATABASE_ID is only for trying this out without a Cloudflare account. */
const databaseId =
  process.env.D1_DATABASE_ID ??
  JSON.parse(
    execFileSync('npx', ['wrangler', 'd1', 'info', databaseName, '--json'], { encoding: 'utf8' }),
  ).uuid;
if (!databaseId) fail(`no database called ${databaseName}`);

// The compatibility date stays in wrangler.toml, so development and deployment match.
const date = /^compatibility_date = "(.+)"$/m.exec(readFileSync(`${worker}wrangler.toml`, 'utf8'));
if (!date) fail('no compatibility_date in wrangler.toml');

const config = {
  name: `icc-subs-api-${environment}`,
  main: 'build/worker/shim.mjs',
  compatibility_date: date[1],
  // One address only: the app's host, with the API under /api.
  workers_dev: false,
  preview_urls: false,
  routes: [`${host}/api/*`],
  d1_databases: [
    {
      binding: 'DB',
      database_name: databaseName,
      database_id: databaseId,
      migrations_dir: '../../migrations',
    },
  ],
  vars: {
    APP_URL: `https://${host}`,
    STRIPE_MODE: environment === 'production' ? 'live' : 'test',
  },
  observability: { enabled: true },
};
writeFileSync(`${worker}wrangler.deploy.json`, `${JSON.stringify(config, null, 2)}\n`);
writeFileSync(
  secretsFile,
  JSON.stringify(Object.fromEntries(SECRETS.map((name) => [name, process.env[name].trim()]))),
  { mode: 0o600 },
);
