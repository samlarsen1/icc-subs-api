import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { after, before, describe, it } from 'node:test';

import { impostor, now, runSql, start, token } from './worker.mjs';

// Invented people.
const admin = { sub: 'google|admin', email: 'admin@example.invalid', name: 'Dan Marsh' };
const parent = { sub: 'google|parent', email: 'priya@example.invalid', name: 'Priya Shah' };

const session = {
  kind: 'junior_training',
  title: 'Example nets',
  startsAt: '2090-01-31T18:00:00Z',
  endsAt: '2090-01-31T19:00:00Z',
  venue: 'Example Sports Hall',
  pricePence: 600,
  status: 'draft',
};

const withWorker = (options) => {
  const context = {};
  before(async () => Object.assign(context, await start(options)));
  after(() => context.stop?.());
  return context;
};

describe('sign-in', () => {
  const api = withWorker();

  it('leaves only the health check open without a token', async () => {
    const health = await api.call('GET', '/health');
    assert.equal(health.body, 'ok');
    // The app's deploy reads this.
    assert.match(health.headers.get('subs-contract-version'), /^\d+\.\d+\.\d+$/);
    for (const path of ['/me', '/events', '/anything', '']) {
      const refused = await api.call('GET', path);
      assert.equal(refused.status, 401, path);
      assert.equal(refused.headers.get('www-authenticate'), 'Bearer');
      assert.equal(refused.headers.get('content-type'), 'application/problem+json');
    }
    assert.deepEqual(api.providerCalls, []);
  });

  it('refuses forged, expired and misdirected tokens', async () => {
    const bad = {
      forged: token(admin, impostor),
      expired: token({ ...admin, exp: now() - 600 }),
      misdirected: token({ ...admin, aud: 'another-app' }),
      nonsense: 'abc',
    };
    for (const [name, bearer] of Object.entries(bad)) {
      assert.equal((await api.call('GET', '/me', { bearer })).status, 401, name);
    }
  });

  it('answers 404 for an unknown path once signed in', async () => {
    assert.equal((await api.call('GET', '/anything', { as: parent })).status, 404);
  });
});

describe('when sign-in is not working', () => {
  const unset = withWorker({ settings: false });
  const down = withWorker({ providerUp: false });

  it('refuses everyone', async () => {
    assert.equal((await unset.call('GET', '/me', { as: admin })).status, 503);
    assert.equal((await down.call('GET', '/me', { as: admin })).status, 503);
  });
});

describe('GET /me', () => {
  const api = withWorker();

  it('creates one account, however often it is called', async () => {
    const replies = await Promise.all([1, 2, 3].map(() => api.call('GET', '/me', { as: parent })));
    for (const { status, body } of replies) {
      assert.equal(status, 200);
      assert.deepEqual(body, {
        id: replies[0].body.id,
        displayName: 'Priya Shah',
        roles: [],
        access: 'approved',
      });
    }
    assert.equal(await api.db.prepare('SELECT count(*) AS n FROM account').first('n'), 1);
  });

  it('reaches the same account by another sign-in with the same verified email', async () => {
    const first = await api.call('GET', '/me', { as: parent });
    const byCode = { sub: 'email|parent', email: 'Priya@Example.invalid', name: 'priya@example.invalid' };
    assert.deepEqual((await api.call('GET', '/me', { as: byCode })).body, first.body);
  });

  it('never reaches an account through an unverified email', async () => {
    const claims = { sub: 'facebook|attacker', email_verified: false };
    const bearer = token({ ...claims, 'https://example.invalid/email': parent.email });
    const refused = await api.call('GET', '/me', { bearer });
    assert.equal(refused.status, 403);
    assert.match(refused.body.title, /not verified/);
  });

  it('gives different people different accounts', async () => {
    const other = { sub: 'google|other', email: 'other@example.invalid' };
    const [a, b] = [await api.call('GET', '/me', { as: parent }), await api.call('GET', '/me', { as: other })];
    assert.notEqual(a.body.id, b.body.id);
    assert.equal(b.body.displayName, 'other');
  });

  it('makes only the listed people admins, and records it once', async () => {
    assert.deepEqual((await api.call('GET', '/me', { as: admin })).body.roles, ['admin']);
    assert.deepEqual((await api.call('GET', '/me', { as: admin })).body.roles, ['admin']);
    assert.deepEqual((await api.call('GET', '/me', { as: parent })).body.roles, []);
    const entries = await api.db
      .prepare("SELECT count(*) AS n FROM audit_log WHERE action = 'role.bootstrap_admin'")
      .first('n');
    assert.equal(entries, 1);
  });
});

