import gi, sys, os, time
gi.require_version("Gtk", "3.0"); gi.require_version("WebKit2", "4.1")
from gi.repository import Gtk, Gdk, GLib, WebKit2
print("webkit", WebKit2.get_major_version(), WebKit2.get_minor_version(), WebKit2.get_micro_version(), Gdk.Display.get_default().__class__.__name__, flush=True)
out = sys.argv[1]
s = WebKit2.Settings(); s.set_property("enable-javascript-markup", False)
if len(sys.argv) > 2: s.set_property("hardware-acceleration-policy", getattr(WebKit2.HardwareAccelerationPolicy, sys.argv[2]))
ctx = WebKit2.WebContext.new_ephemeral()
ctx.set_sandbox_enabled(os.environ.get("BOX") == "1")
v = WebKit2.WebView(web_context=ctx, settings=s) if False else WebKit2.WebView.new_with_context(ctx); v.set_settings(s)
w = Gtk.OffscreenWindow(); w.set_default_size(800, 600); v.set_size_request(800, 600); w.add(v); w.show_all()
frames = [0]; stamps = []
def damage(*a): frames[0] += 1; stamps.append(time.time()); return False
w.connect("damage-event", damage)
body = "<style>body{font:16px sans-serif;background:#fff}</style><h1>Offscreen</h1>" + "".join(f"<p>Line {i} of the mail <a href='https://x.example/{i}'>link</a></p>" for i in range(200))
def save(n):
    x = w.get_surface(); x.write_to_png(f"{out}/{n}.png") if x else print("no surface")
def js(code):
    v.evaluate_javascript(code, -1, None, None, None, lambda o, r: print("js", code[:30], "->", o.evaluate_javascript_finish(r).to_string(), flush=True))
def event(kind, **k):
    e = Gdk.Event.new(kind); e.any.window = v.get_window()
    for a, b in k.items(): setattr(e, a, b) if not hasattr(e, kind.value_nick.split("-")[0]) else None
    return e
seat = Gdk.Display.get_default().get_default_seat(); ptr = seat.get_pointer()
def send(kind, sub, **k):
    e = Gdk.Event.new(kind); t = getattr(e, sub); t.window = v.get_window(); t.time = int(time.monotonic() * 1000)
    for a, b in k.items(): setattr(t, a, b)
    e.set_device(ptr); v.event(e)
def policy(view, d, kind):
    if kind == WebKit2.PolicyDecisionType.NAVIGATION_ACTION:
        a = d.get_navigation_action(); print("navigate", a.get_navigation_type(), a.get_request().get_uri(), flush=True)
        if a.get_navigation_type() == WebKit2.NavigationType.LINK_CLICKED: d.ignore(); return True
    return False
v.connect("decide-policy", policy)
v.connect("mouse-target-changed", lambda _, h, m: print("over", h.get_link_uri(), flush=True))
v.connect("web-process-terminated", lambda _, r: print("web process ended", r, flush=True))
steps = [
  lambda: (save("1-start"), js("window.n=0;document.addEventListener('click',()=>{window.n++});addEventListener('scroll',()=>{window.s=1});String(devicePixelRatio)")),
  lambda: send(Gdk.EventType.MOTION_NOTIFY, "motion", x=150., y=100.),
  lambda: (send(Gdk.EventType.BUTTON_PRESS, "button", x=200., y=100., button=1), send(Gdk.EventType.BUTTON_RELEASE, "button", x=200., y=100., button=1)),
  lambda: [send(Gdk.EventType.SCROLL, "scroll", x=150., y=100., direction=Gdk.ScrollDirection.SMOOTH, delta_y=1.0, delta_x=0.) for _ in range(5)],
  lambda: (save("2-scrolled"), js("String([scrollY,window.n,window.s])")),
  lambda: (send(Gdk.EventType.BUTTON_PRESS, "button", x=20., y=100., button=1), send(Gdk.EventType.MOTION_NOTIFY, "motion", x=120., y=100., state=Gdk.ModifierType.BUTTON1_MASK), send(Gdk.EventType.MOTION_NOTIFY, "motion", x=200., y=200., state=Gdk.ModifierType.BUTTON1_MASK), send(Gdk.EventType.BUTTON_RELEASE, "button", x=200., y=200., button=1)),
  lambda: (save("3-selected"), js("getSelection().toString()")),
  lambda: (v.set_zoom_level(1.5), w.set_default_size(1200, 900), v.set_size_request(1200, 900)),
  lambda: (save("4-zoomed"), print("frames", frames[0], flush=True)),
  lambda: js("let t=0;(function f(){scrollTo(0,t+=7);if(t<2000)requestAnimationFrame(f)})();''"),
  lambda: None, lambda: None,
  lambda: (save("5-animated"), print("frames", frames[0], "rate", len([x for x in stamps if x > time.time() - 2]), flush=True)),
  Gtk.main_quit]
def step():
    if not steps: return False
    steps.pop(0)(); return True
GLib.timeout_add(700, step); GLib.timeout_add_seconds(30, Gtk.main_quit)
v.load_html(body, None); Gtk.main()
