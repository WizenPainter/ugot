// Real IMAP, SMTP and token servers for one Rust test, driven by JSON lines on stdin.
import { createRequire } from 'node:module'
import http from 'node:http'
import fs from 'node:fs'
import net from 'node:net'
import readline from 'node:readline'
import tls from 'node:tls'
import { ImapFlow } from 'imapflow'
import { simpleParser } from 'mailparser'
import { SMTPServer } from 'smtp-server'
import { makeJmap } from './jmap.mjs'

const hoodiecrow = createRequire(import.meta.url)('hoodiecrow-imap')
const opt = JSON.parse(process.argv[2].startsWith('@') ? fs.readFileSync(process.argv[2].slice(1), 'utf8') : process.argv[2], (k, v) => (k === 'internaldate' ? new Date(v) : v))
const listen = (s) => new Promise((r) => s.listen(0, '127.0.0.1', () => r(s.address().port)))

// In front of every server, so that it can break the way real ones do: gone, silent with the line still open, or busy.
const gates = {}
const gate = async (name, port, busy) => {
  const g = (gates[name] = { mode: 'ok', lines: new Set(), tries: 0 })
  g.server = net.createServer((c) => {
    g.tries++
    c.on('error', () => {})
    if (g.mode === 'busy') { c.resume(); return c.end(busy, () => setTimeout(() => c.destroy(), 100)) }
    const s = net.connect(port, '127.0.0.1'), line = { c, s }
    g.lines.add(line)
    for (const [a, b] of [[c, s], [s, c]]) {
      a.on('data', (d) => { if (g.mode !== 'hang') b.write(d) })
      a.on('end', () => { if (g.mode !== 'hang') b.end() })
      a.on('error', () => {})
      a.on('close', () => { b.destroy(); g.lines.delete(line) })
    }
  })
  g.port = await listen(g.server)
  return g.port
}
const setGate = async ({ what, mode }) => {
  for (const name of what ? [what] : Object.keys(gates)) {
    const g = gates[name], was = g.mode
    g.mode = mode
    // What was swallowed is lost, so those lines can never work again.
    if (mode !== 'hang') for (const l of g.lines) if (mode !== 'ok' || was === 'hang') l.c.destroy()
    if (mode === 'down' && was !== 'down') { g.server.close(); for (const l of g.lines) l.c.destroy() }
    if (mode !== 'down' && was === 'down') await new Promise((r) => g.server.listen(g.port, '127.0.0.1', r))
  }
}

// Gmail's inbox tabs, which hoodiecrow does not know: the test mail names its own.
const categories = (server) => server.once('pluginsLoaded', () => {
  const f = (_c, message, _s, query) => new RegExp(`^X-Test-Category: ${query.replace('category:', '')}\\r?$`, 'mi').test(message.raw.toString())
  f.argumentTypes = () => [(v) => v]
  server.searchHandlers['X-GM-RAW'] = f
})
// In Gmail a message keeps its labels wherever it goes, which hoodiecrow leaves out.
const labels = (server) => server.once('pluginsLoaded', () => server.copyHandlers.push((_s, from, copy) => { copy['X-GM-LABELS'] = from['X-GM-LABELS'].filter((l) => !l.startsWith('\\')) }))
const extra = { categories, labels }

const imap = hoodiecrow({
  plugins: opt.plugins.map((p) => extra[p] ?? p),
  storage: opt.storage,
  users: Object.fromEntries(['testuser', 'me@test.dev'].map((u) => [u, { password: 'testpass', xoauth2: { accessToken: 'testtoken', sessionTimeout: 3600_000 } }])),
})
const realPort = await new Promise((r) => imap.listen(0, () => r((imap.server ?? imap).address().port)))

// Sits in front of the server to record what the client says and to cut its line.
let log = []
let refuse = null // [command, answer]
const sockets = new Set()
const front = net.createServer((c) => {
  const s = net.connect(realPort, '127.0.0.1')
  sockets.add(c)
  log.push('CONNECT')
  let rest = ''
  c.on('data', (d) => { const lines = (rest + d.toString('latin1')).split('\r\n'); rest = lines.pop(); log.push(...lines)
    const no = refuse && lines.find((l) => new RegExp(`^\\S+ (?:${refuse[0]})`).test(l))
    no ? c.write(`${no.split(' ')[0]} ${refuse[1]}\r\n`) : s.write(d)
  })
  c.on('end', () => s.end()); s.pipe(c)
  for (const [a, b] of [[c, s], [s, c]]) { a.on('error', () => b.destroy()); a.on('close', () => { b.destroy(); sockets.delete(c) }) }
})
const imapPort = await gate('imap', await listen(front), '* BYE Too many connections, try again later\r\n')

