import assert from 'node:assert/strict';
import { after, before, describe, it } from 'node:test';

import { start } from './worker.mjs';

// Invented people.
const person = (name) => ({ sub: `google|${name}`, email: `${name}@example.invalid`, name });
const admin = person('admin');

const api = {};
const get = (path, as) => api.call('GET', path, { as });
const me = async (as) => (await get('/me', as)).body;
const change = (method, id, role, as = admin) =>
  api.call(method, `/accounts/${id}/roles/${role}`, { as });
const give = (id, role, as) => change('PUT', id, role, as);
const remove = (id, role, as) => change('DELETE', id, role, as);
const letIn = (id) => api.call('PUT', `/accounts/${id}/approval`, { as: admin });
const block = (id) => api.call('PUT', `/accounts/${id}/block`, { as: admin });
/** What someone can reach: the waiting list, and who has paid for a session. */
const reach = async (as, eventId) => [
  (await get('/waiting-accounts', as)).status,
  (await get(`/events/${eventId}/payments`, as)).status,
];
let eventId;

before(async () => {
  Object.assign(api, await start({ approveEveryone: false }));
  const body = {
    kind: 'junior_training',
    title: 'Example nets',
    startsAt: '2090-01-31T18:00:00Z',
    pricePence: 600,
    status: 'published',
  };
  eventId = (await api.call('POST', '/events', { as: admin, body })).body.id;
});
after(() => api.stop?.());

describe('roles', () => {
  it('let coaches approve and see payments, and treasurers only see payments', async () => {
    for (const [role, expected] of [['coach', [200, 200]], ['treasurer', [403, 200]]]) {
      const helper = person(`new-${role}`);
      const { id } = await me(helper);
      await letIn(id);
      assert.deepEqual(await reach(helper, eventId), [403, 403]);
      assert.equal((await give(id, role)).status, 204);
      assert.deepEqual((await me(helper)).roles, [role]);
      assert.deepEqual(await reach(helper, eventId), expected, role);
      assert.equal((await remove(id, role)).status, 204);
      assert.deepEqual((await me(helper)).roles, []);
      assert.deepEqual(await reach(helper, eventId), [403, 403]);
    }
  });

  it('can be held together, and are removed one at a time', async () => {
    const helper = person('both');
    const { id } = await me(helper);
    await give(id, 'coach');
    await give(id, 'treasurer');
    assert.deepEqual((await me(helper)).roles.sort(), ['coach', 'treasurer']);
    await remove(id, 'coach');
    assert.deepEqual((await me(helper)).roles, ['treasurer']);
  });

  it('let someone in who was waiting, for good', async () => {
    const helper = person('waiting');
    const { id, access } = await me(helper);
    assert.equal(access, 'waiting');
    await give(id, 'coach');
    assert.equal((await me(helper)).access, 'approved');
    await remove(id, 'coach');
    assert.equal((await me(helper)).access, 'approved');
  });

  it('do not send someone back to waiting if the role came before approval did', async () => {
    const helper = person('early');
    const { id } = await me(helper);
    await api.db
      .prepare("INSERT INTO account_role VALUES (?, 'coach', NULL, '2026-01-01T00:00:00Z')")
      .bind(id)
      .run();
    // Taking away a role they do not have changes nothing.
    assert.equal((await remove(id, 'treasurer')).status, 204);
    assert.deepEqual((await me(helper)).roles, ['coach']);
    await remove(id, 'coach');
    assert.equal((await me(helper)).access, 'approved');
  });

  it('cannot be used to let in someone who is waiting by taking a role away', async () => {
    const stranger = person('stranger');
    const { id } = await me(stranger);
    assert.equal((await remove(id, 'coach')).status, 204);
    assert.equal((await me(stranger)).access, 'waiting');
  });

  it('are changed only by admins', async () => {
    const [member, coach, treasurer] = [person('member'), person('coach'), person('treasurer')];
    await letIn((await me(member)).id);
    await give((await me(coach)).id, 'coach');
    await give((await me(treasurer)).id, 'treasurer');
    for (const as of [member, coach, treasurer, person('outsider')]) {
      const own = (await me(as)).id;
      for (const role of ['coach', 'treasurer', 'admin']) {
        assert.equal((await give(own, role, as)).status, 403, `${as.name} ${role}`);
        assert.equal((await remove((await me(coach)).id, role, as)).status, 403, `${as.name} ${role}`);
      }
    }
    assert.deepEqual((await me(member)).roles, []);
    assert.deepEqual((await me(coach)).roles, ['coach']);
  });

  it('never include admin, or anything unknown', async () => {
    const { id } = await me(person('ambitious'));
    for (const role of ['admin', 'owner', 'COACH']) {
      assert.equal((await give(id, role)).status, 400, role);
      assert.equal((await remove(id, role)).status, 400, role);
    }
    const adminId = (await me(admin)).id;
    assert.equal((await remove(adminId, 'admin')).status, 400);
    assert.deepEqual((await me(admin)).roles, ['admin']);
    assert.equal((await give('missing', 'coach')).status, 404);
    assert.equal((await remove('missing', 'coach')).status, 404);
  });

  it('cannot be given to someone who is blocked, but can be taken from them', async () => {
    const helper = person('blocked');
    const { id } = await me(helper);
    await give(id, 'coach');
    await block(id);
    assert.equal((await give(id, 'treasurer')).status, 409);
    assert.equal((await remove(id, 'coach')).status, 204);
    assert.equal((await get('/me', helper)).status, 403);
    await api.call('DELETE', `/accounts/${id}/block`, { as: admin });
    assert.deepEqual((await me(helper)).roles, []);
  });

  it('are written to the audit log once for each change', async () => {
    const { id } = await me(person('logged'));
    for (const step of [give, give, remove, remove]) assert.equal((await step(id, 'coach')).status, 204);
    const { results } = await api.db
      .prepare('SELECT actor_id, action, detail FROM audit_log WHERE subject = ? ORDER BY rowid')
      .bind(id)
      .all();
    const actor_id = (await me(admin)).id;
    assert.deepEqual(results, [
      { actor_id, action: 'role.grant', detail: 'coach' },
      { actor_id, action: 'role.remove', detail: 'coach' },
    ]);
  });
});
