// Shows the download for the visitor's system first. Nothing about it leaves the browser. Without this script the page offers the Mac app
// here and all of them under Plans. Phones and tablets see the Mac app: Android calls itself Linux, and an iPad calls itself a Mac.
{
  const ua = navigator.userAgent;
  const own = /Android|iPhone|iPad/.test(ua) ? 'mac' : /Windows NT/.test(ua) ? 'windows' : /Linux|X11/.test(ua) && !/CrOS/.test(ua) ? 'linux' : 'mac';
  const show = os => {
    document.querySelectorAll('[data-for]').forEach(e => { e.hidden = e.dataset.for !== os; });
    document.querySelectorAll('[data-os]').forEach(b => b.setAttribute('aria-pressed', b.dataset.os === os));
  };
  document.querySelectorAll('[data-os]').forEach(b => b.addEventListener('click', () => show(b.dataset.os)));
  document.querySelector('.pick').hidden = false;
  show(own);
}