// Our certificates are only for tests, so nobody vouches for them.
const cert = (name) => ({ key: fs.readFileSync(new URL(`certs/${name}.key`, import.meta.url)), cert: fs.readFileSync(new URL(`certs/${name}.pem`, import.meta.url)) })
const encrypted = []
const encrypt = async (port) => {
  const t = tls.createServer(cert('self'), (c) => { const s = net.connect(port, '127.0.0.1'); c.pipe(s); s.pipe(c); for (const [a, b] of [[c, s], [s, c]]) { a.on('error', () => b.destroy()); a.on('close', () => b.destroy()) } })
  t.on('tlsClientError', () => {})
  encrypted.push(t)
  return listen(t)
}

// POP3 as RFC 1939 has it: one connection per mailbox, and what it lists stays fixed until QUIT.
const pop = { box: (opt.pop ?? []).map((raw, i) => ({ id: `u${i + 1}`, raw })), busy: false, refused: 0, log: [], top: true, plain: true, damaged: '' }
const popPort = await gate('pop', await listen(net.createServer((c) => servePop(c))), '-ERR [SYS/TEMP] Try again later\r\n')
const servePop = (c, secure = false) => {
  let rest = '', user = '', mail = null, waiting = null
  const say = (l) => c.write(l + '\r\n', 'latin1')
  const many = (lines) => say(['+OK', ...lines.map((l) => (l.startsWith('.') ? '.' + l : l)), '.'].join('\r\n'))
  const enter = (ok) => {
    if (!ok) return say('-ERR [AUTH] Bad login')
    if (pop.busy) { pop.refused++; return say('-ERR [IN-USE] Mailbox is locked') }
    pop.busy = c; mail = [...pop.box]; say('+OK')
  }
  const run = (l) => {
    if (waiting) { const f = waiting; waiting = null; return f(l) }
    const [cmd, a, b] = l.split(' ')
    pop.log.push(cmd === 'PASS' ? 'PASS' : l)
    const m = mail?.[a - 1]
    switch (cmd) {
      case 'CAPA': return many(['UIDL', ...(pop.top ? ['TOP'] : []), ...(secure ? [] : ['STLS']), ...(pop.plain ? ['SASL LOGIN PLAIN'] : ['USER'])])
      case 'STLS': { say('+OK'); c.removeAllListeners('data'); const t = new tls.TLSSocket(c, { isServer: true, ...cert('self') }); t.on('error', () => {}); return servePop(t, true) }
      case 'USER': user = a; return say('+OK')
      case 'PASS': return enter(user === 'testuser' && l.slice(5) === 'testpass')
      case 'AUTH': waiting = (r) => enter(Buffer.from(r, 'base64').toString() === '\0testuser\0testpass'); return say('+ ')
      case 'QUIT': say('+OK'); return c.end()
    }
    if (!mail) return say('-ERR Sign in first')
    switch (cmd) {
      case 'UIDL': return many(mail.map((m, i) => `${i + 1} ${m.id}`))
      case 'LIST': return many(mail.map((m, i) => `${i + 1} ${m.raw.length}`))
      case 'RETR': return m && m.id !== pop.damaged ? many(m.raw.split('\r\n')) : say('-ERR No such message')
      case 'TOP': { if (!m || !pop.top) return say('-ERR Not possible'); const [head, ...body] = m.raw.split('\r\n\r\n'); return many([...head.split('\r\n'), '', ...body.join('\r\n\r\n').split('\r\n').slice(0, b)]) }
      default: return say('-ERR What?')
    }
  }
  if (!secure) say('+OK Ready')
  c.on('data', (d) => { const lines = (rest + d.toString('latin1')).split('\r\n'); rest = lines.pop(); lines.forEach(run) })
  c.on('error', () => {})
  c.on('close', () => { if (pop.busy === c) pop.busy = false })
}

