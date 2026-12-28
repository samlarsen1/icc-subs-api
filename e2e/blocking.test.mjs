import assert from 'node:assert/strict';
import { after, before, describe, it } from 'node:test';

import { webhook } from './stripe.mjs';
import { start } from './worker.mjs';

// Invented people.
const person = (name) => ({ sub: `google|${name}`, email: `${name}@example.invalid`, name });
const admin = person('admin');
const second = person('second');
const coach = person('coach');
const treasurer = person('treasurer');

const api = {};
const get = (path, as) => api.call('GET', path, { as });
const idOf = async (as) => (await get('/me', as)).body.id;
const block = (id, as = admin) => api.call('PUT', `/accounts/${id}/block`, { as });
const unblock = (id, as = admin) => api.call('DELETE', `/accounts/${id}/block`, { as });
const listed = async (id) => (await get('/accounts', admin)).body.find((row) => row.id === id);
const entries = async (id) => {
  const rows = await api.db
    .prepare('SELECT actor_id, action FROM audit_log WHERE subject = ? ORDER BY rowid')
    .bind(id)
    .all();
  return rows.results;
};
const giveRole = (id, role) =>
  api.db
    .prepare("INSERT INTO account_role VALUES (?, ?, NULL, '2026-01-01T00:00:00Z')")
    .bind(id, role)
    .run();
const letIn = (id) => api.call('PUT', `/accounts/${id}/approval`, { as: admin });
const addEvent = async () => {
  const body = {
    kind: 'junior_training',
    title: 'Example nets',
    startsAt: '2090-01-31T18:00:00Z',
    pricePence: 600,
    status: 'published',
  };
  return (await api.call('POST', '/events', { as: admin, body })).body.id;
};
const addChild = async (as, firstName) => {
  const body = { firstName, lastName: 'Shah', ageGroup: 'U11' };
  return (await api.call('POST', '/children', { as, body })).body.id;
};
/** A member with a child, and an open payment page. */
const paying = async (name) => {
  const as = person(name);
  const id = await idOf(as);
  await letIn(id);
  const childId = await addChild(as, name);
  const eventId = await addEvent();
  const body = { eventId, personIds: [childId] };
  const checkoutId = (await api.call('POST', '/checkout', { as, body })).body.id;
  const session = [...api.stripe.sessions.values()].find(
    (item) => item.fields.client_reference_id === checkoutId,
  );
  return { as, id, childId, eventId, checkoutId, session };
};
const onPaidList = async (eventId, childId) =>
  (await get(`/events/${eventId}/payments`, coach)).body.find((row) => row.person.id === childId);

before(async () => {
  Object.assign(api, await start({ approveEveryone: false }));
  for (const [as, role] of [[second, 'admin'], [coach, 'coach'], [treasurer, 'treasurer']]) {
    await giveRole(await idOf(as), role);
  }
});
after(() => api.stop?.());

