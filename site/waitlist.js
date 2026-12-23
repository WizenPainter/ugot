// Signs up without leaving the page. Without scripts the form still works and answers with a small page.
const form = document.querySelector('#waitlist'), say = form.querySelector('[role=status]'), send = form.querySelector('button');
form.addEventListener('submit', async e => {
  e.preventDefault(); send.disabled = true; say.className = ''; say.textContent = 'One moment…';
  let r = { ok: false, say: 'That did not work. Please check your connection and try again.' };
  try { r = await (await fetch(form.action, { method: 'POST', body: new URLSearchParams(new FormData(form)), headers: { accept: 'application/json' } })).json(); } catch {}
  say.textContent = r.say; say.className = r.ok ? 'yes' : 'no'; send.disabled = false;
  if (r.ok) { form.classList.add('done'); say.tabIndex = -1; say.focus(); }
});
