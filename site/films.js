// Films play while they are on screen. People who ask for less motion get a still picture and a play button.
const still = matchMedia('(prefers-reduced-motion: reduce)').matches;
const seen = new IntersectionObserver(all => all.forEach(({ target: v, isIntersecting }) => {
  if (isIntersecting && !v.stopped) v.play().catch(() => {}); else v.pause();
}), { threshold: .2 });
document.querySelectorAll('.film video').forEach(v => {
  const b = document.createElement('button');
  const show = () => { b.className = v.paused ? 'off' : ''; b.setAttribute('aria-label', v.paused ? 'Play the film' : 'Pause the film'); };
  v.controls = false; v.stopped = still; b.type = 'button';
  b.onclick = () => { v.stopped = !v.paused; v.paused ? v.play() : v.pause(); };
  v.onplay = v.onpause = show; show(); v.after(b); seen.observe(v);
});
