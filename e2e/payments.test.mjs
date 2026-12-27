import assert from 'node:assert/strict';
import { after, before, describe, it } from 'node:test';

import { webhook } from './stripe.mjs';
import { start } from './worker.mjs';

// Invented people.
const admin = { sub: 'google|admin', email: 'admin@example.invalid', name: 'Dan Marsh' };
const parent = { sub: 'google|parent', email: 'priya@example.invalid', name: 'Priya Shah' };
const stranger = { sub: 'google|other', email: 'other@example.invalid', name: 'Sam Other' };

const details = {
  kind: 'junior_training',
  title: 'Example nets',
  startsAt: '2090-01-31T18:00:00Z',
  pricePence: 600,
  status: 'published',
};
const COMPLETED = 'checkout.session.completed';

/** A running Worker, with short cuts for the steps every test needs. */
function withPayments(options) {
  const api = {};
  before(async () => Object.assign(api, await start(options)));
  after(() => api.stop?.());
  api.addEvent = async (changes) =>
    (await api.call('POST', '/events', { as: admin, body: { ...details, ...changes } })).body;
  api.addChild = async (firstName, as = parent) =>
    (
      await api.call('POST', '/children', {
        as,
        body: { firstName, lastName: 'Shah', ageGroup: 'U11' },
      })
    ).body;
  api.checkout = (eventId, personIds, as = parent, method = undefined) =>
    api.call('POST', '/checkout', { as, body: { eventId, personIds, method } });
  api.checkoutStatus = async (id) =>
    (await api.call('GET', `/checkouts/${id}`, { as: parent })).body.status;
  api.stripeSession = (id) =>
    [...api.stripe.sessions.values()].find((item) => item.fields.client_reference_id === id);
  /** What Stripe does when someone pays on its page. */
  api.pay = (id) => {
    const session = api.stripeSession(id);
    session.status = 'complete';
    return webhook(COMPLETED, api.stripe.describe(session));
  };
  /** What Stripe says about a bank payment, from the payer's approval onwards. */
  api.bankNews = (id, kind) => {
    const session = api.stripeSession(id);
    session.status = 'complete';
    session.waiting = kind !== 'async_payment_succeeded';
    return webhook(`checkout.session.${kind}`, api.stripe.describe(session));
  };
  api.history = async (as = parent) => (await api.call('GET', '/payments', { as })).body;
  api.paidList = async (eventId) =>
    (await api.call('GET', `/events/${eventId}/payments`, { as: admin })).body;
  api.count = (table) => api.db.prepare(`SELECT count(*) AS n FROM ${table}`).first('n');
  return api;
}

