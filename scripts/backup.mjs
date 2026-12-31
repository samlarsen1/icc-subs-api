// Copies one environment's database to its private Google bucket. BACKUPS.md explains it.
// Run by .github/workflows/backup.yml.
//
//   node scripts/backup.mjs <staging|production>
//
// The workflow's log is public, so nothing here may print the data, or Wrangler's own output:
// that includes a link from which anyone could download the whole database.
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { gzipSync } from 'node:zlib';

import { checkBackup } from './check-backup.mjs';

const SETTINGS = [
  'BACKUP_BUCKET',
  'GOOGLE_WORKLOAD_IDENTITY_PROVIDER',
  'CLOUDFLARE_ACCOUNT_ID',
  'CLOUDFLARE_API_TOKEN',
];

/** Wrangler's errors, without links and without colours. */
export const withoutLinks = (text) =>
  text.replace(/\u001b\[[0-9;]*m/g, '').replace(/\w+:\/\/\S+/g, '(link removed)');

function exportDatabase(name) {
  const folder = mkdtempSync(join(tmpdir(), 'subs-backup-'));
  try {
    const file = join(folder, 'database.sql');
    const args = ['wrangler', 'd1', 'export', name, '--remote', '--skip-confirmation', '--output', file];
    const { status, stderr } = spawnSync('npx', args, { encoding: 'utf8', timeout: 600_000 });
    if (status !== 0) throw new Error(`the export failed. ${withoutLinks(stderr ?? '').trim()}`);
    return readFileSync(file, 'utf8');
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
}

async function answer(response, what) {
  // Google's replies can name the project or bucket, so only the status is shown.
  if (!response.ok) throw new Error(`${what} answered ${response.status}`);
  return response.json();
}

/** Swaps this workflow run's own identity for a Google token, so that no key is ever stored. */
export async function googleToken(env, fetch = globalThis.fetch) {
  const provider = env.GOOGLE_WORKLOAD_IDENTITY_PROVIDER.trim();
  if (!env.ACTIONS_ID_TOKEN_REQUEST_URL) throw new Error('this only runs in GitHub Actions');
  const url = new URL(env.ACTIONS_ID_TOKEN_REQUEST_URL);
  url.searchParams.set('audience', `https://iam.googleapis.com/${provider}`);
  const headers = { authorization: `Bearer ${env.ACTIONS_ID_TOKEN_REQUEST_TOKEN}` };
  const identity = await answer(await fetch(url, { headers }), 'GitHub sign-in');
  const body = new URLSearchParams({
    grant_type: 'urn:ietf:params:oauth:grant-type:token-exchange',
    requested_token_type: 'urn:ietf:params:oauth:token-type:access_token',
    subject_token_type: 'urn:ietf:params:oauth:token-type:jwt',
    scope: 'https://www.googleapis.com/auth/devstorage.read_write',
    audience: `//iam.googleapis.com/${provider}`,
    subject_token: identity.value,
  });
  const request = { method: 'POST', body };
  const token = await answer(await fetch('https://sts.googleapis.com/v1/token', request), 'Google sign-in');
  return token.access_token;
}

/** Stores the copy under a new name, and checks that Google received exactly what was sent. */
export async function upload({ bucket, name, body, token }, fetch = globalThis.fetch) {
  const url = new URL(
    `https://storage.googleapis.com/upload/storage/v1/b/${encodeURIComponent(bucket)}/o`,
  );
  url.search = new URLSearchParams({ uploadType: 'media', name, ifGenerationMatch: '0' });
  const headers = { authorization: `Bearer ${token}`, 'content-type': 'application/gzip' };
  const stored = await answer(await fetch(url, { method: 'POST', headers, body }), 'Google storage');
  if (stored.md5Hash !== createHash('md5').update(body).digest('base64')) {
    throw new Error('Google stored something other than what was sent');
  }
}

/** For example backups/2027-01-07T02-17-05Z.sql.gz, so that names sort by date. */
export const backupName = (date) =>
  `backups/${date.toISOString().slice(0, 19).replaceAll(':', '-')}Z.sql.gz`;

async function main() {
  const [environment] = process.argv.slice(2);
  if (!['staging', 'production'].includes(environment)) {
    throw new Error('usage: backup.mjs <staging|production>');
  }
  const missing = SETTINGS.filter((name) => !process.env[name]?.trim());
  if (missing.length > 0) throw new Error(`not set for ${environment}: ${missing.join(', ')}`);

  const sql = exportDatabase(`icc-subs-${environment}`);
  checkBackup(sql);
  const name = backupName(new Date());
  const token = await googleToken(process.env);
  await upload({ bucket: process.env.BACKUP_BUCKET.trim(), name, body: gzipSync(sql), token });
  console.log(`Stored ${name}. It restores to a complete database.`);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  main().catch((error) => {
    console.error(`error: ${error.message}`);
    process.exitCode = 1;
  });
}
