// Finds text on the page and in the messages' frames. Runs as the app, like
// page.js, and is called with the words and 1, -1 or 0 for next, back or the first.
((query, step) => {
  const plain = s => {
    let o = '';
    for (let i = 0; i < s.length; i++) {
      const c = s[i], n = s.charCodeAt(i);
      if (n < 128) { o += n < 33 ? ' ' : c.toLowerCase(); continue; }
      const l = (c.normalize('NFD')[0] || c).toLowerCase();
      o += /\s/.test(l) ? ' ' : l.length === 1 ? l : c;
    }
    return o;
  };
  const docs = () => [[document, null], ...[...document.querySelectorAll('iframe')].filter(f => f.contentDocument?.body).map(f => [f.contentDocument, f])];
  const paint = hits => {
    for (const [d] of docs()) {
      const w = d.defaultView, all = hits.filter(h => h.range.startContainer.ownerDocument === d);
      if (!w?.CSS?.highlights) continue;
      if (!d.getElementById('ugot-find')) {
        const s = d.createElement('style');
        s.id = 'ugot-find';
        s.textContent = '::highlight(ugot-all){background:#ffe27a;color:#000}::highlight(ugot-now){background:#ff9632;color:#000}';
        (d.head || d.body).append(s);
      }
      w.CSS.highlights.set('ugot-all', new w.Highlight(...all.map(h => h.range)));
      w.CSS.highlights.set('ugot-now', new w.Highlight(...all.filter(h => h === hits.now).map(h => h.range)));
    }
  };
  const want = plain(query).trim();
  let s = window.ugotFind;
  if (!want) { paint([]); window.ugotFind = null; return '0/0'; }
  if (!s || s.want !== want) {
    const hits = [];
    const walk = (root, frame) => {
      let text = '';
      const nodes = [];
      const flush = () => {
        const p = plain(text);
        for (let at = p.indexOf(want); at >= 0 && hits.length < 5000; at = p.indexOf(want, at + want.length)) {
          const node = i => { let lo = 0, hi = nodes.length - 1; while (lo < hi) { const m = (lo + hi + 1) >> 1; nodes[m][1] <= i ? (lo = m) : (hi = m - 1); } return nodes[lo]; };
          const [a, from] = node(at), [b, until] = node(at + want.length - 1), range = root.ownerDocument.createRange();
          range.setStart(a, at - from); range.setEnd(b, at + want.length - until);
          const details = (frame || a.parentElement).closest('details');
          // What a sender hides is not found, only what is folded away.
          if (details && !details.open || range.getClientRects().length) hits.push({ range, frame, details });
        }
        text = ''; nodes.length = 0;
      };
      const it = root.ownerDocument.createTreeWalker(root, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT);
      for (let n = it.nextNode(); n; n = it.nextNode()) {
        if (n.nodeType === 3) { if (!/^(STYLE|SCRIPT|TITLE|NOSCRIPT|TEMPLATE)$/.test(n.parentElement.tagName)) { nodes.push([n, text.length]); text += n.data; } }
        else if (n.tagName === 'IFRAME') { flush(); if (n.contentDocument?.body) walk(n.contentDocument.body, n); }
        // Words in different blocks do not touch.
        else if (/^(P|DIV|TD|TH|TR|LI|BR|H\d|DETAILS|SUMMARY|TABLE|BLOCKQUOTE|PRE|HR|A|TIME)$/.test(n.tagName) && !/^A$/.test(n.tagName)) flush();
      }
      flush();
    };
    walk(document.body, null);
    s = window.ugotFind = { want, hits, at: 0 };
  } else if (s.hits.length) s.at = (s.at + step + s.hits.length) % s.hits.length;
  const h = s.hits[s.at];
  s.hits.now = h;
  paint(s.hits);
  if (!h) return '0/0';
  if (h.details && !h.details.open) {
    h.details.open = true;
    for (const f of h.details.querySelectorAll('iframe')) { const d = f.contentDocument; if (d?.body) f.style.height = Math.max(d.documentElement.scrollHeight, d.body.scrollHeight) + 'px'; }
  }
  const r = h.range.getBoundingClientRect(), top = r.top + (h.frame ? h.frame.getBoundingClientRect().top : 0);
  if (top < 40 || top + r.height > innerHeight - 40) scrollBy({ top: top - innerHeight / 3 });
  return (s.at + 1) + '/' + s.hits.length;
})
