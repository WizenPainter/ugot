// Real IMAP, SMTP and token servers for one Rust test, driven by JSON lines on stdin.
import { createHash } from 'node:crypto'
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

// In front of every server, so that it can break the way real ones do: gone, silent with the line still open, busy, or slow.
const gates = {}
const gate = async (name, port, busy) => {
  const g = (gates[name] = { mode: 'ok', lines: new Set(), tries: 0, deaf: 0, late: 0, slow: 0, again: 0 })
  const take = (c) => {
    // Taken, but nobody will ever say anything.
    if (g.deaf > 0) { g.deaf--; return c.resume() }
    if (g.mode === 'busy') {
      const no = () => c.end(busy, () => setTimeout(() => c.destroy(), 100))
      // Over HTTP nobody listens before the question is asked.
      if (busy.startsWith('HTTP')) c.once('data', no); else no()
      return c.resume()
    }
    const s = net.connect(port, '127.0.0.1'), line = { c, s, at: Date.now(), from: c.remotePort, asked: 0, said: 0 }
    g.lines.add(line)
    if (g.late) { s.pause(); setTimeout(() => s.resume(), g.late) }
    for (const [a, b] of [[c, s], [s, c]]) {
      // Slow, and each piece as slow as it likes, but in their order.
      const queue = []
      const go = () => { while (queue.length && queue[0][0] <= Date.now()) queue.shift()[1](); if (queue.length) setTimeout(go, Math.ceil(queue[0][0] - Date.now())) }
      const later = (f) => { if (!g.slow && !queue.length) return f(); queue.push([Math.max(queue.at(-1)?.[0] ?? 0, Date.now() + Math.random() * g.slow), f]); if (queue.length === 1) setTimeout(go, Math.ceil(queue[0][0] - Date.now())) }
      a.on('data', (d) => { line[a === c ? 'asked' : 'said'] += d.length; if (g.mode === 'slow') setTimeout(() => { if (!b.destroyed) b.write(d) }, 150); else if (g.mode !== 'hang') later(() => { if (!b.destroyed) b.write(d) }) })
      a.on('end', () => { if (g.mode !== 'hang') later(() => b.end()) })
      a.on('error', () => {})
      a.on('close', () => { if (g.mode === 'down') b.destroy(); else later(() => b.destroy()); g.lines.delete(line) })
    }
  }
  g.server = net.createServer((c) => {
    g.tries++
    c.on('error', () => {})
    // Windows does not take no for an answer: it tries to connect again every half second, for two seconds. Seen from here it waits, and gets through late.
    if (g.mode !== 'down') return take(c)
    c.pause()
    let n = 0
    const t = setInterval(() => { if (c.destroyed || g.mode !== 'down' || ++n === 4) clearInterval(t); else return; if (g.mode === 'down') c.destroy(); else if (!c.destroyed) { take(c); c.resume() } }, g.again)
  })
  g.port = await listen(g.server)
  return g.port
}
// How often the line was dropped for longer.
let cuts = 0
const setGate = async ({ what, mode }) => {
  for (const name of what ? [what] : Object.keys(gates)) {
    const g = gates[name], was = g.mode
    g.mode = mode
    // What was swallowed is lost, so those lines can never work again.
    if (mode !== 'hang') for (const l of g.lines) if (mode !== 'ok' || was === 'hang') l.c.destroy()
    if (mode === 'down' && was !== 'down') { if (!g.again) g.server.close(); for (const l of g.lines) l.c.destroy() }
    if (mode !== 'down' && !g.server.listening) await new Promise((r) => g.server.listen(g.port, '127.0.0.1', r))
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
// Every copy has a name of its own here, which no client ever sees. It keeps it wherever it is moved, and Ugot's copy of it has the same one, because that
// is a move in two steps. A copy that another app makes is one more, with a new name.
let named = 0
const places = new Map(), died = new Map()
// All that was asked, and what became of every copy, from the first moment on. What went wrong once and never again can still be explained with that.
let story = []
const tell = (what) => { story.push(`${Date.now() % 1e6} ${what}`) }
const text = (m) => m.raw.toString().match(/mark\d+x/)?.[0] ?? ''
const note = (m, box) => { m.own ??= `c${++named}`; const at = `${box.path}|${box.uidvalidity}|${m.uid}`; if (places.get(at) !== m.own) tell(`   ${m.own} ${text(m)} is now ${at}`); places.set(at, m.own) }
imap.messageHandlers.push((_s, m, box) => { note(m, box); if (opt.gmail) setImmediate(() => asGmail(m, box)) })
imap.copyHandlers.push((_s, from, copy) => { copy.own = from.own })
imap.on('expunge', (box, all) => { for (const m of all) { died.set(m.own, box.path); tell(`   ${m.own} ${text(m)} has left ${box.path} ${m.uid}`) } })
const boxes = () => Object.values(imap.folderCache).filter((f) => f.messages)
const renamed = (box) => { for (const m of box.messages) note(m, box) }
// In Gmail a message is there once. In a bin it is nowhere else, and out of it always in All Mail too, whatever else shows it.
const asGmail = (m, box) => {
  const bin = (p) => /(Trash|Spam)$/.test(p), all = imap.getMailbox('[Gmail]/All Mail')
  if (!box.messages.includes(m)) return
  for (const b of boxes()) if (bin(box.path) ? b !== box : bin(b.path) || b === all && box === all) b.messages = b.messages.filter((x) => x === m || x.own !== m.own)
  if (!bin(box.path) && !all.messages.some((x) => x.own === m.own)) imap.copyMessage(all, m)
}
// With the address, or another test's server can get the same port there.
const realPort = await new Promise((r) => imap.listen(0, '127.0.0.1', () => r((imap.server ?? imap).address().port)))

// Where Proton Mail Bridge (gluon) answers unlike others: it looks for no numbers in an empty folder, `n:*` never means an
// older message, new folders go into "Folders" or "Labels", and one that exists is refused without a code.
const asBridge = (line, open) => {
  const [, tag, from] = line.match(/^(\S+) UID SEARCH UID (\d+):\*$/) ?? []
  if (tag) {
    const all = imap.getMailbox(open)?.messages ?? []
    if (!all.length) return `${tag} NO no such message\r\n`
    if (all.every((m) => m.uid < from)) return `* SEARCH\r\n${tag} OK SEARCH\r\n`
  }
  const [, read, low] = line.match(/^(\S+) UID FETCH (\d+):\* /) ?? []
  if (read && (imap.getMailbox(open)?.messages ?? []).every((m) => m.uid < low)) return `${read} OK FETCH\r\n`
  const among = (set) => (u) => set.split(',').some((r) => { const [a, b = a] = r.split(':').map(Number); return u >= a && u <= b })
  // A message is in a folder or under a label only once. Copied there again, it gets a new number (gluon, `actionAddMessagesToMailbox`).
  const [, copied, into] = line.match(/^\S+ UID COPY (\S+) "(.*)"$/) ?? []
  const target = copied && into !== open && imap.getMailbox(into)
  if (target) {
    const again = new Set(imap.getMailbox(open).messages.filter((m) => among(copied)(m.uid)).map((m) => m.raw.toString()))
    target.messages = target.messages.filter((m) => !again.has(m.raw.toString()))
  }
  // What is erased in Trash is gone, unless it has a star or a label. From anywhere else it only leaves that folder.
  const [, , set] = line.match(/^(\S+) UID EXPUNGE (\S+)$/) ?? []
  if (set && open === 'Trash') {
    const chosen = among(set)
    const id = (m) => m.raw.toString().match(/^Message-ID: (.*?)\r?$/im)?.[1]
    const labelled = new Set(Object.values(imap.folderCache ?? {}).filter((f) => f.path.startsWith('Labels/')).flatMap((f) => f.messages.map(id)))
    const gone = new Set(imap.getMailbox(open).messages.filter((m) => chosen(m.uid) && m.flags.includes('\\Deleted') && !m.flags.includes('\\Flagged')).map(id).filter((i) => !labelled.has(i)))
    const all = imap.getMailbox('All Mail')
    all.messages = all.messages.filter((m) => !gone.has(id(m)))
  }
  const [, made, path] = line.match(/^(\S+) CREATE "(.*)"$/) ?? []
  if (made && !/^(Folders|Labels)\/./.test(path)) return `${made} NO invalid mailbox name: operation not allowed\r\n`
  if (made && imap.getMailbox(path)) return `${made} NO a mailbox with that name already exists\r\n`
}

// Sits in front of the server to record what the client says and to cut its line.
let log = []
let refuse = null // [command, answer, only in this folder]
let pause = null // [command, ms]: does it at once and answers that much later, once
let after = null // [command, next command, folder, mail]: the same before the second of two
let before = null // [command, folder, mail]: another app puts it there just before the server hears this command, once
let hide = null // [folder, broken]: the list leaves this one out, or its line cannot be read
let late = null // [command, ms]: every answer to it takes that long
let closed = null // a folder that does not open, whatever else is refused
const sockets = new Set()
let lineNo = 0
const front = net.createServer((c) => {
  const s = net.connect(realPort, '127.0.0.1')
  sockets.add(c)
  log.push('CONNECT')
  let rest = '', open = ''
  const line = ++lineNo
  tell(`${line} CONNECT`)
  c.on('data', (d) => { const lines = (rest + d.toString('latin1')).split('\r\n'); rest = lines.pop(); log.push(...lines); for (const l of lines) if (!/AUTHENTICATE|LOGIN/.test(l)) tell(`${line} ${l}`)
    for (const l of lines) open = l.match(/^\S+ (?:SELECT|EXAMINE) "(.*)"$/)?.[1] ?? open
    const own = opt.bridge && lines.map((l) => asBridge(l, open)).find(Boolean)
    if (own) return c.write(own)
    if (before && lines.some((l) => new RegExp(`^\\S+ (?:${before[0]})`).test(l))) { const [, path, raw] = before; before = null; return ops.append({ path, raw }).then(() => s.write(d)) }
    if (after && !after.near && lines.some((l) => l.endsWith(after.command))) after.near = true
    else if (after?.near && lines.some((l) => l.endsWith(after.then))) { const { path, raw } = after; after = null; return ops.append({ path, raw }).then(() => s.write(d)) }
    if (pause && lines.some((l) => new RegExp(`^\\S+ (?:${pause[0]})`).test(l))) { const ms = pause[1]; pause = null; s.unpipe(c); s.pause(); setTimeout(() => s.pipe(c), ms); return s.write(d) }
    const shut = closed && lines.find((l) => /^\S+ (?:SELECT|EXAMINE|STATUS) /.test(l) && l.includes(` "${closed}"`))
    if (shut) return c.write(`${shut.split(' ')[0]} NO [UNAVAILABLE] Not now\r\n`)
    if (late && lines.some((l) => new RegExp(`^\\S+ (?:${late[0]})`).test(l))) { setTimeout(() => s.write(d), late[1]); return }
    const no = refuse && (!refuse[2] || refuse[2] === open) && lines.find((l) => new RegExp(`^\\S+ (?:${refuse[0]})`).test(l))
    // The line drops when this is asked, before or after the server does it. With DOWN there is no other line until the gate opens.
    if (no) tell(`${line} answered with ${refuse[1]}`)
    // Never answers, and the line stays.
    if (no && refuse[1] === 'SILENT') return
    // The app stands still, as on a phone that has put it aside. When it goes on, the line is gone.
    if (no && refuse[1] === 'ASIDE') { process.kill(process.ppid, 'SIGSTOP'); setTimeout(() => { c.destroy(); process.kill(process.ppid, 'SIGCONT') }, 4500); return }
    if (no && refuse[1].startsWith('CUT')) { const after = refuse[1].startsWith('CUT AFTER'), down = refuse[1].endsWith('DOWN'), cut = async () => { c.destroy(); if (down) { await setGate({ what: 'imap', mode: 'down' }); cuts += 1 } }; if (!refuse[1].endsWith('ALWAYS')) refuse = null; s.unpipe(c); if (after) { s.write(d); return setTimeout(cut, 100) } return cut() }
    // Does it, and nobody ever hears that it is done.
    if (no && refuse[1] === 'MUTE') { const tag = no.split(' ')[0]; refuse = null; s.unpipe(c); s.on('data', (d) => { if (!d.toString('latin1').split('\r\n').some((l) => l.startsWith(tag + ' '))) c.write(d) }); s.resume(); return s.write(d) }
    const list = !no && hide && lines.find((l) => /^\S+ LIST /.test(l))
    if (list) {
      const [tag, [path, broken]] = [list.split(' ')[0], hide]
      let all = ''
      const take = (d) => {
        all += d.toString('latin1')
        if (!all.split('\r\n').some((l) => l.startsWith(tag + ' '))) return
        s.off('data', take)
        const named = (l) => l.startsWith('* LIST ') && (l.endsWith(` "${path}"`) || l.endsWith(` ${path}`))
        c.write(all.split('\r\n').flatMap((l) => (!named(l) ? [l] : broken ? [l.replace(/"?([^" ]*)"?$/, '($1')] : [])).join('\r\n'), 'latin1')
        s.pipe(c)
      }
      s.unpipe(c); s.on('data', take); s.resume()
      return s.write(d)
    }
    // An answer of its own.
    if (no && refuse[1].startsWith('* ')) return c.write(`${refuse[1]}\r\n${no.split(' ')[0]} OK FETCH\r\n`)
    no ? c.write(`${no.split(' ')[0]} ${refuse[1]}\r\n`) : s.write(d)
  })
  c.on('end', () => s.end())
  // Bridge says what it is before anything else.
  if (opt.bridge) s.once('data', (d) => { c.write(d.toString('latin1').replace('Hoodiecrow ready for rumble', 'Proton Mail Bridge 03.23.01 - gluon session ID 1'), 'latin1'); s.pipe(c) })
  else if (opt.nocopyuid) s.on('data', (d) => c.write(d.toString('latin1').replace(/\[COPYUID [^\]]*\] ?/g, ''), 'latin1'))
  else s.pipe(c)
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

const jmap = makeJmap(opt.jmap ?? [], opt.me)
await jmap.ready
const jmapPort = await gate('jmap', await listen(jmap.server), 'HTTP/1.1 503 Service Unavailable\r\ncontent-length: 0\r\nconnection: close\r\n\r\n')

const received = []
let smtpMode = opt.smtp ?? '', slow = 800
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
      setTimeout(cb, smtpMode === 'slow' ? slow : 0)
    })
  },
  onConnect: (session, cb) => { session.vanish = () => { for (const c of smtp.connections) c._socket.destroy() }; cb() },
})
smtp.on('error', () => {}) // clients that reject our certificate
const smtpPort = await gate('smtp', await listen(smtp.server), '421 4.7.0 Try again later\r\n')

const asked = [], challenges = {}
const tokens = { requests: [], mode: 'ok', auth: 'ok', graph: 202, access: 'testtoken', scope: 'openid https://mail.google.com/' }
const web = http.createServer((req, res) => {
  // What a server that runs Bridge says about itself. It goes out without the address of whoever asks.
  if (req.url === '/.well-known/ugot-server.json') {
    cards.push(`${req.method} ${JSON.stringify(req.headers)}`)
    return res.end(JSON.stringify({ ugot_server: 1, imap: { host: '127.0.0.1', port: ports.imaps }, smtp: { host: '127.0.0.1', port: ports.smtps }, setup: 'https://127.0.0.1/setup' }))
  }
  // Google's page, where the user has already said yes. Whatever Google keeps on its own page never sends the browser back.
  const at = new URL(req.url, 'http://127.0.0.1')
  if (at.pathname === '/auth') {
    const q = Object.fromEntries(at.searchParams)
    asked.push(q)
    const wrong = q.response_type !== 'code' || q.code_challenge_method !== 'S256' || !q.code_challenge || !/^http:\/\/127\.0\.0\.1:\d+$/.test(q.redirect_uri) || !q.scope?.split(' ').includes('https://mail.google.com/')
    if (wrong || tokens.auth === 'page') { res.statusCode = wrong ? 400 : 403; return res.end('Access blocked') }
    const back = new URL(q.redirect_uri)
    back.searchParams.set('state', q.state)
    if (tokens.auth !== 'ok') back.searchParams.set('error', tokens.auth)
    else { const code = `4/${asked.length}`; challenges[code] = q; back.searchParams.set('code', code); back.searchParams.set('scope', tokens.scope) }
    res.statusCode = 302
    res.setHeader('location', back.href)
    return res.end()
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
    if (tokens.mode !== 'ok') { res.statusCode = 400; return res.end(JSON.stringify({ error: tokens.mode, error_description: 'No.' })) }
    const given = challenges[q.code]
    if (given && (given.client_id !== q.client_id || given.redirect_uri !== q.redirect_uri || given.code_challenge !== createHash('sha256').update(q.code_verifier ?? '').digest('base64url'))) { res.statusCode = 400; return res.end(JSON.stringify({ error: 'invalid_grant' })) }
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
const emptied = {}, hidden = {}
let shifted = null
const byId = (id) => ({ header: { 'message-id': id } })
const ops = {
  append: ({ path, raw, date }) => other(null, async (c) => { await c.append(path, Buffer.from(raw, 'latin1'), [], date && new Date(date)) }),
  list: ({ path }) => other(path, async (c) => c.mailbox.exists ? (await c.fetchAll('1:*', { uid: true, envelope: true, flags: true })).map((m) => ({ id: m.envelope.messageId ?? '', uid: m.uid, flags: [...m.flags] })) : []),
  flag: ({ path, id, flag }) => other(path, (c) => c.messageFlagsAdd(byId(id), [flag])),
  move: ({ path, id, to }) => other(path, async (c) => { await c.messageMove(byId(id), to) }),
  copy: ({ path, id, to }) => other(path, async (c) => { await c.messageCopy(byId(id), to) }),
  moveUid: ({ path, uid, to }) => other(path, async (c) => { await c.messageMove(`${uid}`, to, { uid: true }) }),
  // The server gives copies a new time of arrival.
  redate: ({ path }) => { for (const m of imap.getMailbox(path).messages) m.internaldate = imap.formatInternalDate(new Date(new Date(m.internaldate.replace(/^(\d+)-(\w+)-(\d+)/, '$1 $2 $3')).getTime() + 1234000)) },
  // Its mail shows only later, under the numbers it has.
  hide: ({ path }) => { const box = imap.getMailbox(path); hidden[path] = box.messages; box.messages = [] },
  show: ({ path }) => { const box = imap.getMailbox(path); box.messages = [...(hidden[path] ?? []), ...box.messages]; for (const s of sockets) s.destroy() },
  // Another app erases what is marked.
  expunge: ({ path }) => { const box = imap.getMailbox(path); box.messages = box.messages.filter((m) => !m.flags.includes('\\Deleted')); for (const s of sockets) s.destroy() },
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
    renamed(box)
    for (const s of sockets) s.destroy()
  },
  // The same, with numbers from 1, so that an old number now means another message.
  shuffle: ({ path }) => {
    const box = imap.getMailbox(path)
    box.uidvalidity += 1
    box.messages.reverse()
    box.messages.forEach((m, i) => { m.uid = 1 + i })
    box.uidnext = 1 + box.messages.length
    renamed(box)
    for (const s of sockets) s.destroy()
  },
  // An empty server again, for the next round of a test.
  clear: () => {
    refuse = hide = closed = late = null; log = []
    for (const box of Object.values(imap.folderCache)) if (box.messages) { box.messages = []; box.uidvalidity += 1; box.uidnext = 1 }
    for (const s of sockets) s.destroy()
    places.clear(); died.clear(); story = []
    jmap.ops.jmapClear()
  },
  // Every message in every folder.
  everything: () => Object.values(imap.folderCache).flatMap((f) => (f.messages ?? []).map((m) => [[f.path], m.raw.toString()])),
  // What another app does to one message, known by what is in it. Tells whether it was there.
  // Whether that one is there now. If Ugot was faster (`late`: just now), there was nothing left to take, though the server says OK, and what is there is Ugot's.
  shift: ({ path, has, to, copy, late }) => other(path, async (c) => {
    const m = imap.getMailbox(path).messages.find((m) => m.raw.toString().includes(has)), box = imap.getMailbox(to), uid = m?.uid
    if (!m) return false
    if (late) await other(path, (d) => d.messageMove(`${uid}`, to, { uid: true }))
    const r = await c[copy ? 'messageCopy' : 'messageMove'](`${uid}`, to, { uid: true })
    if (!r || !(c.capabilities.has('UIDPLUS') ? r.uidMap?.has(uid) : box.messages.some((m) => m.raw.toString().includes(has)))) return false
    const made = copy && box.messages.find((x) => x.uid === r.uidMap?.get(uid))
    // Under a label it is the same letter.
    if (made && !to.startsWith('Labels/')) { made.own = null; note(made, box) }
    shifted = (made || m).own
    return true
  }),
  // Which one that was, which one ever had this number, and all there are, with every place, what is in them, and from where the others were erased.
  shifted: () => shifted,
  story: () => story,
  tell: ({ what }) => tell(`-- ${what}`),
  whose: ({ places: all }) => all.map((p) => places.get(p) ?? null),
  copies: () => {
    const all = new Map()
    for (const b of boxes()) for (const m of b.messages) all.has(m.own) ? all.get(m.own)[1].push(b.path) : all.set(m.own, [m.own, [b.path], m.raw.toString()])
    return { all: [...all.values()], died: Object.fromEntries(died) }
  },
  raws: ({ path }) => imap.getMailbox(path)?.messages.map((m) => m.raw.toString()) ?? null,
  // Everything is numbered anew, and comes back bit by bit: `n` more messages, the latest first. As Bridge does after it lost its cache.
  rebuild: ({ path }) => { const box = imap.getMailbox(path); emptied[path] = box.messages; box.messages = []; box.uidvalidity += 1; box.uidnext = 1; for (const s of sockets) s.destroy() },
  refill: ({ path, n }) => {
    const box = imap.getMailbox(path)
    emptied[path].sort((a, b) => new Date(a.internaldate) - new Date(b.internaldate))
    for (const m of emptied[path].splice(-n).reverse()) { m.uid = box.uidnext++; box.messages.push(m) }
  },
  drop: () => { for (const s of sockets) s.destroy() },
  gate: setGate,
  cuts: () => cuts,
  tries: ({ what }) => gates[what].tries,
  // The next lines nobody answers, and how long every line waits for the first word.
  greet: ({ what, deaf = 0, late = 0 }) => { Object.assign(gates[what], { deaf, late }) },
  line: ({ what, slow = 0, again = 0 }) => { Object.assign(gates[what], { slow, again }) },
  gates: () => Object.fromEntries(Object.entries(gates).map(([n, g]) => [n, { mode: g.mode, tries: g.tries, lines: g.lines.size, open: [...g.lines].map((l) => ({ from: l.from, ms: Date.now() - l.at, asked: l.asked, said: l.said, through: l.s.readyState })), listening: g.server.listening }])),
  refuse: ({ command, answer, path }) => { refuse = command ? [command, answer, path] : null },
  unlist: ({ path, broken }) => { hide = path ? [path, broken] : null },
  late: ({ command, ms }) => { late = command ? [command, ms] : null },
  strike: ({ path, uid }) => { const box = imap.getMailbox(path), n = box.messages.findIndex((m) => m.uid === uid); if (n >= 0) box.messages.splice(n, 1); return n >= 0 },
  close: ({ path }) => { closed = path ?? null },
  pause: ({ command, ms }) => { pause = [command, ms] },
  after: (a) => { after = { ...a } },
  before: ({ command, path, raw }) => { before = [command, path, raw] },
  cert: ({ name }) => { for (const t of encrypted) t.setSecureContext(cert(name)); smtp.updateSecureContext(cert(name)) },
  ...jmap.ops,
  popAdd: ({ id, raw }) => { pop.box.push({ id, raw }) },
  popSet: ({ set }) => { Object.assign(pop, set) },
  popBox: () => pop.box.map((m) => m.raw),
  popRename: () => { pop.box = pop.box.map((m) => ({ ...m, id: 'new-' + m.id })) },
  popLog: () => { const l = pop.log; pop.log = []; return { log: l, refused: pop.refused, left: pop.box.map((m) => m.id) } },
  log: () => { const l = log; log = []; return l },
  cards: () => cards,
  asked: () => asked,
  received: () => Promise.all(received.map(async (r) => { const p = await simpleParser(Buffer.from(r.raw, 'latin1')); return { ...r, subject: p.subject, text: p.text, html: p.html, inReplyTo: p.inReplyTo, references: [p.references ?? []].flat(), files: p.attachments.map((a) => ({ name: a.filename, type: a.contentType, data: a.content.toString('latin1') })) } })),
  smtp: ({ mode, ms = 800 }) => { smtpMode = mode; slow = ms },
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