describe('paying by card', () => {
  const api = withPayments();

  it('goes to Stripe and records the payment only when the webhook arrives', async () => {
    const event = await api.addEvent();
    const [arjun, maya] = [await api.addChild('Arjun'), await api.addChild('Maya')];
    const started = await api.checkout(event.id, [arjun.id, maya.id]);
    assert.equal(started.status, 201);
    assert.equal(started.body.totalPence, 1200);
    const { id, url } = started.body;
    assert.equal(url, api.stripeSession(id).url);

    const status = async () => (await api.call('GET', `/checkouts/${id}`, { as: parent })).body;
    assert.deepEqual(await status(), {
      id,
      eventId: event.id,
      method: 'card',
      status: 'open',
      totalPence: 1200,
    });
    assert.deepEqual(await api.history(), []);

    assert.equal((await api.sendWebhook(api.pay(id))).status, 200);
    assert.equal((await status()).status, 'paid');
    const history = await api.history();
    assert.equal(history.length, 2);
    for (const payment of history) {
      assert.equal(payment.amountPence, 600);
      assert.equal(payment.method, 'card');
      assert.deepEqual(payment.event, event);
    }
    assert.deepEqual(
      (await api.paidList(event.id)).map((row) => row.status),
      ['paid_card', 'paid_card'],
    );
    assert.equal((await api.checkout(event.id, [arjun.id])).status, 409);
    assert.equal((await api.call('DELETE', `/children/${arjun.id}`, { as: parent })).status, 409);
    assert.equal((await api.call('DELETE', `/events/${event.id}`, { as: admin })).status, 409);
  });

  it("tells Stripe the price and the way back, but no child's name", async () => {
    const event = await api.addEvent();
    const child = await api.addChild('Zebedee');
    const { id } = (await api.checkout(event.id, [child.id])).body;
    const { fields } = api.stripeSession(id);
    assert.equal(fields['line_items[0][price_data][unit_amount]'], '600');
    assert.equal(fields.success_url, `https://subs.example.invalid/paid/${id}`);
    assert.equal(fields.cancel_url, `https://subs.example.invalid/pay/${event.id}`);
    assert.ok(!JSON.stringify([...api.stripe.sessions.values()]).match(/Zebedee|Shah/));
  });

  it('records a repeated webhook once', async () => {
    const event = await api.addEvent();
    const child = await api.addChild('Arjun');
    const { id } = (await api.checkout(event.id, [child.id])).body;
    const before = await api.count('payment');
    const news = api.pay(id);
    const replies = await Promise.all([1, 2, 3].map(() => api.sendWebhook(news)));
    assert.deepEqual(replies.map((reply) => reply.status), [200, 200, 200]);
    // Stripe can also describe the same payment in a second event.
    assert.equal((await api.sendWebhook(api.pay(id))).status, 200);
    assert.equal(await api.count('payment'), before + 1);
  });

  it('closes the earlier page when someone starts again', async () => {
    const event = await api.addEvent();
    const child = await api.addChild('Arjun');
    const first = (await api.checkout(event.id, [child.id])).body;
    const second = await api.checkout(event.id, [child.id]);
    assert.equal(second.status, 201);
    assert.equal(api.stripeSession(first.id).status, 'expired');
    assert.equal(api.stripeSession(second.body.id).status, 'open');
    // Paid on Stripe's page, but its webhook has not arrived yet.
    api.pay(second.body.id);
    assert.equal((await api.checkout(event.id, [child.id])).status, 409);
  });

  it('keeps the money on record if someone does manage to pay twice', async () => {
    const event = await api.addEvent();
    const child = await api.addChild('Twice');
    const first = (await api.checkout(event.id, [child.id])).body;
    const late = api.pay(first.id);
    // As if both pages had been opened at the same moment.
    await api.db.prepare("UPDATE checkout SET status = 'expired' WHERE id = ?").bind(first.id).run();
    const second = (await api.checkout(event.id, [child.id])).body;
    for (const news of [api.pay(second.id), late]) {
      assert.equal((await api.sendWebhook(news)).status, 200);
    }
    const mine = (await api.history()).filter((payment) => payment.person.id === child.id);
    assert.equal(mine.length, 2);
    const owed = await api.db
      .prepare('SELECT count(*) AS n FROM payment WHERE person_id = ? AND charge_id IS NULL')
      .bind(child.id)
      .first('n');
    assert.equal(owed, 1);
    assert.equal((await api.paidList(event.id)).filter((row) => row.person.id === child.id).length, 1);
  });

  it('notices when nobody paid in time', async () => {
    const event = await api.addEvent();
    const child = await api.addChild('Arjun');
    const { id } = (await api.checkout(event.id, [child.id])).body;
    const session = api.stripeSession(id);
    session.status = 'expired';
    const news = webhook('checkout.session.expired', api.stripe.describe(session));
    assert.equal((await api.sendWebhook(news)).status, 200);
    const { body } = await api.call('GET', `/checkouts/${id}`, { as: parent });
    assert.equal(body.status, 'expired');
  });

  it('lets a child or session go once its unpaid page is closed', async () => {
    const event = await api.addEvent();
    const child = await api.addChild('Arjun');
    const { id } = (await api.checkout(event.id, [child.id])).body;
    assert.equal((await api.call('DELETE', `/children/${child.id}`, { as: parent })).status, 204);
    assert.equal(api.stripeSession(id).status, 'expired');
    assert.equal((await api.call('DELETE', `/events/${event.id}`, { as: admin })).status, 204);
  });

  it('refuses what cannot be paid for', async () => {
    const child = await api.addChild('Arjun');
    const event = await api.addEvent();
    const draft = await api.addEvent({ status: 'draft' });
    const free = await api.addEvent({ pricePence: 0 });
    const past = await api.addEvent({ startsAt: '2020-01-31T18:00:00Z' });
    const calls = api.stripe.requests.length;
    for (const [eventId, people, status] of [
      [event.id, [], 400],
      [free.id, [child.id], 400],
      [draft.id, [child.id], 404],
      [past.id, [child.id], 404],
      ['missing', [child.id], 404],
      [event.id, ['missing'], 403],
    ]) {
      assert.equal((await api.checkout(eventId, people)).status, status, `${eventId} ${people}`);
    }
    const body = { eventId: event.id, personIds: [child.id], totalPence: 1 };
    assert.equal((await api.call('POST', '/checkout', { as: parent, body })).status, 400);
    assert.equal(api.stripe.requests.length, calls);
  });

  it("keeps one family's payments from another", async () => {
    const event = await api.addEvent();
    const child = await api.addChild('Arjun');
    assert.equal((await api.checkout(event.id, [child.id], stranger)).status, 403);
    const { id } = (await api.checkout(event.id, [child.id])).body;
    await api.sendWebhook(api.pay(id));
    for (const as of [stranger, admin]) {
      assert.equal((await api.call('GET', `/checkouts/${id}`, { as })).status, 404);
      assert.deepEqual(await api.history(as), []);
    }
  });

  it('says so when Stripe is not working', async () => {
    const event = await api.addEvent();
    const child = await api.addChild('Arjun');
    api.stripe.up = false;
    assert.equal((await api.checkout(event.id, [child.id])).status, 503);
    api.stripe.up = true;
    assert.equal((await api.checkout(event.id, [child.id])).status, 201);
  });
});

