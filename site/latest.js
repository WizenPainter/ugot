// The number of the newest release, from GitHub by way of our own server. Without it the page simply shows no number.
fetch('/api/latest').then(r => r.ok ? r.json() : Promise.reject()).then(({ version }) => {
  document.querySelectorAll('.ver').forEach(e => { e.textContent = 'Version ' + version; });
}).catch(() => {});
