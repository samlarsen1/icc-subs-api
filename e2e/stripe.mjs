// A stand-in for Stripe: the few calls the Worker makes, and signed webhooks to send it.
import { createHmac } from 'node:crypto';
import { Response } from 'miniflare';

export const SECRET_KEY = ['sk', 'test', 'invented'].join('_');
const WEBHOOK_SECRET = 'invented-signing-secret';

export const stripeSettings = {
  STRIPE_MODE: 'test',
  STRIPE_SECRET_KEY: SECRET_KEY,
  STRIPE_WEBHOOK_SECRET: WEBHOOK_SECRET,
  APP_URL: 'https://subs.example.invalid',
};

export function fakeStripe() {
  const sessions = new Map();
  const requests = [];
  const stripe = { up: true, bankOn: true, sessions, requests };

  /** Answers a request to api.stripe.com. */
  stripe.answer = async (request) => {
    const { pathname } = new URL(request.url);
    const body = await request.text();
    requests.push({ method: request.method, pathname, body, headers: request.headers });
    if (!stripe.up) return new Response('down', { status: 500 });
    if (request.headers.get('authorization') !== `Bearer ${SECRET_KEY}`) {
      return new Response('{}', { status: 401 });
    }
    const [, id, action] = pathname.match(/^\/v1\/checkout\/sessions(?:\/(\w+))?(?:\/(\w+))?$/);
    if (!id) {
      const fields = Object.fromEntries(new URLSearchParams(body));
      if (fields['payment_method_types[0]'] === 'pay_by_bank' && !stripe.bankOn) {
        return new Response('{}', { status: 400 });
      }
      const session = { id: `cs_test_${sessions.size + 1}`, status: 'open', fields };
      session.url = `https://checkout.example.invalid/${session.id}`;
      sessions.set(session.id, session);
      return Response.json(session);
    }
    const session = sessions.get(id);
    if (action === 'expire') {
      if (session.status !== 'open') return new Response('{}', { status: 400 });
      session.status = 'expired';
    }
    return Response.json(session);
  };

  /** The session as Stripe describes it in a webhook. */
  stripe.describe = ({ id, status, fields, waiting }) => ({
    id,
    client_reference_id: fields.client_reference_id,
    payment_status: status === 'complete' && !waiting ? 'paid' : 'unpaid',
    amount_total:
      Number(fields['line_items[0][quantity]']) *
      Number(fields['line_items[0][price_data][unit_amount]']),
    currency: 'gbp',
  });
  return stripe;
}

let events = 0;

/** A webhook's body and signature header. */
export function webhook(type, object, { livemode = false, age = 0, secret = WEBHOOK_SECRET } = {}) {
  events += 1;
  const body = JSON.stringify({ id: `evt_${events}`, type, livemode, data: { object } });
  const at = Math.floor(Date.now() / 1000) - age;
  const signature = createHmac('sha256', secret).update(`${at}.${body}`).digest('hex');
  return { body, headers: { 'Stripe-Signature': `t=${at},v1=${signature}` } };
}
