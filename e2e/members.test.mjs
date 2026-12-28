import assert from 'node:assert/strict';
import { after, before, describe, it } from 'node:test';

import { start } from './worker.mjs';

// Invented people.
const person = (name) => ({ sub: `google|${name}`, email: `${name}@example.invalid`, name });
const admin = person('admin');
const coach = person('coach');
const treasurer = person('treasurer');

const api = {};
const get = (path, as) => api.call('GET', path, { as });
const enter = (code, as) => api.call('POST', '/me/club-code', { as, body: { code } });
const access = async (as) => (await get('/me', as)).body.access;
const newCode = async () => (await api.call('POST', '/club-code', { as: admin })).body.code;
const waitingIds = async () => (await get('/waiting-accounts', admin)).body.map(({ id }) => id);
const actions = async (action) =>
  (await api.db.prepare('SELECT * FROM audit_log WHERE action = ?').bind(action).all()).results;
/** As if this person's wait were over. */
const waitOver = (as) =>
  api.db
    .prepare("UPDATE account SET code_wait_until = '2020-01-01T00:00:00Z' WHERE email = ?")
    .bind(as.email)
    .run();
/** A code that is well formed, but not the club's. */
const wrong = (code) => (code.startsWith('2') ? '3' : '2') + code.slice(1);

before(async () => {
  Object.assign(api, await start({ approveEveryone: false }));
  for (const [as, role] of [[coach, 'coach'], [treasurer, 'treasurer']]) {
    const { id } = (await get('/me', as)).body;
    await api.db
      .prepare("INSERT INTO account_role VALUES (?, ?, NULL, '2026-01-01T00:00:00Z')")
      .bind(id, role)
      .run();
  }
});
after(() => api.stop?.());

describe('someone new', () => {
  it('waits, and can do nothing else', async () => {
    const stranger = person('stranger');
    assert.equal(await access(stranger), 'waiting');
    const child = { firstName: 'Arjun', lastName: 'Shah', ageGroup: 'U11' };
    for (const [method, path, body] of [
      ['GET', '/events'],
      ['GET', '/events?scope=all'],
      ['GET', '/children'],
      ['POST', '/children', child],
      ['PUT', '/children/x', child],
      ['DELETE', '/children/x'],
      ['GET', '/payments'],
      ['POST', '/checkout', { eventId: 'e', personIds: ['p'] }],
      ['GET', '/checkouts/x'],
      ['GET', '/events/x/payments'],
      ['POST', '/events/x/cash-payments', { personId: 'p' }],
      ['POST', '/events', {}],
      ['PUT', '/events/x', {}],
      ['DELETE', '/events/x'],
      ['GET', '/waiting-accounts'],
      ['PUT', '/accounts/x/approval'],
      ['GET', '/club-code'],
      ['POST', '/club-code'],
      ['DELETE', '/club-code'],
      ['GET', '/anything-new'],
      ['GET', '/me/'],
      ['GET', '//events'],
    ]) {
      const refused = await api.call(method, path, { as: stranger, body });
      assert.equal(refused.status, 403, `${method} ${path}`);
      assert.match(refused.body.title, /waiting for approval/);
    }
    assert.equal(await api.db.prepare('SELECT count(*) AS n FROM person').first('n'), 0);
  });

  it('does not wait if they have a role', async () => {
    for (const as of [admin, coach, treasurer]) assert.equal(await access(as), 'approved');
  });
});