describe('training sessions', () => {
  const api = withWorker();
  const add = async (changes) => {
    const reply = await api.call('POST', '/events', { as: admin, body: { ...session, ...changes } });
    assert.equal(reply.status, 201);
    return reply.body;
  };
  const listed = async (as, query = '') =>
    (await api.call('GET', `/events${query}`, { as })).body.map((event) => event.id);

  it('refuses every change by someone who is not an admin', async () => {
    const { id } = await add();
    const attempts = [
      ['POST', '/events', session],
      ['PUT', `/events/${id}`, { ...session, title: 'Changed' }],
      ['DELETE', `/events/${id}`],
      ['GET', '/events?scope=all'],
    ];
    for (const [method, path, body] of attempts) {
      assert.equal((await api.call(method, path, { as: parent, body })).status, 403, `${method} ${path}`);
    }
    const kept = (await api.call('GET', '/events?scope=all', { as: admin })).body;
    assert.deepEqual(kept.find((event) => event.id === id), { id, ...session });
  });

  it('shows members only published sessions that have not finished', async () => {
    const draft = await add();
    const published = await add({ status: 'published' });
    const past = await add({
      status: 'published',
      startsAt: '2020-01-31T18:00:00Z',
      endsAt: '2020-01-31T19:00:00Z',
    });
    const seen = await listed(parent);
    assert.ok(seen.includes(published.id));
    assert.ok(!seen.includes(draft.id) && !seen.includes(past.id));
    const all = await listed(admin, '?scope=all');
    for (const { id } of [draft, published, past]) assert.ok(all.includes(id));
    assert.equal((await api.call('GET', '/events?scope=drafts', { as: admin })).status, 400);
  });

  it('changes a session, and can clear its end and venue', async () => {
    const { id } = await add();
    const { endsAt, venue, ...rest } = session;
    const body = { ...rest, title: 'Moved', pricePence: 550, status: 'published' };
    const reply = await api.call('PUT', `/events/${id}`, { as: admin, body });
    assert.equal(reply.status, 200);
    assert.deepEqual(reply.body, { id, ...body });
    const stored = (await api.call('GET', '/events', { as: parent })).body;
    assert.deepEqual(stored.find((event) => event.id === id), { id, ...body });
  });

  it('explains what is wrong with bad details', async () => {
    const bad = [{ title: ' ' }, { pricePence: -1 }, { endsAt: session.startsAt }, { kind: 'match' }];
    for (const changes of bad) {
      const reply = await api.call('POST', '/events', { as: admin, body: { ...session, ...changes } });
      assert.equal(reply.status, 400, JSON.stringify(changes));
      assert.ok(reply.body.detail);
    }
  });

  it('treats SQL in the details as text', async () => {
    const title = "'); DROP TABLE event; --";
    assert.equal((await add({ title })).title, title);
    assert.ok((await listed(admin, '?scope=all')).length > 0);
  });

  it('deletes a session, once, and keeps an audit trail', async () => {
    const { id } = await add();
    assert.equal((await api.call('DELETE', `/events/${id}`, { as: admin })).status, 204);
    assert.equal((await api.call('DELETE', `/events/${id}`, { as: admin })).status, 404);
    assert.equal((await api.call('PUT', `/events/${id}`, { as: admin, body: session })).status, 404);
    const { results } = await api.db
      .prepare('SELECT action FROM audit_log WHERE subject = ? ORDER BY rowid')
      .bind(id)
      .all();
    assert.deepEqual(results.map((row) => row.action), ['event.create', 'event.delete']);
  });

  it('protects a session once someone has been charged for it', async () => {
    const { id } = await add({ status: 'published' });
    await api.db.batch([
      api.db.prepare(
        "INSERT INTO person (id, first_name, last_name, age_group, created_at) VALUES ('p1', 'Arjun', 'Shah', 'U11', '2026-01-01T00:00:00Z')",
      ),
      api.db
        .prepare("INSERT INTO charge VALUES ('c1', 'p1', ?, 600, '2026-01-01T00:00:00Z')")
        .bind(id),
    ]);
    assert.equal((await api.call('DELETE', `/events/${id}`, { as: admin })).status, 409);
    assert.equal((await api.call('PUT', `/events/${id}`, { as: admin, body: session })).status, 409);
    const body = { ...session, status: 'published', venue: 'Another Hall' };
    assert.equal((await api.call('PUT', `/events/${id}`, { as: admin, body })).status, 200);
  });
});

