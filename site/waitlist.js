// Signs up without leaving the page. Without scripts the form still works and answers with a small page.
const form = document.querySelector('#waitlist'), say = form.querySelector('[role=status]'), send = form.querySelector('button');
form.addEventListener('submit', async e => {
  e.preventDefault(); send.disabled = true; say.className = ''; say.textContent = 'One moment…';
  let r = { ok: false, say: 'That did not work. Please check your connection and try again.' };
  try { r = await (await fetch(form.action, { method: 'POST', body: new URLSearchParams(new FormData(form)), headers: { accept: 'application/json' } })).json(); } catch {}
  say.textContent = r.say; say.className = r.ok ? 'yes' : 'no'; send.disabled = false;
  if (r.ok) { form.classList.add('done'); say.tabIndex = -1; say.focus(); }
});
// "Other" asks for an amount, and thanks the generous.
const other = form.querySelector('[name=other]'), wow = form.querySelector('.wow');
other.addEventListener('input', () => {
  const n = Number(other.value.replace(/[$\s]/g, '').replace(/,(?=\d{3}(\D|$))/g, '').replace(',', '.'));
  const text = n >= 50 ? 'ur really generous!' : '';
  if (wow.textContent !== text) wow.textContent = text;   // so it pops once, not with every digit
});
// After a click the field is ready to type in. With the arrow keys the focus stays on the choices.
form.querySelector('[value=other]').addEventListener('click', e => { if (e.detail) other.focus(); });