describe('the club code', () => {
  it('lets someone in at once, however they type it', async () => {
    const code = await newCode();
    assert.match(code, /^[0-9A-Z]{4}-[0-9A-Z]{4}$/);
    const typed = [code, code.toLowerCase(), ` ${code.replace('-', ' ')} `, code.replace('-', '')];
    for (const [index, text] of typed.entries()) {
      const parent = person(`typed${index}`);
      assert.equal((await get('/events', parent)).status, 403);
      const joined = await enter(text, parent);
      assert.equal(joined.status, 200, text);
      assert.equal(joined.body.access, 'approved');
      assert.equal(await access(parent), 'approved');
      assert.equal((await get('/events', parent)).status, 200);
    }
    assert.equal((await actions('account.join_with_code')).length, typed.length);
  });

  it('makes each wrong code wait longer, without checking any code meanwhile', async () => {
    const code = await newCode();
    const guesser = person('guesser');
    let last = 0;
    for (let turn = 0; turn < 6; turn += 1) {
      const refused = await enter(wrong(code), guesser);
      assert.equal(refused.status, 400);
      const seconds = Number(refused.headers.get('retry-after'));
      assert.ok(seconds > last, `${seconds} after ${last}`);
      last = seconds;
      // Even the right code must wait.
      const early = await enter(code, guesser);
      assert.equal(early.status, 429);
      const left = Number(early.headers.get('retry-after'));
      assert.ok(left > 0 && left <= seconds);
      assert.equal(await access(guesser), 'waiting');
      await waitOver(guesser);
    }
    assert.equal(last, 3600);
    assert.equal((await enter(code, guesser)).status, 200);
  });

  it('checks only one of many guesses sent together', async () => {
    const code = await newCode();
    const guesser = person('hasty');
    await get('/me', guesser);
    const replies = await Promise.all(Array.from({ length: 10 }, () => enter(wrong(code), guesser)));
    assert.equal(replies.filter(({ status }) => status === 400).length, 1);
    assert.equal(replies.filter(({ status }) => status === 429).length, 9);
  });

  it('does not punish text that cannot be a code', async () => {
    const code = await newCode();
    const parent = person('slip');
    for (const text of ['', 'hello', `${code}9`]) {
      const refused = await enter(text, parent);
      assert.equal(refused.status, 400);
      assert.equal(refused.headers.get('retry-after'), null);
    }
    assert.equal((await enter(code, parent)).status, 200);
  });

  it('stops working when it is changed or cancelled, and keeps people who are in', async () => {
    const old = await newCode();
    const early = person('early');
    assert.equal((await enter(old, early)).status, 200);
    const current = await newCode();
    assert.notEqual(old, current);
    assert.equal((await get('/club-code', admin)).body.code, current);
    const late = person('late');
    assert.equal((await enter(old, late)).status, 400);
    await waitOver(late);

    assert.equal((await api.call('DELETE', '/club-code', { as: admin })).status, 204);
    assert.equal((await get('/club-code', admin)).status, 404);
    assert.equal((await api.call('DELETE', '/club-code', { as: admin })).status, 404);
    assert.equal((await enter(current, late)).status, 400);
    assert.equal((await get('/events', early)).status, 200);
  });

  it('is only for admins to see or change, and is never written to the log', async () => {
    const code = await newCode();
    const member = person('member');
    await enter(code, member);
    for (const as of [member, coach, treasurer]) {
      for (const method of ['GET', 'POST', 'DELETE']) {
        assert.equal((await api.call(method, '/club-code', { as })).status, 403, `${method} ${as.name}`);
      }
    }
    assert.equal((await get('/club-code', admin)).body.code, code);
    const log = JSON.stringify((await api.db.prepare('SELECT * FROM audit_log').all()).results);
    assert.ok(!log.includes(code) && !log.includes(code.replace('-', '')));
    assert.ok((await actions('club_code.create')).length > 0);
    assert.ok((await actions('club_code.cancel')).length > 0);
  });

  it('leaves one code when two admins change it together', async () => {
    await Promise.all([newCode(), newCode(), newCode()]);
    const active = await api.db
      .prepare('SELECT count(*) AS n FROM club_code WHERE active = 1')
      .first('n');
    assert.equal(active, 1);
  });
});

describe('approval', () => {
  it('lets a coach or admin see who is waiting, and let them in', async () => {
    for (const as of [coach, admin]) {
      const parent = person(`for-${as.name}`);
      const { id } = (await get('/me', parent)).body;
      const row = (await get('/waiting-accounts', as)).body.find((item) => item.id === id);
      assert.equal(row.displayName, parent.name);
      assert.equal(row.email, parent.email);
      const approve = () => api.call('PUT', `/accounts/${id}/approval`, { as });
      assert.equal((await approve()).status, 204);
      assert.equal((await approve()).status, 204);
      assert.ok(!(await waitingIds()).includes(id));
      assert.equal((await get('/events', parent)).status, 200);
      const entries = (await actions('account.approve')).filter(({ subject }) => subject === id);
      assert.equal(entries.length, 1);
    }
    assert.equal((await api.call('PUT', '/accounts/missing/approval', { as: admin })).status, 404);
  });

  it('is refused to everyone else', async () => {
    const member = person('ordinary');
    await enter(await newCode(), member);
    const { id } = (await get('/me', person('hopeful'))).body;
    for (const as of [member, treasurer]) {
      assert.equal((await get('/waiting-accounts', as)).status, 403);
      assert.equal((await api.call('PUT', `/accounts/${id}/approval`, { as })).status, 403);
    }
    assert.ok((await waitingIds()).includes(id));
  });

  it('never lists people who have a role', async () => {
    const ids = await waitingIds();
    for (const as of [admin, coach, treasurer]) {
      assert.ok(!ids.includes((await get('/me', as)).body.id));
    }
  });
});
