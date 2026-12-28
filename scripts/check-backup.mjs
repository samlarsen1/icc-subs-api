// Proves that an exported database can be restored, by restoring it into memory.
//
//   node scripts/check-backup.mjs <file.sql or file.sql.gz>
import { readFileSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import { fileURLToPath } from 'node:url';
import { gunzipSync } from 'node:zlib';

const migrations = new URL('../migrations/', import.meta.url);

const tables = (db) =>
  db
    .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")
    .all()
    .map((row) => row.name);

/** Throws if the SQL would not restore to a complete, consistent database. Never quotes the data. */
export function checkBackup(sql) {
  const restored = new DatabaseSync(':memory:');
  const expected = new DatabaseSync(':memory:');
  try {
    try {
      // One transaction, as D1 does it, so that rows may refer to rows that come later.
      restored.exec(`BEGIN;\n${sql}\n;COMMIT;`);
    } catch {
      throw new Error('the export does not restore: its SQL was refused');
    }
    if (restored.prepare('PRAGMA integrity_check').get().integrity_check !== 'ok') {
      throw new Error('the restored database is damaged');
    }
    if (restored.prepare('PRAGMA foreign_key_check').all().length > 0) {
      throw new Error('the restored database has rows that refer to missing rows');
    }

    const found = new Set(tables(restored));
    const applied = found.has('d1_migrations')
      ? restored.prepare('SELECT name FROM d1_migrations ORDER BY id').all()
      : [];
    if (applied.length === 0) throw new Error('the export does not say which migrations it has');
    // Only the migrations it says it has: the code can be ahead of the database during a deploy.
    for (const { name } of applied) {
      if (!/^\w+\.sql$/.test(name)) throw new Error('the export names an unexpected migration');
      expected.exec(readFileSync(new URL(name, migrations), 'utf8'));
    }
    const missing = tables(expected).filter((name) => !found.has(name));
    if (missing.length > 0) throw new Error(`the export has no table: ${missing.join(', ')}`);
  } finally {
    restored.close();
    expected.close();
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const [path] = process.argv.slice(2);
  if (!path) {
    console.error('usage: check-backup.mjs <file.sql or file.sql.gz>');
    process.exit(1);
  }
  try {
    const file = readFileSync(path);
    checkBackup((path.endsWith('.gz') ? gunzipSync(file) : file).toString('utf8'));
    console.log('This backup restores to a complete database.');
  } catch (error) {
    console.error(`error: ${error.message}`);
    process.exit(1);
  }
}