describe('paying by bank', () => {
  const api = withPayments();
  const begin = async () => {
    const event = await api.addEvent();
    const child = await api.addChild('Arjun');
    const { status, body } = await api.checkout(event.id, [child.id], parent, 'bank');
    assert.equal(status, 201);
    return { event, child, id: body.id };
  };
  const send = async (news) => assert.equal((await api.sendWebhook(news)).status, 200);
  const paymentsFor = async (child) =>
    (await api.history()).filter((payment) => payment.person.id === child.id);

  it('opens a page for bank payments only, at the same price as a card', async () => {
    const { event, child, id } = await begin();
    const types = ({ fields }) =>
      Object.entries(fields).filter(([name]) => name.startsWith('payment_method_types'));
    const bank = api.stripeSession(id);
    assert.deepEqual(types(bank), [['payment_method_types[0]', 'pay_by_bank']]);
    const card = api.stripeSession((await api.checkout(event.id, [child.id])).body.id);
    assert.deepEqual(types(card), [['payment_method_types[0]', 'card']]);
    const price = 'line_items[0][price_data][unit_amount]';
    assert.equal(bank.fields[price], card.fields[price]);
    // Changing to card closed the bank page.
    assert.equal(bank.status, 'expired');
    assert.equal(await api.checkoutStatus(id), 'expired');
  });

  it('waits for the money, and lets nobody pay again meanwhile', async () => {
    const { event, child, id } = await begin();
    await send(api.bankNews(id, 'completed'));
    assert.equal(await api.checkoutStatus(id), 'processing');
    // Still waiting after the page would have expired.
    await api.db
      .prepare("UPDATE checkout SET expires_at = '2020-01-01T00:00:00Z' WHERE id = ?")
      .bind(id)
      .run();
    assert.equal(await api.checkoutStatus(id), 'processing');
    assert.deepEqual(await paymentsFor(child), []);
    for (const method of ['card', 'bank']) {
      assert.equal((await api.checkout(event.id, [child.id], parent, method)).status, 409);
    }
    const cash = { as: admin, body: { personId: child.id } };
    assert.equal((await api.call('POST', `/events/${event.id}/cash-payments`, cash)).status, 409);
    assert.equal((await api.call('DELETE', `/children/${child.id}`, { as: parent })).status, 409);

    await send(api.bankNews(id, 'async_payment_succeeded'));
    assert.equal(await api.checkoutStatus(id), 'paid');
    const [payment, ...others] = await paymentsFor(child);
    assert.equal(others.length, 0);
    assert.equal(payment.method, 'bank');
    assert.equal(payment.amountPence, 600);
    const row = (await api.paidList(event.id)).find((item) => item.person.id === child.id);
    assert.equal(row.status, 'paid_bank');
  });

  it('records it at once if the bank is quick', async () => {
    const { child, id } = await begin();
    await send(api.pay(id));
    assert.equal(await api.checkoutStatus(id), 'paid');
    assert.equal((await paymentsFor(child))[0].method, 'bank');
  });

  it('says when it failed, and lets them pay another way', async () => {
    const { event, child, id } = await begin();
    await send(api.bankNews(id, 'completed'));
    await send(api.bankNews(id, 'async_payment_failed'));
    assert.equal(await api.checkoutStatus(id), 'failed');
    assert.deepEqual(await paymentsFor(child), []);
    const card = await api.checkout(event.id, [child.id]);
    assert.equal(card.status, 201);
    await send(api.pay(card.body.id));
    assert.equal((await paymentsFor(child))[0].method, 'card');
  });

  it('is not confused by news in the wrong order, or repeated', async () => {
    const paid = await begin();
    await send(api.bankNews(paid.id, 'async_payment_succeeded'));
    await send(api.bankNews(paid.id, 'async_payment_succeeded'));
    await send(api.bankNews(paid.id, 'completed'));
    assert.equal(await api.checkoutStatus(paid.id), 'paid');
    assert.equal((await paymentsFor(paid.child)).length, 1);
    const failed = await begin();
    await send(api.bankNews(failed.id, 'async_payment_failed'));
    await send(api.bankNews(failed.id, 'completed'));
    assert.equal(await api.checkoutStatus(failed.id), 'failed');
  });

  it('suggests a card when Stripe cannot offer it, and refuses other ways to pay', async () => {
    const event = await api.addEvent();
    const child = await api.addChild('Arjun');
    api.stripe.bankOn = false;
    const refused = await api.checkout(event.id, [child.id], parent, 'bank');
    api.stripe.bankOn = true;
    assert.equal(refused.status, 503);
    assert.match(refused.body.detail, /card/);
    assert.equal((await api.checkout(event.id, [child.id], parent, 'cash')).status, 400);
    assert.equal((await api.checkout(event.id, [child.id], stranger, 'bank')).status, 403);
  });
});

