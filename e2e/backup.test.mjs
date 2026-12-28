// The nightly backup, with stand-ins for Wrangler, GitHub and Google.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { chmodSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { gunzipSync } from 'node:zlib';

import { backupName, upload } from '../scripts/backup.mjs';
import { checkBackup } from '../scripts/check-backup.mjs';

const root = fileURLToPath(new URL('..', import.meta.url));
const folder = mkdtempSync(join(tmpdir(), 'subs-backup-test-'));
after(() => rmSync(folder, { recursive: true, force: true }));

const names = readdirSync(`${root}migrations`).sort();
const schema = names.map((name) => readFileSync(`${root}migrations/${name}`, 'utf8')).join('\n');
const applied = `CREATE TABLE d1_migrations (id INTEGER PRIMARY KEY, name TEXT);
${names.map((name) => `INSERT INTO d1_migrations (name) VALUES ('${name}');`).join('\n')}`;
// The first account was approved by the second, so it refers to a row that comes later.
const accounts = `
INSERT INTO account (id, auth_subject, email, display_name, created_at, approved_by) VALUES
  ('a1', 'x|1', 'one@example.invalid', 'O''Neil; Zoë', '2026-01-01', 'a2'),
  ('a2', 'x|2', 'two@example.invalid', 'Two', '2026-01-01', NULL);`;
const good = `PRAGMA defer_foreign_keys=TRUE;\n${applied}\n${schema}\n${accounts}`;

test('accepts a complete export', () => checkBackup(good));

test('refuses an export that would not restore, without quoting it', () => {
  const refused = [
    ['', /migrations/],
    [good.slice(0, -20), /does not restore/],
    [good.replace('CREATE TABLE club_code', 'CREATE TABLE other'), /no table: club_code/],
    [good.replace("'Two', '2026-01-01', NULL", "'Two', '2026-01-01', 'gone'"), /not restore|missing rows/],
    [good.replace(names[0], '../secret.sql'), /unexpected migration/],
  ];
  for (const [sql, reason] of refused) {
    assert.throws(
      () => checkBackup(sql),
      (error) => reason.test(error.message) && !/example\.invalid|secret/.test(error.message),
    );
  }
});

const LINK = 'https://storage.example.invalid/database.sql?signature=abc';

/** Runs the real script, with a stand-in for npx and for the network. */
function run(npx, settings = {}) {
  writeFileSync(join(folder, 'npx'), `#!/bin/sh\n${npx}\n`);
  chmodSync(join(folder, 'npx'), 0o755);
  writeFileSync(join(folder, 'export.sql'), good);
  writeFileSync(
    join(folder, 'network.mjs'),
    `import { createHash } from 'node:crypto';
import { writeFileSync } from 'node:fs';
globalThis.fetch = async (input, { headers, body } = {}) => {
  const url = new URL(input);
  if (url.host === 'github.example.invalid') {
    return Response.json({ value: 'identity for ' + url.searchParams.get('audience') });
  }
  if (url.host === 'sts.googleapis.com') {
    const ok = body.get('subject_token') === 'identity for https://iam.googleapis.com/projects/1/p';
    return ok ? Response.json({ access_token: 'google' }) : new Response('project 1', { status: 400 });
  }
  if (headers.authorization !== 'Bearer google') return new Response('bucket', { status: 403 });
  writeFileSync(${JSON.stringify(join(folder, 'stored'))}, body);
  writeFileSync(${JSON.stringify(join(folder, 'url'))}, url.href);
  return Response.json({ md5Hash: createHash('md5').update(body).digest('base64') });
};`,
  );
  return spawnSync(
    process.execPath,
    ['--import', join(folder, 'network.mjs'), `${root}scripts/backup.mjs`, 'staging'],
    {
      encoding: 'utf8',
      env: {
        PATH: `${folder}:${process.env.PATH}`,
        ACTIONS_ID_TOKEN_REQUEST_URL: 'https://github.example.invalid/token?v=1',
        ACTIONS_ID_TOKEN_REQUEST_TOKEN: 'request',
        BACKUP_BUCKET: 'a-bucket',
        GOOGLE_WORKLOAD_IDENTITY_PROVIDER: 'projects/1/p',
        CLOUDFLARE_ACCOUNT_ID: 'account',
        CLOUDFLARE_API_TOKEN: 'token',
        ...settings,
      },
    },
  );
}

test('stores a compressed copy, and keeps the download link out of the log', () => {
  // Wrangler's last argument is the file to write.
  const { status, stdout, stderr } = run(
    `for last; do :; done; cp "${folder}/export.sql" "$last"; echo "${LINK}"; echo "${LINK}" >&2`,
  );
  assert.equal(status, 0, stderr);
  assert.match(stdout, /^Stored backups\/[\dTZ-]+\.sql\.gz\./);
  assert.doesNotMatch(stdout + stderr, /signature|example\.invalid|a-bucket/);
  assert.equal(gunzipSync(readFileSync(join(folder, 'stored'))).toString(), good);
  const url = new URL(readFileSync(join(folder, 'url'), 'utf8'));
  assert.equal(url.pathname, '/upload/storage/v1/b/a-bucket/o');
  // Zero means that nothing may exist under that name yet.
  assert.equal(url.searchParams.get('ifGenerationMatch'), '0');
});

test('fails, without the link, when the export fails', () => {
  const { status, stdout, stderr } = run(`echo "${LINK}"; echo "No access, see ${LINK}" >&2; exit 1`);
  assert.equal(status, 1);
  assert.match(stderr, /the export failed\. No access/);
  assert.doesNotMatch(stdout + stderr, /signature/);
});

test('fails when a setting is missing or Google refuses', () => {
  const missing = run('exit 0', { BACKUP_BUCKET: '' });
  assert.equal(missing.status, 1);
  assert.match(missing.stderr, /not set for staging: BACKUP_BUCKET/);

  const refused = run(`for last; do :; done; cp "${folder}/export.sql" "$last"`, {
    GOOGLE_WORKLOAD_IDENTITY_PROVIDER: 'projects/2/p',
  });
  assert.equal(refused.status, 1);
  assert.match(refused.stderr, /Google sign-in answered 400\n$/);
});

test('fails when Google stored something else', async () => {
  const fetch = async () => Response.json({ md5Hash: 'different' });
  await assert.rejects(
    upload({ bucket: 'b', name: 'n', body: Buffer.from('x'), token: 't' }, fetch),
    /something other than/,
  );
});

test('names sort by date', () => {
  assert.equal(backupName(new Date('2027-01-07T02:17:05.123Z')), 'backups/2027-01-07T02-17-05Z.sql.gz');
});
