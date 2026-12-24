// The waitlist for Ugot Cloud. Everything else on the site is a plain file.
// Kept per person: the address, the price they picked if any, and the time (D1 table `people`).
// `tries` slows floods down: a hash of the sender's network address, removed by the first sign-up after an hour.
const PRICES = ['', '0', '5', '10', '20'];
// A price typed under Other: "$50", "1,000", "7.50" or "7,50". Empty when nothing was typed, null when it is not a price.
const typed = t => {
  const s = t.replace(/[$\s]/g, '').replace(/,(?=\d{3}(\D|$))/g, '').replace(',', '.');
  return s === '' ? '' : /^\d{1,5}(\.\d{1,2})?$/.test(s) ? String(Number(s)) : null;
};
const EMAIL = /^[^\s@<>",;:\\()[\]]{1,64}@[a-z0-9-]+(\.[a-z0-9-]+)+$/;

async function join(request, env) {
  const here = new URL(request.url), wantsJson = (request.headers.get('accept') || '').includes('application/json');
  const answer = (status, say) => wantsJson
    ? Response.json({ ok: status === 200, say }, { status, headers: { 'cache-control': 'no-store' } })
    : new Response(`<!DOCTYPE html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width"><title>Ugot Cloud waitlist</title><body style="font:20px/1.5 system-ui;max-width:32em;margin:20vh auto;padding:0 20px"><p>${say}</p><p><a href="/">Back to Ugot</a></p>`,
      { status, headers: { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store', 'content-security-policy': "default-src 'none'; style-src 'unsafe-inline'", 'x-content-type-options': 'nosniff' } });
  if (request.method !== 'POST') return answer(405, 'Please use the form on the Ugot page.');
  // A plain form post says `origin: null` here, because the page sends no referrer.
  if (request.headers.get('origin') !== here.origin && request.headers.get('sec-fetch-site') !== 'same-origin') return answer(403, 'Please use the form on the Ugot page.');
  if (Number(request.headers.get('content-length') || 1e9) > 4096) return answer(413, 'That is too long.');
  let form;
  try { form = await request.formData(); } catch { return answer(400, 'That did not arrive in one piece. Please try again.'); }
  const text = name => { const v = form.get(name); return typeof v === 'string' ? v.trim() : ''; };
  const email = text('email').toLowerCase(), picked = text('price'), price = picked === 'other' ? typed(text('other')) : picked;
  const done = () => answer(200, 'You are on the list. We will write once, when Ugot Cloud opens.');
  if (text('company')) return done();                       // a field people cannot see: only programs fill it in
  if (price === null) return answer(400, 'Please type the price as a number, such as 15.');
  if (email.length > 254 || !EMAIL.test(email) || (picked !== 'other' && !PRICES.includes(picked))) return answer(400, 'That does not look like an email address.');
  try {
    const now = Math.floor(Date.now() / 1000);
    const bytes = await crypto.subtle.digest('SHA-256', new TextEncoder().encode('ugot ' + request.headers.get('cf-connecting-ip')));
    const who = [...new Uint8Array(bytes)].map(b => b.toString(16).padStart(2, '0')).join('');
    const [, , seen] = await env.WAITLIST.batch([
      env.WAITLIST.prepare('DELETE FROM tries WHERE at < ?').bind(now - 3600),
      env.WAITLIST.prepare('INSERT INTO tries(who, at) VALUES(?, ?)').bind(who, now),
      env.WAITLIST.prepare('SELECT count(*) AS n FROM tries WHERE who = ?').bind(who),
    ]);
    if (seen.results[0].n > 10) return answer(429, 'Too many tries. Please come back in an hour.');
    // Signing up again changes nothing except a price picked this time, and never tells that the address was known.
    await env.WAITLIST.prepare("INSERT INTO people(email, price) VALUES(?1, ?2) ON CONFLICT(email) DO UPDATE SET price = ?2 WHERE ?2 <> ''").bind(email, price).run();
    return done();
  } catch (e) { console.error(e); return answer(503, 'The list is not reachable right now. Please try again later.'); }
}

// The newest release, so the page never has to be changed for one. GitHub answers this address with a redirect to its tag.
async function latest() {
  try {
    const r = await fetch('https://github.com/WizenPainter/ugot/releases/latest', { method: 'HEAD', redirect: 'manual', cf: { cacheTtlByStatus: { '300-399': 120 } } });
    const version = /\/releases\/tag\/v(\d+\.\d+\.\d+)$/.exec(r.headers.get('location') || '')?.[1];
    if (version) return Response.json({ version }, { headers: { 'cache-control': 'public, max-age=120' } });
  } catch (e) { console.error(e); }
  return Response.json({}, { status: 503, headers: { 'cache-control': 'no-store' } });
}

export default {
  fetch: (request, env) => {
    const path = new URL(request.url).pathname;
    return path === '/api/waitlist' ? join(request, env) : path === '/api/latest' ? latest() : env.ASSETS.fetch(request);
  },
};