describe('blocking', () => {
  it('stops an account at once, for every request, until it is unblocked', async () => {
    const parent = person('parent');
    const id = await idOf(parent);
    await letIn(id);
    assert.equal((await get('/events', parent)).status, 200);

    assert.equal((await block(id)).status, 204);
    assert.equal((await block(id)).status, 204);
    for (const [method, path] of [
      ['GET', '/me'],
      ['POST', '/me/club-code'],
      ['GET', '/events'],
      ['GET', '/children'],
      ['POST', '/children'],
      ['GET', '/payments'],
      ['POST', '/checkout'],
      ['DELETE', `/accounts/${id}/block`],
      ['GET', '/anything-new'],
    ]) {
      const refused = await api.call(method, path, { as: parent, body: method === 'POST' ? {} : undefined });
      assert.equal(refused.status, 403, `${method} ${path}`);
      assert.equal(refused.body.title, 'Your account is blocked');
    }
    assert.equal((await listed(id)).access, 'blocked');

    assert.equal((await unblock(id)).status, 204);
    assert.equal((await unblock(id)).status, 204);
    assert.equal((await get('/events', parent)).status, 200);
    const adminId = await idOf(admin);
    assert.deepEqual(await entries(id), [
      { actor_id: adminId, action: 'account.approve' },
      { actor_id: adminId, action: 'account.block' },
      { actor_id: adminId, action: 'account.unblock' },
    ]);
  });

  it('cannot be got round by signing in another way, or with the club code', async () => {
    const parent = person('returning');
    const id = await idOf(parent);
    await block(id);
    const { code } = (await api.call('POST', '/club-code', { as: admin })).body;
    for (const as of [parent, { ...parent, sub: 'email|returning' }]) {
      assert.equal((await get('/me', as)).status, 403);
      assert.equal((await api.call('POST', '/me/club-code', { as, body: { code } })).status, 403);
    }
    assert.equal((await get('/accounts', admin)).body.filter((row) => row.email === parent.email).length, 1);
  });

  it('takes someone off the waiting list, and stops a coach letting them in', async () => {
    const id = await idOf(person('unwanted'));
    const waiting = async () => (await get('/waiting-accounts', coach)).body.map((row) => row.id);
    assert.ok((await waiting()).includes(id));
    await block(id);
    assert.ok(!(await waiting()).includes(id));
    assert.equal((await api.call('PUT', `/accounts/${id}/approval`, { as: coach })).status, 404);
    // They go back to waiting, not straight in.
    await unblock(id);
    assert.ok((await waiting()).includes(id));
  });

  it('stops people with a role too, and gives it back if they are unblocked', async () => {
    const helper = person('helper');
    const id = await idOf(helper);
    await giveRole(id, 'coach');
    await block(id);
    assert.equal((await get('/waiting-accounts', helper)).status, 403);
    await unblock(id);
    assert.deepEqual((await get('/me', helper)).body.roles, ['coach']);
  });

  it('is only for admins', async () => {
    const parent = person('ordinary');
    await letIn(await idOf(parent));
    const target = await idOf(person('target'));
    for (const as of [parent, coach, treasurer]) {
      assert.equal((await get('/accounts', as)).status, 403, as.name);
      assert.equal((await block(target, as)).status, 403, as.name);
      assert.equal((await unblock(target, as)).status, 403, as.name);
    }
    assert.equal((await listed(target)).access, 'waiting');
    assert.equal((await block('missing')).status, 404);
    assert.equal((await unblock('missing')).status, 404);
  });

  it('always leaves an admin', async () => {
    const [first, other] = [await idOf(admin), await idOf(second)];
    assert.equal((await block(first)).status, 409);
    const together = await Promise.all([block(other, admin), block(first, second)]);
    assert.equal(together.filter(({ status }) => status === 204).length, 1);
    const left = [await get('/me', admin), await get('/me', second)];
    assert.deepEqual(left.map(({ status }) => status).sort(), [200, 403]);
    // Being one of the first admins does not get round a block either.
    await api.db.prepare('UPDATE account SET blocked_at = NULL').run();
    assert.equal((await block(first, second)).status, 204);
    assert.equal((await get('/me', admin)).status, 403);
    assert.equal((await unblock(first, second)).status, 204);
    assert.equal((await get('/me', admin)).status, 200);
  });
});

describe('blocking someone who is paying', () => {
  it('closes their payment page, and nobody else’s', async () => {
    const [theirs, other] = [await paying('leaving'), await paying('staying')];
    await block(theirs.id);
    assert.equal(theirs.session.status, 'expired');
    assert.equal(other.session.status, 'open');
  });

  it('works when Stripe does not', async () => {
    const { as, id } = await paying('unlucky');
    api.stripe.up = false;
    const reply = await block(id);
    api.stripe.up = true;
    assert.equal(reply.status, 204);
    assert.equal((await get('/me', as)).status, 403);
  });

  it('still records money that had already been paid', async () => {
    const { id, childId, eventId, session } = await paying('paid');
    session.status = 'complete';
    await block(id);
    const news = webhook('checkout.session.completed', api.stripe.describe(session));
    assert.equal((await api.sendWebhook(news)).status, 200);
    assert.equal((await onPaidList(eventId, childId)).status, 'paid_card');
    const row = await listed(id);
    assert.deepEqual([row.children, row.payments], [1, 1]);
  });

  it('leaves their children off the coach’s list, unless another parent is still in', async () => {
    const { id, childId, eventId } = await paying('listed');
    assert.equal((await onPaidList(eventId, childId)).status, 'unpaid');
    await block(id);
    assert.equal(await onPaidList(eventId, childId), undefined);
    const partner = await idOf(person('partner'));
    await api.db
      .prepare("INSERT INTO guardianship VALUES (?, ?, '2026-01-01T00:00:00Z')")
      .bind(partner, childId)
      .run();
    assert.equal((await onPaidList(eventId, childId)).status, 'unpaid');
  });
});

describe('the list of accounts', () => {
  it('shows who they are, what they can do and what they have', async () => {
    const { id, as } = await paying('shown');
    const { createdAt, ...row } = await listed(id);
    assert.ok(createdAt);
    assert.deepEqual(row, {
      id,
      displayName: as.name,
      email: as.email,
      access: 'approved',
      roles: [],
      children: 1,
      payments: 0,
    });
    assert.deepEqual((await listed(await idOf(coach))).roles, ['coach']);
    assert.equal((await listed(await idOf(coach))).access, 'approved');
  });
});
