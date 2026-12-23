// Runs as the app, never as the mail. WebKit drops srcdoc while scripts are
// off, so each message waits in an attribute and is put in its frame here.
(() => {
  const fit = f => {
    const d = f.contentDocument;
    if (!d || !d.body || !f.offsetParent) return;
    f.style.height = '0';
    f.style.height = Math.max(d.documentElement.scrollHeight, d.body.scrollHeight) + 'px';
  };
  const frames = [...document.querySelectorAll('iframe[data-mail]')];
  for (const f of frames) {
    f.addEventListener('load', () => {
      const d = f.contentDocument;
      if (!d) return;
      for (const a of d.links) { a.removeAttribute('target'); a.title = a.href; }
      for (const i of d.images) if (!i.complete) i.addEventListener('load', () => fit(f));
      fit(f);
    });
    f.srcdoc = f.dataset.mail;
    f.removeAttribute('data-mail');
    f.closest('.msg')?.addEventListener('toggle', () => fit(f));
  }
  // A right click on someone: the app shows its own menu. Told by a link of this page, the only way out of it.
  addEventListener('contextmenu', e => {
    const a = e.target.closest && e.target.closest('a[href^="ugot-person:"]');
    if (!a) return;
    e.preventDefault();
    const l = document.createElement('a');
    l.href = a.getAttribute('href') + '/menu';
    document.body.append(l); l.click(); l.remove();
  });
  // Which message a right click was on, for the menu.
  const near = d => d.addEventListener('contextmenu', e => { window.ugotAt = (d === document ? e.target : [...document.querySelectorAll('iframe')].find(f => f.contentDocument === d))?.closest?.('.msg')?.dataset.id || ''; }, true);
  near(document);
  for (const f of frames) f.addEventListener('load', () => { if (f.contentDocument) near(f.contentDocument); });
  addEventListener('resize', () => frames.forEach(fit));
})()
