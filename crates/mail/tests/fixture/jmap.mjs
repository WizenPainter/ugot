// A small JMAP server after RFC 8620 and 8621, as strict as the RFCs where it matters to the client.
import http from 'node:http'
import { simpleParser } from 'mailparser'

export const makeJmap = (raws, me = 'me@test.dev') => {
  const boxes = [{ id: 'Pi', name: 'Inbox', role: 'inbox' }, { id: 'Ps', name: 'Sent', role: 'sent' }, { id: 'Pt', name: 'Trash', role: 'trash' }, { id: 'Pd', name: 'Drafts', role: 'drafts' }, { id: 'Pw', name: 'Work', role: null }]
  for (const b of boxes) b.parentId = null
  const emails = new Map(), blobs = new Map(), streams = new Set(), changes = []
  const o = { token: null, submit: 'ok', canSend: true, patches: true, push: true, floor: 0, requests: [], calls: [], sent: [], maxGet: 10 }
  let next = 1, shifted = null
  // From where each was erased, and all that were ever here.
  const died = {}, ever = new Set(), names = (e) => Object.keys(e.mailboxIds).map((b) => boxes.find((x) => x.id === b).name)
  // The last questions: when, what, and how long until the answer or the end of the line. Null while neither has come.
  const trail = []
  const blob = (data) => { const id = `B${next++}`; blobs.set(id, data); return id }
  const changed = (kind, id) => { changes.push({ kind, id }); for (const s of streams) s.write(`event: state\ndata: ${JSON.stringify({ '@type': 'StateChange', changed: { A1: { Email: `${changes.length}` } } })}\n\n`) }
  const add = async (raw, mailboxIds = { Pi: true }, keywords = {}, receivedAt) => {
    const data = Buffer.from(raw, 'latin1'), p = await simpleParser(data)
    const id = `M${next++}`
    emails.set(id, {
      id, blobId: blob(data), mailboxIds, keywords, size: data.length, receivedAt: (receivedAt ? new Date(receivedAt) : p.date ?? new Date()).toISOString().replace(/\.\d+Z/, 'Z'), messageId: p.messageId, p,
      attachments: p.attachments.map((a) => ({ blobId: blob(a.content), name: a.filename ?? null, type: a.contentType, size: a.size, cid: a.contentId?.replace(/[<>]/g, '') ?? null, disposition: a.contentDisposition ?? null })),
      headers: data.toString('latin1').split('\r\n\r\n')[0].replace(/\r\n(?=\s)/g, '').split('\r\n').map((h) => ({ name: h.slice(0, h.indexOf(':')), value: h.slice(h.indexOf(':') + 1) })),
    })
    ever.add(id)
    changed('created', id)
    return id
  }
  // A query as RFC 8621 has it. Words in quotes are one phrase.
  const people = (v) => (v?.value ?? []).map((x) => ({ name: x.name || null, email: x.address }))
  const said = (v) => (v ?? []).map((x) => `${x.name ?? ''} ${x.email}`).join(' ')
  const seen = (e) => ({ subject: e.p.subject ?? null, from: people(e.p.from), to: people(e.p.to), cc: people(e.p.cc), sentAt: e.p.date?.toISOString() ?? null, preview: (e.p.text ?? '').slice(0, 100), messageId: e.messageId ? [e.messageId.replace(/^<|>$/g, '')] : null })
  const fits = (e, f) => {
    if (f.operator) { const r = f.conditions.map((c) => fits(e, c)); if (!r.length) fail('invalidArguments', 'conditions'); return f.operator === 'AND' ? r.every(Boolean) : f.operator === 'OR' ? r.some(Boolean) : f.operator === 'NOT' ? !r.some(Boolean) : fail('invalidArguments', 'operator') }
    const s = seen(e), has = (text, v) => { const m = v.match(/^"([^"]*)"$/) ?? fail('unsupportedFilter', v); return (text ?? '').toLowerCase().includes(m[1].toLowerCase()) }
    return Object.entries(f).every(([k, v]) => {
      switch (k) {
        case 'inMailbox': return !!e.mailboxIds[v]
        case 'after': case 'before': if (!/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$/.test(v)) fail('invalidArguments', k); return k === 'after' ? e.receivedAt >= v : e.receivedAt < v
        case 'minSize': return e.size >= v
        case 'hasAttachment': return !!e.attachments.length === v
        case 'hasKeyword': return !!e.keywords[v]
        case 'notKeyword': return !e.keywords[v]
        case 'text': return has([s.subject, said(s.from), said(s.to), said(s.cc), e.p.text].join('\n'), v)
        case 'subject': return has(s.subject, v)
        case 'from': case 'to': case 'cc': return has(said(s[k]), v)
        default: return fail('unsupportedFilter', k)
      }
    })
  }
  const fail = (type, description) => { throw { type, description } }
  const bodies = (e, a) => {
    if (!a.fetchTextBodyValues) return {}
    const cut = (s) => ({ value: s.slice(0, a.maxBodyValueBytes || undefined), isTruncated: false, isEncodingProblem: false })
    return { textBody: [e.p.text ? { partId: '1', type: 'text/plain' } : { partId: '2', type: 'text/html' }], htmlBody: [e.p.html ? { partId: '2', type: 'text/html' } : { partId: '1', type: 'text/plain' }], bodyValues: { 1: cut(e.p.text ?? ''), ...(e.p.html ? { 2: cut(e.p.html) } : {}) } }
  }
  const patch = (e, p) => {
    const c = structuredClone({ mailboxIds: e.mailboxIds, keywords: e.keywords })
    for (const [k, v] of Object.entries(p)) {
      const [top, sub] = k.split('/')
      if (!(top in c)) fail('invalidPatch', k)
      if (sub === undefined) c[top] = v
      else if (v === null) delete c[top][sub]
      else if (v === true) c[top][sub] = true
      else fail('invalidPatch', k)
    }
    if (!Object.keys(c.mailboxIds).length || Object.keys(c.mailboxIds).some((b) => !boxes.find((x) => x.id === b))) fail('invalidProperties', 'mailboxIds')
    Object.assign(e, c)
    changed('updated', e.id)
  }
  const each = async (map, f) => { const ok = {}, no = {}; for (const [k, v] of Object.entries(map ?? {})) { try { ok[k] = await f(k, v) } catch (e) { if (!e.type) throw e; no[k] = e } } return [Object.keys(ok).length ? ok : null, Object.keys(no).length ? no : null] }
  const methods = {
    'Mailbox/get': () => ({ list: boxes, notFound: [], state: '1' }),
    'Mailbox/set': async (a) => { const [created, notCreated] = await each(a.create, (_k, v) => { if (v.role && !o.patches) fail('invalidProperties', 'role'); const b = { role: null, parentId: null, ...v, id: `P${next++}` }; boxes.push(b); return { id: b.id } })
      const [updated, notUpdated] = await each(a.update, (id, p) => { const b = boxes.find((x) => x.id === id) ?? fail('notFound'); if (o.refuse) fail('forbidden', o.refuse); Object.assign(b, p); return null })
      const [destroyed, notDestroyed] = await each(Object.fromEntries((a.destroy ?? []).map((id) => [id, 1])), (id) => {
        const i = boxes.findIndex((x) => x.id === id)
        if (i < 0) fail('notFound')
        if (boxes.some((x) => x.parentId === id)) fail('mailboxHasChild')
        if (!a.onDestroyRemoveEmails && [...emails.values()].some((e) => e.mailboxIds[id])) fail('mailboxHasEmail')
        boxes.splice(i, 1)
      })
      return { created, notCreated, updated, notUpdated, destroyed: destroyed && Object.keys(destroyed), notDestroyed }
    },
    'Email/get': (a) => {
      if (a.ids.length > o.maxGet) fail('requestTooLarge')
      const list = a.ids.map((i) => emails.get(i)).filter(Boolean)
      // What another app does right after the look that decides about the erasing.
      if (o.looked && a.properties.join() === 'id,mailboxIds,keywords' && list.some((e) => e.messageId === o.looked[0])) { const [id, p] = o.looked; o.looked = null; setImmediate(() => { for (const e of byId(id)) patch(e, p) }) }
      return { state: `${changes.length}`, notFound: a.ids.filter((i) => !emails.has(i)), list: list.map((e) => { const all = { ...e, ...seen(e), ...bodies(e, a) }; return Object.fromEntries(['id', ...a.properties].map((p) => { if (!(p in all)) fail('invalidArguments', p); return [p, all[p]] })) }) }
    },
    'Email/query': (a) => {
      if (o.noSearch && a.filter.operator) fail('unsupportedFilter')
      const all = [...emails.values()].filter((e) => fits(e, a.filter)).sort((x, y) => (x.receivedAt < y.receivedAt ? 1 : -1))
      return { queryState: `${changes.length}`, ids: all.slice(a.position, a.position + Math.min(a.limit, 7)).map((e) => e.id), position: a.position }
    },
    'Email/changes': (a) => {
      const from = Number(a.sinceState)
      if (from < o.floor) fail('cannotCalculateChanges')
      const part = changes.slice(from, from + Math.min(a.maxChanges, 5))
      const last = new Map()
      for (const c of part) { const was = last.get(c.id); last.set(c.id, c.kind === 'updated' && was === 'created' ? 'created' : c.kind) }
      const of = (k) => [...last].filter(([, v]) => v === k).map(([id]) => id)
      return { oldState: a.sinceState, newState: `${from + part.length}`, hasMoreChanges: from + part.length < changes.length, created: of('created'), updated: of('updated'), destroyed: of('destroyed') }
    },
    'Email/set': async (a) => {
      if (o.broken) fail('serverFail')
      if ((a.update || a.destroy) && o.loseAll === 2) throw 'vanish'
      // The line drops at the n-th change, which is not carried out. A while later, so that a test can close the gate.
      if ((a.update || a.destroy) && o.loseAt && !--o.loseAt) { await new Promise((r) => setTimeout(r, o.loseAfter ?? 700)); throw 'vanish' }
      // What another app does at the worst moment, after the look and before the erasing.
      if (a.destroy && o.between) { const [id, p] = o.between; o.between = null; for (const e of byId(id)) patch(e, p) }
      if (a.ifInState != null && o.busy) fail('stateMismatch')
      if (a.ifInState != null && a.ifInState !== `${changes.length}`) fail('stateMismatch')
      const oldState = `${changes.length}`
      const [updated, notUpdated] = await each(a.update, (id, p) => { const e = emails.get(id) ?? fail('notFound'); if (o.refuse) fail('forbidden', o.refuse); patch(e, p); return null })
      const no = {}
      for (const id of a.destroy ?? []) if (o.refuse) no[id] = { type: 'forbidden', description: o.refuse }; else if (emails.has(id)) { died[id] = names(emails.get(id)).sort((a, b) => /Trash|Junk/.test(a) - /Trash|Junk/.test(b))[0]; emails.delete(id); changed('destroyed', id) } else no[id] = { type: 'notFound' }
      // Done, but the answer gets lost.
      if ((a.update || a.destroy) && o.loseAll) throw 'vanish'
      if (a.destroy && o.vanish || a.update && o.lose) { o.vanish = o.lose = false; throw 'vanish' }
      return { oldState, newState: `${changes.length}`, updated, notUpdated, destroyed: a.destroy?.filter((id) => !no[id]) ?? null, notDestroyed: Object.keys(no).length ? no : null }
    },
    'Email/import': async (a) => { const [created, notCreated] = await each(a.emails, async (_k, v) => { const b = blobs.get(v.blobId) ?? fail('blobNotFound'); return { id: await add(b.toString('latin1'), v.mailboxIds, v.keywords, Date.now()) } }); return { created, notCreated } },
    'Identity/get': () => ({ list: [{ id: 'I1', email: me, name: 'Jay' }] }),
    'EmailSubmission/set': async (a, extra) => {
      if (o.submit === 'vanish') { o.sent.push(null); throw 'vanish' }
      const [created, notCreated] = await each(a.create, (_k, s) => {
        const e = emails.get(s.emailId) ?? fail('emailNotFound'), bad = s.envelope.rcptTo.map((r) => r.email).filter((r) => r.startsWith('nobody@'))
        if (s.identityId !== 'I1' || s.envelope.mailFrom.email !== me) fail('forbiddenMailFrom')
        if (bad.length && o.onRefuse) patch(e, o.onRefuse)
        if (bad.length) throw { type: 'invalidRecipients', invalidRecipients: bad }
        o.sent.push({ to: s.envelope.rcptTo.map((r) => r.email), raw: blobs.get(e.blobId).toString('latin1') })
        return { id: `S${next++}`, emailId: e.id }
      })
      for (const [k, p] of Object.entries(a.onSuccessUpdateEmail ?? {})) { const s = created?.[k.slice(1)]; if (s) { patch(emails.get(s.emailId), p); extra.push(['Email/set', { updated: { [s.emailId]: null } }]) } }
      return { created, notCreated }
    },
  }
  const server = http.createServer((req, res) => {
    const chunks = []
    req.on('data', (c) => chunks.push(c))
    req.on('end', async () => {
      const url = new URL(req.url, `http://${req.headers.host}`), auth = req.headers.authorization
      o.requests.push([req.method, url.pathname, auth ? auth.split(' ')[0] : ''])
      const t = { at: Date.now(), what: `${req.method} ${url.pathname}`, from: req.socket.remotePort, answered: null, closed: null }
      trail.push(t); if (trail.length > 20) trail.shift()
      res.on('finish', () => { t.answered = Date.now() - t.at }); res.on('close', () => { t.closed = Date.now() - t.at })
      const say = (status, v, type = 'application/json') => { res.writeHead(status, { 'content-type': type }); res.end(Buffer.isBuffer(v) ? v : JSON.stringify(v)) }
      if (url.pathname === '/.well-known/jmap') { res.writeHead(307, { location: '/jmap/session' }); return res.end() }
      if (url.pathname === '/lost') { res.writeHead(307, { location: 'http://127.0.0.1:1/jmap' }); return res.end() }
      if (auth !== (o.token ? `Bearer ${o.token}` : `Basic ${btoa('testuser:testpass')}`)) return say(401, { type: 'about:blank', status: 401, detail: 'Bad credentials' })
      const cap = { 'urn:ietf:params:jmap:core': { maxObjectsInGet: o.maxGet, maxObjectsInSet: 3 }, 'urn:ietf:params:jmap:mail': {}, ...(o.canSend ? { 'urn:ietf:params:jmap:submission': {} } : {}) }
      if (url.pathname === '/jmap/session') return say(200, { capabilities: cap, accounts: { A1: { name: 'x', isPersonal: true, isReadOnly: false, accountCapabilities: cap } }, primaryAccounts: { 'urn:ietf:params:jmap:mail': 'A1' }, username: 'x', apiUrl: '/jmap/api', downloadUrl: '/jmap/download/{accountId}/{blobId}/{name}?type={type}', uploadUrl: '/jmap/upload/{accountId}/', eventSourceUrl: o.push ? '/jmap/events?types={types}&closeafter={closeafter}&ping={ping}' : '', state: '1' })
      if (url.pathname.startsWith('/jmap/download/A1/')) { const b = blobs.get(url.pathname.split('/')[4]); return b ? say(200, b, 'application/octet-stream') : say(404, {}) }
      if (url.pathname === '/jmap/upload/A1/') return say(201, { accountId: 'A1', blobId: blob(Buffer.concat(chunks)), type: req.headers['content-type'], size: 1 })
      if (url.pathname === '/jmap/events') { res.writeHead(200, { 'content-type': 'text/event-stream; charset=utf-8' }); res.write('event: ping\ndata: {"interval":60}\n\n'); streams.add(res); res.on('close', () => streams.delete(res)); return }
      if (url.pathname !== '/jmap/api') return say(404, {})
      const body = JSON.parse(Buffer.concat(chunks)), out = []
      for (const [name, args, id] of body.methodCalls) {
        o.calls.push(name)
        tell(name, name === 'Email/set' ? { ifInState: args.ifInState, update: args.update, destroy: args.destroy } : name === 'Email/get' ? args.ids : '')
        // It hangs on the way, and gets here when a good deal has happened.
        while (o.hold === name) await new Promise((r) => setTimeout(r, 5))
        const extra = []
        try {
          const need = name.startsWith('Emails') || name.startsWith('Identity') || name.startsWith('EmailSubmission') ? 'urn:ietf:params:jmap:submission' : 'urn:ietf:params:jmap:mail'
          if (!body.using.includes(need)) fail('unknownMethod', need)
          if (args.accountId !== 'A1') fail('accountNotFound')
          out.push([name, { accountId: 'A1', ...(await methods[name](args, extra)) }, id], ...extra.map(([n, v]) => [n, v, id]))
        } catch (e) { if (e === 'vanish') return req.socket.destroy(); if (!e.type) console.error(e); out.push(['error', e.type ? e : { type: 'serverFail' }, id]) }
      }
      say(200, { methodResponses: out, sessionState: '1' })
    })
  })
  // All that was asked, and what else happened, with the state it met.
  const story = []
  const tell = (...what) => { story.push(`${Date.now() % 1e6} ${what.map((x) => (typeof x === 'string' ? x : JSON.stringify(x))).join(' ')} at ${changes.length}`); }
  const byId = (id) => [...emails.values()].filter((e) => e.messageId === id)
  const box = (name) => boxes.find((b) => b.name === name)?.id
  const ops = {
    jmapTrail: () => trail,
    jmapShifted: () => shifted,
    jmapEver: () => [...ever],
    jmapAll: () => ({ all: [...emails.values()].map((e) => [e.id, names(e), blobs.get(e.blobId).toString('latin1')]), died }),
    jmapStory: () => story.splice(0),
    jmapTell: ({ what }) => tell('--', what),
    // Every copy with this in it, by what only the server calls it, and where it is.
    jmapCopies: ({ has }) => [...emails.values()].filter((e) => blobs.get(e.blobId).toString('latin1').includes(has)).map((e) => [e.id, Object.keys(e.mailboxIds).map((b) => boxes.find((x) => x.id === b).name).join()]),
    jmapClear: () => { for (const id of emails.keys()) changed('destroyed', id); emails.clear(); for (let i = boxes.length; i--;) if (boxes[i].name.startsWith('Fresh')) boxes.splice(i, 1); Object.assign(o, { refuse: null, vanish: false, lose: false, between: null }) },
    jmapEverything: () => [...emails.values()].map((e) => [Object.keys(e.mailboxIds).map((b) => boxes.find((x) => x.id === b).name), blobs.get(e.blobId).toString('latin1')]),
    // What another app does to one message, known by what is in it. Tells whether it was there.
    jmapShift: ({ id, from, has, to, both }) => {
      const e = [...emails.values()].find((e) => (!id || e.id === id) && Object.keys(e.mailboxIds).join() === box(from) && blobs.get(e.blobId).toString('latin1').includes(has))
      if (!e || !box(to)) return false
      shifted = e.id
      tell('another app', e.id, from, to, both ? 'too' : 'instead')
      patch(e, both ? { [`mailboxIds/${box(to)}`]: true } : { mailboxIds: { [box(to)]: true } })
      return true
    },
    jmapBox: ({ box }) => { const b = boxes.find((x) => x.id === box.id); b ? Object.assign(b, box) : boxes.push({ role: null, parentId: null, ...box }); changed('updated', 'none') },
    jmapBoxes: () => boxes.map((b) => [...(b.parentId ? [boxes.find((x) => x.id === b.parentId).name] : []), b.name].join('/')),
    jmapAdd: ({ raw, to = 'Pi', keywords, received }) => add(raw, { [boxes.find((b) => b.name === to)?.id ?? to]: true }, keywords, received),
    // Of those with this id the first is gone.
    jmapGone: ({ id }) => { changed('destroyed', id); return emails.delete(id) },
    jmapFirst: ({ id }) => { const e = byId(id)[0]; changed('destroyed', e.id); return emails.delete(e.id) },
    jmapPatch: ({ id, patch: p }) => { for (const e of byId(id)) patch(e, p) },
    jmapDestroy: ({ id }) => { for (const e of byId(id)) { emails.delete(e.id); changed('destroyed', e.id) } },
    jmapSet: ({ set }) => { if (set.forget) { set.floor = changes.length + 1; changes.push({ kind: 'none', id: '' }) } Object.assign(o, set) },
    jmapCut: () => { for (const s of streams) s.destroy() },
    jmap: () => { const { requests, calls, sent } = o; o.requests = []; o.calls = []; return { requests, calls, sent, streams: streams.size, emails: [...emails.values()].map((e) => ({ id: e.messageId, in: Object.keys(e.mailboxIds).map((b) => boxes.find((x) => x.id === b).name).sort().join(), flags: Object.keys(e.keywords).sort().join() })) } },
  }
  return { server, ops, ready: (async () => { for (const r of raws) await add(r) })() }
}