const jmap = makeJmap(opt.jmap ?? [])
await jmap.ready
const jmapPort = await gate('jmap', await listen(jmap.server), 'HTTP/1.1 503 Service Unavailable\r\ncontent-length: 0\r\nconnection: close\r\n\r\n')

const received = []
let smtpMode = opt.smtp ?? ''
const smtp = new SMTPServer({
  authOptional: false, allowInsecureAuth: true, authMethods: ['PLAIN', 'LOGIN', 'XOAUTH2'], size: 5_000_000,
  ...cert('self'), disabledCommands: smtpMode === 'starttls' ? [] : ['STARTTLS'],
  onAuth: (a, _s, cb) => (smtpMode === 'refuse' ? cb(Object.assign(new Error('5.7.8 Bad credentials'), { responseCode: 535 })) : smtpMode === 'nosend' ? cb(Object.assign(new Error('5.7.139 Authentication unsuccessful, SmtpClientAuthentication is disabled for the Tenant.'), { responseCode: 535 })) : (a.username === 'sender' ? a.password === 'sendpass' : a.password === 'testpass') || a.accessToken === 'testtoken' ? cb(null, { user: a.username }) : cb(new Error('Bad login'))),
  onRcptTo: (a, _s, cb) => (smtpMode === 'later' ? cb(Object.assign(new Error('4.7.1 Greylisted, try again later'), { responseCode: 451 })) : a.address.startsWith('nobody@') ? cb(new Error('No such user')) : cb()),
  onData: (s, session, cb) => {
    const chunks = []
    s.on('data', (c) => chunks.push(c))
    s.on('end', () => {
      if (smtpMode === 'vanish') return session.vanish()
      received.push({ from: session.envelope.mailFrom.address, to: session.envelope.rcptTo.map((r) => r.address), raw: Buffer.concat(chunks).toString('latin1') })
      setTimeout(cb, smtpMode === 'slow' ? 800 : 0)
    })
  },
  onConnect: (session, cb) => { session.vanish = () => { for (const c of smtp.connections) c._socket.destroy() }; cb() },
})
smtp.on('error', () => {}) // clients that reject our certificate
const smtpPort = await gate('smtp', await listen(smtp.server), '421 4.7.0 Try again later\r\n')

const tokens = { requests: [], mode: 'ok', graph: 202, access: 'testtoken', scope: 'openid https://mail.google.com/' }
const web = http.createServer((req, res) => {
  // What a server that runs Bridge says about itself. It goes out without the address of whoever asks.
  if (req.url === '/.well-known/ugot-server.json') {
    cards.push(`${req.method} ${JSON.stringify(req.headers)}`)
    return res.end(JSON.stringify({ ugot_server: 1, imap: { host: '127.0.0.1', port: ports.imaps }, smtp: { host: '127.0.0.1', port: ports.smtps }, setup: 'https://127.0.0.1/setup' }))
  }
  let body = ''
  req.on('data', (c) => (body += c))
  req.on('end', () => {
    if (req.url === '/graph') {
      const answer = (status, code) => { res.statusCode = status; res.end(code && JSON.stringify({ error: { code, message: 'No.' } })) }
      if (tokens.graph !== 202 || req.headers.authorization !== 'Bearer testtoken') return answer(tokens.graph === 202 ? 401 : tokens.graph, 'ErrorAccessDenied')
      if (body === '!') return answer(400, 'ErrorMimeContentInvalidBase64String')
      received.push({ from: '', to: [], raw: Buffer.from(body, 'base64').toString('latin1') })
      return answer(202)
    }
    const q = Object.fromEntries(new URLSearchParams(body))
    tokens.requests.push(q)
    res.setHeader('content-type', 'application/json')
    if (tokens.mode === 'revoked') { res.statusCode = 400; return res.end(JSON.stringify({ error: 'invalid_grant', error_description: 'Token has been revoked.' })) }
    const claims = { aud: q.client_id, email: 'Me@Test.dev', name: 'Jay', ...tokens.claims }
    res.end(JSON.stringify({
      access_token: tokens.access, expires_in: 3600, scope: tokens.scope, refresh_token: q.grant_type === 'authorization_code' ? 'refresh-1' : 'refresh-2',
      id_token: `x.${Buffer.from(JSON.stringify(claims)).toString('base64url')}.x`,
    }))
  })
})
const cards = [], ports = {}
const webPort = await listen(web)