describe('webhooks', () => {
  const api = withPayments();

  it('refuses anything Stripe did not sign, or sent long ago', async () => {
    const event = await api.addEvent();
    const child = await api.addChild('Arjun');
    const { id } = (await api.checkout(event.id, [child.id])).body;
    const object = { ...api.stripe.describe(api.stripeSession(id)), payment_status: 'paid' };
    const good = webhook(COMPLETED, object);
    for (const [name, news] of Object.entries({
      unsigned: { body: good.body, headers: {} },
      changed: { ...good, body: good.body.replace('600', '601') },
      'another secret': webhook(COMPLETED, object, { secret: 'wrong' }),
      old: webhook(COMPLETED, object, { age: 600 }),
      live: webhook(COMPLETED, object, { livemode: true }),
    })) {
      assert.equal((await api.sendWebhook(news)).status, 400, name);
    }
    // Properly signed, but not the amount we asked for: an error, so that it is noticed.
    const short = webhook(COMPLETED, { ...object, amount_total: 1 });
    assert.equal((await api.sendWebhook(short)).status, 500);
    assert.equal(await api.count('payment'), 0);
  });

  it("ignores payments that are not ours, such as the club's Payment Links", async () => {
    const other = { id: 'cs_other', payment_status: 'paid', amount_total: 600, currency: 'gbp' };
    for (const object of [other, { ...other, client_reference_id: 'unknown' }]) {
      assert.equal((await api.sendWebhook(webhook(COMPLETED, object))).status, 200);
    }
    assert.equal(await api.count('payment'), 0);
  });
});

