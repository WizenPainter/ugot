// Runs as the app, never as the mail. The page's own scripts are off, and in Chromium that also silences listeners.
// So nothing here waits for an event: the window calls these when the page has been drawn or the mouse did something.
(() => {
  // srcdoc would be dropped or run before the policy, so each message waits in an attribute and is put in its frame here.
  const frames = [...document.querySelectorAll('iframe[data-mail]')];
  for (const f of frames) { f.srcdoc = f.dataset.mail; f.removeAttribute('data-mail'); }
  const known = new WeakMap(), done = new WeakSet();
  const inside = f => { try { return f.contentDocument && f.contentDocument.body ? f.contentDocument : null } catch { return null } };
  // The page itself hears clicks where the engine lets it: that tells our links from those in the mail.
  document.addEventListener('click', e => { const a = e.target.closest && e.target.closest('a'); window.ugotOwn = a ? a.getAttribute('href') : ''; }, true);

  const tick = () => {
    for (const f of frames) {
      const d = inside(f);
      if (!d || d.URL !== 'about:srcdoc' || !f.offsetParent) continue;
      if (!done.has(d)) { done.add(d); for (const a of d.links) { a.removeAttribute('target'); a.removeAttribute('ping'); } }
      // Only when something changed: measuring moves the page.
      let ready = 0;
      for (const i of d.images) if (i.complete) ready++;
      const state = () => f.clientWidth + ' ' + ready + ' ' + d.readyState + ' ' + d.documentElement.scrollHeight;
      const was = known.get(f);
      if (was && was[0] === d && was[1] === state()) continue;
      // The frame is as high as the mail, so it never needs a bar at its side, which would take width.
      d.documentElement.style.overflowY = 'hidden';
      const at = scrollY;
      f.style.height = '0';
      f.style.height = Math.max(d.documentElement.scrollHeight, d.body.scrollHeight) + 'px';
      // The bar below a mail that is too wide.
      const bar = f.clientHeight - d.documentElement.clientHeight;
      if (bar > 0) f.style.height = f.clientHeight + bar + 'px';
      if (scrollY !== at) scrollTo(0, at);
      known.set(f, [d, state()]);
    }
    return '';
  };
  // What is at this place: in the page, or in a message's frame.
  const find = (x, y) => {
    let e = document.elementFromPoint(x, y), d = document, f = null;
    if (e && e.tagName === 'IFRAME' && inside(e)) {
      f = e; d = inside(e);
      const r = e.getBoundingClientRect();
      e = d.elementFromPoint(x - r.left, y - r.top);
    }
    return { e, d, f };
  };
  const chosen = () => {
    for (const d of [document, ...frames.map(inside)]) { const s = d && d.getSelection(), t = s ? s.toString() : ''; if (t) return t; }
    return '';
  };
  window.ugot = {
    tick,
    chosen,
    // For the menu of a right click.
    at: (x, y) => {
      const { e, f } = find(x, y), a = e && e.closest && e.closest('a[href]'), own = f || e;
      const m = own && own.closest && own.closest('.msg');
      return JSON.stringify({ id: m ? m.dataset.id : '', link: a ? (f ? a.href : a.getAttribute('href')) : '', ours: !f, text: chosen() });
    },
    // Text under the mouse can be selected.
    text: (x, y) => {
      const { e, d, f } = find(x, y);
      if (!e) return '';
      const c = d.defaultView.getComputedStyle(e);
      if (c.cursor !== 'auto' && c.cursor !== 'text' || c.userSelect === 'none') return '';
      const r = f ? f.getBoundingClientRect() : { left: 0, top: 0 };
      for (const n of e.childNodes) {
        if (n.nodeType !== 3 || !n.data.trim()) continue;
        const g = d.createRange(); g.selectNodeContents(n);
        for (const b of g.getClientRects()) if (x - r.left >= b.left && x - r.left <= b.right && y - r.top >= b.top && y - r.top <= b.bottom) return 'text';
      }
      return '';
    },
    // All of the message that was clicked, or of the newest one that is open.
    all: (x, y) => {
      let { d, e, f } = find(x, y);
      if (!f) { const m = e && e.closest && e.closest('.msg[open]') || [...document.querySelectorAll('.msg[open]')].pop(); f = m && m.querySelector('iframe'); d = f && inside(f) || document; e = f ? null : m && m.querySelector('.text'); }
      for (const o of [document, ...frames.map(inside)]) if (o && o !== d) o.getSelection().removeAllRanges();
      d.getSelection().selectAllChildren(f ? d.body : e || d.body);
      return '';
    },
    own: () => { const o = window.ugotOwn || ''; window.ugotOwn = ''; return o; },
    dark: on => { document.documentElement.style.colorScheme = on ? 'dark' : 'light'; return ''; },
  };
  tick();
  return '';
})()