/** What a different mail app would do. */
const other = async (path, f) => {
  const c = new ImapFlow({ host: '127.0.0.1', port: realPort, secure: false, auth: { user: 'testuser', pass: 'testpass' }, logger: false })
  await c.connect()
  try { if (path) await c.mailboxOpen(path); return await f(c) } finally { await c.logout() }
}
const byId = (id) => ({ header: { 'message-id': id } })
const ops = {
  append: ({ path, raw }) => other(null, async (c) => { await c.append(path, Buffer.from(raw, 'latin1')) }),
  list: ({ path }) => other(path, async (c) => c.mailbox.exists ? (await c.fetchAll('1:*', { uid: true, envelope: true, flags: true })).map((m) => ({ id: m.envelope.messageId ?? '', uid: m.uid, flags: [...m.flags] })) : []),
  flag: ({ path, id, flag }) => other(path, (c) => c.messageFlagsAdd(byId(id), [flag])),
  move: ({ path, id, to }) => other(path, async (c) => { await c.messageMove(byId(id), to) }),
  delete: ({ path, id }) => other(path, (c) => c.messageDelete(byId(id))),
  folders: () => other(null, async (c) => (await c.list()).map((l) => l.path)),
  make: ({ path }) => other(null, async (c) => { await c.mailboxCreate(path) }),
  rename: ({ path, to }) => other(null, async (c) => { await c.mailboxRename(path, to) }),
  remove: ({ path }) => other(null, async (c) => { await c.mailboxDelete(path) }),
  // Labels as another app would change them. Without `set` it only tells them.
  labels: ({ path, id, set }) => {
    const m = imap.getMailbox(path).messages.find((m) => m.raw.toString().includes(`Message-ID: ${id}`))
    if (set) m['X-GM-LABELS'] = set
    return m['X-GM-LABELS']
  },
  // The server loses its index: same mail, other numbers.
  renumber: ({ path }) => {
    const box = imap.getMailbox(path)
    box.uidvalidity += 1
    box.messages.reverse()
    box.messages.forEach((m, i) => { m.uid = 101 + i })
    box.uidnext = 101 + box.messages.length
    for (const s of sockets) s.destroy()
  },
  drop: () => { for (const s of sockets) s.destroy() },
  gate: setGate,
  tries: ({ what }) => gates[what].tries,
  refuse: ({ command, answer }) => { refuse = command ? [command, answer] : null },
  cert: ({ name }) => { for (const t of encrypted) t.setSecureContext(cert(name)); smtp.updateSecureContext(cert(name)) },
  ...jmap.ops,
  popAdd: ({ id, raw }) => { pop.box.push({ id, raw }) },
  popSet: ({ set }) => { Object.assign(pop, set) },
  popRename: () => { pop.box = pop.box.map((m) => ({ ...m, id: 'new-' + m.id })) },
  popLog: () => { const l = pop.log; pop.log = []; return { log: l, refused: pop.refused, left: pop.box.map((m) => m.id) } },
  log: () => { const l = log; log = []; return l },
  cards: () => cards,
  received: () => Promise.all(received.map(async (r) => { const p = await simpleParser(Buffer.from(r.raw, 'latin1')); return { ...r, subject: p.subject, text: p.text, html: p.html, inReplyTo: p.inReplyTo, references: [p.references ?? []].flat(), files: p.attachments.map((a) => ({ name: a.filename, type: a.contentType, data: a.content.toString('latin1') })) } })),
  smtp: ({ mode }) => { smtpMode = mode },
  tokens: (o) => { Object.assign(tokens, o.set ?? {}); return tokens },
}
Object.assign(ports, { imap: imapPort, smtp: smtpPort, web: webPort, imaps: await encrypt(imapPort), smtps: await encrypt(smtpPort), pop: popPort, pops: await encrypt(popPort), jmap: jmapPort, jmaps: await encrypt(jmapPort) })
process.stdout.write(JSON.stringify(ports) + '\n')
for await (const line of readline.createInterface({ input: process.stdin })) {
  const cmd = JSON.parse(line)
  let out
  try { out = { ok: (await ops[cmd.op](cmd)) ?? null } } catch (e) { out = { error: String(e?.stack ?? e) + ' ' + (e?.responseText ?? '') } }
  process.stdout.write(JSON.stringify(out) + '\n')
}
process.exit(0)
