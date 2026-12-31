"""What Ugot asks before a change that others may see or miss: a guest leaves a time of somebody else's series on a CalDAV server, and a private
event goes into a calendar that keeps nothing private. By mouse, by the menu of the right button and by keyboard, in the smallest window.
Build first: ./check.sh build --features driver.   Usage: calendar_club.py [SCREENSHOT_DIR [LANGUAGE [light|dark]]]
In another language it only takes the pictures."""
import json, os, subprocess, sys, time
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
SHOTS, LANG, THEME = (sys.argv[1:] + [None] * 3)[:3]
app = subprocess.Popen([os.environ.get("UGOT_TEST_APP", ROOT + "/target/app/debug/ugot"), "--demo", "club"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
                       env={"UGOT_TEST_REGION": "de-DE", "UGOT_TEST_LANG": LANG or "en", "UGOT_TEST_THEME": THEME or "dark", "UGOT_TEST_SIZE": "130", **os.environ, "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": "760x480"})
def do(*lines):
    for l in lines:
        app.stdin.write(l + "\n"); app.stdin.flush()
        while not (r := app.stdout.readline()).startswith('{"ok"'): assert r, "the app ended"
        r = json.loads(r); assert r["ok"], (l, r)
    return r
def shot(n):
    do("frame 4")
    if SHOTS: do(f"screenshot {SHOTS}/club-{LANG or 'en'}-{n}.png")
failed = 0
def check(what, f, wait=5):
    global failed
    end = time.time() + wait
    while not (ok := f()) and time.time() < end: do("frame 2"); time.sleep(0.1)
    if LANG: return ok
    failed += not ok
    print("ok  " if ok else "FAIL", what, flush=True)
    if not ok: shot(f"FAIL-{failed}")
def find(target): do("frame 2"); return do("find " + target)["elements"]
def label(target): return (find(target) or [{}])[0].get("label") or ""
def events(title): return [e for e in find("role:button within=calendar-pane") if title in (e["label"] or "")]
def buttons(): return [e["label"] for e in find("role:button within=guest-question")]
def asked(): return bool(find("id:guest-question"))
def inside():
    """Every button of the question is in the window, and none lies on another."""
    b = [e["bounds"] for e in find("role:button within=guest-question")]
    return bool(b) and all(x["y"] >= 0 and x["y"] + x["height"] <= 480 and x["x"] >= 0 and x["x"] + x["width"] <= 760 for x in b) and all(a["y"] + a["height"] <= c["y"] + 1 for a, c in zip(b, b[1:]))
def day(): return label("role:columnheader")
def alive(what):
    """The keyboard is on the days: the arrow turns the page and T comes back."""
    was = day(); do("key j", "wait 200", "frame 4"); moved = day() != was
    do("key t", "wait 200", "frame 4"); check(f"the keyboard works after {what}", lambda: moved and day() == was)
def pick(title, n, button=""):
    for _ in range(9):   # until its hour is in the middle of the window
        y = events(title)[n]["bounds"]["y"]
        if 200 < y < 400: break
        do(f"scroll 500 330 0 {300 - y:.0f}", "frame 4")
    e = events(title)[n]["bounds"]; do(f'click {e["x"] + 14:.0f} {e["y"] + 8:.0f} {button}'.strip(), "wait 250", "frame 5")
def options(): return [e["label"] for e in find("role:listboxoption")]
T = ROOT + "/crates/core/lang/"
words = json.load(open(f"{T}{LANG}.json", encoding="utf8")) if LANG else {}
t = lambda s: words.get(s, s)
def by_menu(entry):
    """The entry of an open menu, by the keyboard alone."""
    end = time.time() + 5   # a slow computer takes a moment to open it
    while True:
        items = [e["label"] or "" for e in find("role:menuitem")]
        n = next((i for i, l in enumerate(items) if l.startswith(t(entry))), None)
        if n is not None: break
        if time.time() > end: shot("FAIL-menu"); raise SystemExit(f"no {entry} in the menu: {items}")
        time.sleep(0.1)
    do(*["key down"] * (n + 1), "frame 3", "key enter", "wait 300", "frame 5")
try:
    time.sleep(1); do("frame 3", "key g", "key c", "wait 400", "frame 4", "key w", "wait 300", "frame 4")
    # A server that writes to the host.
    n = len(events("Reading group")); pick("Reading group", 2, "right"); shot("menu"); by_menu("Delete"); shot("which")
    do("key enter", "wait 300", "frame 5"); shot("tell")
    check("a guest who leaves one time is asked", asked); check("with three answers", lambda: buttons() == ["Delete and tell them", "Delete without telling them", "Cancel"]); check("all in the window", inside)
    do("click id:guests-cancel", "wait 250", "frame 4"); check("Cancel leaves it", lambda: not asked() and len(events("Reading group")) == n); alive("Cancel")
    # The same by the keyboard alone: Enter on what the focus is on first deletes nothing.
    pick("Reading group", 2); do("key backspace", "wait 300", "frame 5", "key enter", "wait 300", "frame 5")
    check("Backspace asks too", asked); do("key enter", "wait 250", "frame 4"); check("a hasty Enter tells nobody and deletes nothing", lambda: len(events("Reading group")) == n)
    do("key escape", "wait 200", "frame 4"); check("Escape is no answer", lambda: not asked() and len(events("Reading group")) == n); alive("Escape")
    # Told, and undone.
    pick("Reading group", 2, "right"); by_menu("Delete"); do("key enter", "wait 300", "frame 5", "click id:guests-0", "wait 300", "frame 5"); shot("told")
    check("told, and gone", lambda: len(events("Reading group")) == n - 1 and "Ann Berg will be told" in label("id:toast-text"))
    time.sleep(3); do("key cmd-z", "wait 300", "frame 5"); shot("undo")
    check("undo says that Ann knows already", lambda: asked() and buttons() == ["Undo", "Cancel"]); check("all in the window, undo", inside)
    do("click id:guests-cancel", "wait 250", "frame 4"); check("not undone", lambda: len(events("Reading group")) == n - 1); alive("Cancel of undo")
    do("key cmd-z", "wait 300", "frame 5", "click id:guests-0", "wait 300", "frame 5"); shot("undone"); check("undone, only here", lambda: len(events("Reading group")) == n); alive("undo")
    # A server of which nobody knows that.
    n = len(events("Rehearsal")); pick("Rehearsal", 1, "right"); by_menu("Delete"); do("key enter", "wait 300", "frame 5"); shot("quiet")
    check("nothing is promised", lambda: buttons() == ["Delete without telling them", "Cancel"]); check("all in the window, quiet", inside)
    do("click id:guests-cancel", "wait 250", "frame 4"); alive("Cancel, quiet")
    # A private event, and a calendar that cannot keep that.
    pick("Doctor", 0, "right"); by_menu("Move to"); do("key right", "wait 200", "frame 4"); shot("move-menu")
    do('click label:"On this Mac" within=popup-menu' if find('label:"On this Mac" within=popup-menu') else 'click label:"On this Mac"', "wait 300", "frame 5"); shot("private")
    check("a private event asks before it is open to others", lambda: asked() and buttons() == ["Move", "Cancel"]); check("all in the window, private", inside)
    do("click id:guests-cancel", "wait 250", "frame 4"); check("it stays where it was", lambda: events("Doctor") and "On this Mac" not in events("Doctor")[0]["label"]); alive("Cancel, private")
finally:
    try: do("quit")
    except Exception: pass
    app.terminate(); app.wait()
if LANG: sys.exit(0)
print(f"{failed} failed" if failed else "all ok"); sys.exit(1 if failed else 0)