describe('children', () => {
  const api = withWorker();
  const arjun = { firstName: 'Arjun', lastName: 'Shah', ageGroup: 'U11' };
  const add = async (as = parent) => (await api.call('POST', '/children', { as, body: arjun })).body;
  const list = async (as = parent) => (await api.call('GET', '/children', { as })).body;

  it('adds, corrects and deletes a child', async () => {
    const added = await api.call('POST', '/children', { as: parent, body: arjun });
    assert.equal(added.status, 201);
    const { id } = added.body;
    assert.deepEqual(added.body, { id, ...arjun });
    const body = { firstName: 'Arjan', lastName: 'Shah', ageGroup: 'U12' };
    const changed = await api.call('PUT', `/children/${id}`, { as: parent, body });
    assert.equal(changed.status, 200);
    assert.deepEqual(await list(), [{ id, ...body }]);
    assert.equal((await api.call('DELETE', `/children/${id}`, { as: parent })).status, 204);
    assert.deepEqual(await list(), []);
    assert.equal((await api.call('DELETE', `/children/${id}`, { as: parent })).status, 404);
  });

  it("hides one family's children from everyone else, admins included", async () => {
    const { id } = await add();
    const other = { sub: 'google|other', email: 'other@example.invalid' };
    for (const as of [other, admin]) {
      assert.deepEqual(await list(as), []);
      assert.equal((await api.call('PUT', `/children/${id}`, { as, body: arjun })).status, 404);
      assert.equal((await api.call('DELETE', `/children/${id}`, { as })).status, 404);
    }
    assert.deepEqual((await list()).find((child) => child.id === id), { id, ...arjun });
  });

  it('refuses bad details, and any detail we do not keep', async () => {
    const bad = [{ firstName: ' ' }, { ageGroup: 'U18' }, { dateOfBirth: '2016-01-01' }];
    for (const changes of bad) {
      const body = { ...arjun, ...changes };
      const reply = await api.call('POST', '/children', { as: parent, body });
      assert.equal(reply.status, 400, JSON.stringify(changes));
    }
  });

  it('keeps a child who has a payment or a charge, but still allows corrections', async () => {
    const [paid, charged] = [await add(), await add()];
    const at = '2026-01-01T00:00:00Z';
    await api.db.batch([
      api.db
        .prepare("INSERT INTO payment SELECT 'pay1', ?, NULL, 600, 'cash', NULL, id, ? FROM account LIMIT 1")
        .bind(paid.id, at),
      api.db.prepare("INSERT INTO charge VALUES ('c1', ?, NULL, 600, ?)").bind(charged.id, at),
    ]);
    for (const { id } of [paid, charged]) {
      assert.equal((await api.call('DELETE', `/children/${id}`, { as: parent })).status, 409);
      const body = { ...arjun, firstName: 'Arjan' };
      assert.equal((await api.call('PUT', `/children/${id}`, { as: parent, body })).status, 200);
    }
  });

  it("never puts a child's name in the audit log", async () => {
    const { results } = await api.db.prepare('SELECT * FROM audit_log').all();
    assert.ok(results.some((row) => row.action === 'child.delete'));
    assert.ok(!JSON.stringify(results).match(/Arj|Shah/));
  });
});

describe('the example session', () => {
  const api = withWorker();
  const seed = () => runSql(api.db, 'seeds/example-draft-session.sql');

  it('is a draft that an admin can delete, added once an admin exists', async () => {
    const all = async () => (await api.call('GET', '/events?scope=all', { as: admin })).body;
    await seed();
    assert.deepEqual(await all(), []); // this call also creates the admin
    await seed();
    await seed();
    const [example, ...others] = await all();
    assert.deepEqual(others, []);
    assert.equal(example.status, 'draft');
    assert.ok(Date.parse(example.startsAt) > Date.now());
    assert.equal((await api.call('DELETE', `/events/${example.id}`, { as: admin })).status, 204);
    assert.deepEqual(await all(), []);
  });
});

describe('the Auth0 Action', () => {
  const source = readFileSync(new URL('../auth0/add-verified-email.js', import.meta.url), 'utf8');
  const claimsFor = async (event) => {
    const [exports, claims] = [{}, {}];
    new Function('exports', source)(exports);
    const accessToken = { setCustomClaim: (name, value) => (claims[name] = value) };
    await exports.onExecutePostLogin(event, { accessToken });
    return claims;
  };
  const resource_server = { identifier: 'https://api.example.invalid' };

  it('passes on a verified email only', async () => {
    const user = { email: 'priya@example.invalid', email_verified: true, name: 'Priya Shah' };
    assert.deepEqual(await claimsFor({ resource_server, user }), {
      'https://icc-subs/verified_email': 'priya@example.invalid',
      'https://icc-subs/name': 'Priya Shah',
    });
    for (const email_verified of [false, undefined, 'true']) {
      const claims = await claimsFor({ resource_server, user: { ...user, email_verified } });
      assert.equal(claims['https://icc-subs/verified_email'], undefined);
    }
    assert.deepEqual(await claimsFor({ user }), {});
  });
});