describe('without the right Stripe settings', () => {
  const unset = withPayments({ stripeSettings: {} });
  const live = withPayments({
    stripeSettings: { STRIPE_SECRET_KEY: ['sk', 'live', 'invented'].join('_') },
  });

  it('takes no payments, and never uses a live key by accident', async () => {
    for (const api of [unset, live]) {
      const event = await api.addEvent();
      const child = await api.addChild('Arjun');
      assert.equal((await api.checkout(event.id, [child.id])).status, 503);
      assert.equal(api.stripe.requests.length, 0);
      assert.equal((await api.sendWebhook(webhook(COMPLETED, {}))).status, 503);
    }
  });
});

describe('the paid list and cash', () => {
  const api = withPayments();
  const coach = { sub: 'google|coach', email: 'coach@example.invalid', name: 'Jo Field' };
  const mark = (eventId, personId, as = coach) =>
    api.call('POST', `/events/${eventId}/cash-payments`, { as, body: { personId } });

  before(async () => {
    const { id } = (await api.call('GET', '/me', { as: coach })).body;
    await api.db
      .prepare("INSERT INTO account_role VALUES (?, 'coach', NULL, '2026-01-01T00:00:00Z')")
      .bind(id)
      .run();
  });

  it('is only for coaches, treasurers and admins', async () => {
    const event = await api.addEvent();
    const child = await api.addChild('Arjun');
    const path = `/events/${event.id}/payments`;
    assert.equal((await api.call('GET', path, { as: parent })).status, 403);
    assert.equal((await mark(event.id, child.id, parent)).status, 403);
    assert.equal((await api.call('GET', path, { as: coach })).status, 200);
    assert.equal(await api.count('payment'), 0);
  });

  it('lists every junior, and records cash under the name of who marked it', async () => {
    const event = await api.addEvent();
    const [zoe, amy] = [await api.addChild('Zoe', stranger), await api.addChild('Amy')];
    const names = (await api.paidList(event.id)).map((row) => row.person.firstName);
    assert.deepEqual(names, ['Amy', 'Arjun', 'Zoe']);

    const marked = await mark(event.id, amy.id);
    assert.equal(marked.status, 201);
    assert.deepEqual(marked.body, { person: amy, status: 'paid_cash', recordedBy: 'Jo Field' });
    assert.equal((await mark(event.id, amy.id)).status, 409);
    assert.equal((await api.checkout(event.id, [amy.id])).status, 409);
    const [payment] = await api.history();
    assert.equal(payment.method, 'cash');
    assert.equal(payment.recordedBy, 'Jo Field');
    const unpaid = (await api.paidList(event.id)).filter((row) => row.status === 'unpaid');
    assert.ok(unpaid.some((row) => row.person.id === zoe.id));
    assert.equal((await mark(event.id, 'missing')).status, 404);
    assert.equal((await mark('missing', amy.id)).status, 404);
  });

  it('closes an open card page first, and waits for one just paid', async () => {
    const event = await api.addEvent();
    const [one, two] = [await api.addChild('One'), await api.addChild('Two')];
    const open = (await api.checkout(event.id, [one.id])).body;
    assert.equal((await mark(event.id, one.id)).status, 201);
    assert.equal(api.stripeSession(open.id).status, 'expired');
    api.pay((await api.checkout(event.id, [two.id])).body.id);
    assert.equal((await mark(event.id, two.id)).status, 409);
  });

  it('records cash once when two coaches mark it together', async () => {
    const event = await api.addEvent();
    const child = await api.addChild('Arjun');
    const before = await api.count('payment');
    const replies = await Promise.all([mark(event.id, child.id), mark(event.id, child.id, admin)]);
    assert.equal(replies.filter((reply) => reply.status === 201).length, 1);
    assert.equal(await api.count('payment'), before + 1);
  });
});
