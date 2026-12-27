// Runs the built Worker in Cloudflare's own runtime, on this machine, with an empty database,
// an invented sign-in provider and a stand-in for Stripe. Nothing here calls a live service.
import { createSign, generateKeyPairSync } from 'node:crypto';
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { convertV4MiniflareOptions, Miniflare, Response } from 'miniflare';

import { fakeStripe, stripeSettings as workingStripe } from './stripe.mjs';

const root = fileURLToPath(new URL('..', import.meta.url));
const build = `${root}crates/subs-worker/build`;
const DOMAIN = 'login.example.invalid';
const AUDIENCE = 'https://api.example.invalid';

const provider = generateKeyPairSync('rsa', { modulusLength: 2048 });
export const impostor = generateKeyPairSync('rsa', { modulusLength: 2048 });
const keySet = {
  keys: [{ ...provider.publicKey.export({ format: 'jwk' }), kid: 'k1', use: 'sig', alg: 'RS256' }],
};

const encode = (value) => Buffer.from(JSON.stringify(value)).toString('base64url');
export const now = () => Math.floor(Date.now() / 1000);

/** A token as Auth0 would issue it, with our Action's claims when `email` is given. */
export function token({ sub, email, name, ...claims }, key = provider) {
  const payload = {
    sub,
    iss: `https://${DOMAIN}/`,
    aud: [AUDIENCE, `https://${DOMAIN}/userinfo`],
    iat: now(),
    exp: now() + 600,
    ...(email && { 'https://icc-subs/verified_email': email }),
    ...(name && { 'https://icc-subs/name': name }),
    ...claims,
  };
  const body = `${encode({ alg: 'RS256', typ: 'JWT', kid: 'k1' })}.${encode(payload)}`;
  return `${body}.${createSign('RSA-SHA256').update(body).sign(key.privateKey, 'base64url')}`;
}

/** SQL files hold several statements, and D1 prepares one at a time. */
export async function runSql(db, path) {
  const sql = readFileSync(`${root}${path}`, 'utf8').replace(/--.*$/gm, '');
  for (const statement of sql.split(';').map((text) => text.trim())) {
    if (statement) await db.prepare(statement).run();
  }
}

export async function start({
  settings = true,
  providerUp = true,
  stripeSettings = workingStripe,
  // Most tests are not about joining. The others pass false, and get the real thing.
  approveEveryone = true,
} = {}) {
  if (!existsSync(`${build}/index.js`)) throw new Error('Run "npm run build" first.');
  const providerCalls = [];
  const stripe = fakeStripe();
  const miniflare = new Miniflare(
    convertV4MiniflareOptions({
      modulesRoot: build,
      modules: [
        { type: 'ESModule', path: `${build}/index.js` },
        { type: 'CompiledWasm', path: `${build}/index_bg.wasm` },
      ],
      compatibilityDate: '2026-12-01',
      d1Databases: { DB: 'test' },
      bindings: settings
        ? {
            AUTH0_DOMAIN: DOMAIN,
            AUTH0_AUDIENCE: AUDIENCE,
            BOOTSTRAP_ADMIN_EMAILS: 'admin@example.invalid',
            ...stripeSettings,
          }
        : {},
      outboundService: (request) => {
        if (new URL(request.url).host === 'api.stripe.com') return stripe.answer(request);
        providerCalls.push(request.url);
        return providerUp ? Response.json(keySet) : new Response('down', { status: 500 });
      },
    }),
  );
  const db = await miniflare.getD1Database('DB');
  for (const file of readdirSync(`${root}migrations`).sort()) {
    await runSql(db, `migrations/${file}`);
  }

  if (approveEveryone) {
    await db
      .prepare(
        `CREATE TRIGGER approve_everyone AFTER INSERT ON account
         BEGIN UPDATE account SET approved_at = created_at WHERE id = NEW.id; END`,
      )
      .run();
  }

  const call = async (method, path, { as, bearer, body } = {}) => {
    const authorization = bearer ?? (as && token(as));
    const response = await miniflare.dispatchFetch(`http://localhost/api${path}`, {
      method,
      headers: authorization ? { Authorization: `Bearer ${authorization}` } : {},
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    const text = await response.text();
    const isJson = response.headers.get('content-type')?.includes('json');
    return { status: response.status, headers: response.headers, body: isJson ? JSON.parse(text) : text };
  };
  const sendWebhook = ({ body, headers }) =>
    miniflare.dispatchFetch('http://localhost/api/stripe/webhook', { method: 'POST', headers, body });
  return { call, sendWebhook, stripe, db, providerCalls, stop: () => miniflare.dispose() };
}
