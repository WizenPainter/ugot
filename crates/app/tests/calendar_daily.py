"""Small things of the calendar in the real window with made-up events: copy, paste, duplicate, the menu of the right button, the month in the
sidebar, and the settings: first day of the week, numbers of the weeks, working hours, how long a new event is and where it goes.
Build first: ./check.sh build --features driver.   Usage: calendar_daily.py [SCREENSHOT_DIR]
It copies for real, so on a Mac it keeps everything on the clipboard and puts it back."""
import json, os, subprocess, sys, tempfile, time
from datetime import datetime, timedelta
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
SHOTS = sys.argv[1] if len(sys.argv) > 1 else None
FILES = tempfile.mkdtemp(prefix="ugot-daily-")
MAC = sys.platform == "darwin"
if MAC:
    from clip import clip
    assert clip("save", FILES + "/clip") == "true"
app = subprocess.Popen([os.environ.get("UGOT_TEST_APP", ROOT + "/target/app/debug/ugot"), "--demo", "calendar"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
                       env={"UGOT_TEST_REGION": "de-DE", **os.environ, "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": "1320x840"})
def do(*lines):
    for l in lines:
        app.stdin.write(l + "\n"); app.stdin.flush()
        while not (r := app.stdout.readline()).startswith('{"ok"'): assert r, "the app ended"
        r = json.loads(r); assert r["ok"], (l, r)
    return r
def shot(n):
    do("frame 4")
    if SHOTS: do(f"screenshot {SHOTS}/daily-{n}.png")
failed = 0
def check(what, f, wait=4):
    global failed
    end = time.time() + wait
    while not (ok := f()) and time.time() < end: do("frame 2"); time.sleep(0.1)
    failed += not ok
    print("ok  " if ok else "FAIL", what, flush=True)
    if not ok and SHOTS: do(f"screenshot {SHOTS}/daily-FAIL-{failed}.png")
def find(target): do("frame 2"); return do("find " + target)["elements"]
def one(target): e = find(target); assert e, target; return e[0]["bounds"]
def label(target): return (find(target) or [{}])[0].get("label") or ""
def events(title): return {e["label"]: e["bounds"] for e in find("role:button within=calendar-pane") if (e["label"] or "").startswith(title)}
def right(x, y): do(f"click {x:.0f} {y:.0f} right", "wait 200", "frame 5")
def choose(words): do(f'click label:"{words}"', "wait 300", "frame 5")
try:
    time.sleep(1); do("frame 3")
    monday = datetime.now().date() - timedelta(days=datetime.now().weekday())
    day = lambda n: f"{monday + timedelta(days=n):%A} {(monday + timedelta(days=n)).day} {monday + timedelta(days=n):%B}"
    # In the palette the calendar itself comes before another one to add.
    do("key cmd-k", "frame 4", "type calendar", "wait 200", "frame 5")
    check("\"calendar\" goes there first", lambda: "Go to the calendar" in label("role:listboxoption")); shot("palette"); do("key escape", "frame 3")
    do("key g", "key c", "wait 300", "frame 4", "key w", "wait 300", "frame 4")
    # An event of its own, on the next week, where there is room.
    do("key j", "wait 300", "frame 4", "key c", "frame 4", 'type "Pottery tuesday 16:00 45m"', "frame 4", "key enter", "wait 300", "frame 5")
    check("an event to copy", lambda: len(events("Pottery")) == 1)
    b = list(events("Pottery").values())[0]; hours = one("id:hours"); w = hours["width"] / 7
    do("key escape", "key escape", "frame 3"); right(b["x"] + 20, b["y"] + 10); shot("menu-event")
    items = [e["label"] for e in find("role:menuitem")]
    check("the right button offers what can be done with it", lambda: all(any(w in (i or "") for i in items) for w in ("Open", "Duplicate", "Copy", "Cut", "Color", "Delete")))
    choose("Copy"); check("copied", lambda: "Copied Pottery" in label("id:toast-text")); shot("copied")
    right(b["x"] + 20 + w, b["y"] + 10); shot("menu-empty"); choose("Paste Pottery")
    check("and pasted on the next day, as long as before", lambda: len(events("Pottery")) == 2 and any("16:00–16:45" in l for l in events("Pottery")))
    do("key cmd-z", "wait 200", "frame 4"); check("undone", lambda: len(events("Pottery")) == 1)
    do(f'click {b["x"] + 20:.0f} {b["y"] + 10:.0f}', "wait 200", "frame 4", "key cmd-d", "wait 200", "frame 4")
    check("twice the same, to be changed before it is kept", lambda: find("id:event-panel") and find("id:held-event")); shot("duplicate")
    do("key escape", "key escape", "key escape", "frame 3"); check("or not", lambda: len(events("Pottery")) == 1)
    do(f'click {b["x"] + 20:.0f} {b["y"] + 10:.0f}', "wait 200", "frame 4", "key cmd-x", "wait 300", "frame 4")
    check("cut", lambda: not events("Pottery"))
    do(f'move {b["x"] + 20 - w:.0f} {b["y"] + 10 + 2:.0f}', "key cmd-v", "wait 300", "frame 5")
    check("and put where the mouse is", lambda: len(events("Pottery")) == 1 and abs(list(events("Pottery").values())[0]["x"] - b["x"] + w) < 12)
    do("key escape", "key escape", "frame 3")

    # Alt leaves the event where it is and takes another one along.
    e = list(events("Pottery").values())[0]; x, y = e["x"] + 20, e["y"] + 10
    do(f"drag {x:.0f} {y:.0f} to {x + w:.0f} {y:.0f} mods=alt", "wait 300", "frame 5")
    check("dragged with Alt there are two", lambda: sorted(round((b["x"] - e["x"]) / w) for b in events("Pottery").values()) == [0, 1]); shot("alt")
    do("key cmd-z", "wait 200", "frame 4"); check("and one again", lambda: len(events("Pottery")) == 1)

    # Searching goes to another week.
    do("key j", "wait 300", "frame 4", "key /", "wait 200", "frame 4", "type pottery", "wait 400", "frame 5"); shot("search")
    check("an event is found by its words", lambda: any("Pottery" in (e["label"] or "") for e in find("role:listboxoption")))
    do("key enter", "wait 400", "frame 5"); check("and Enter goes to its week", lambda: len(events("Pottery")) == 1); do("key escape", "key escape", "frame 3")

    # Guests hear of a copy only when the user says so.
    do("key t", "wait 300", "frame 4"); b = list(events("Weekly plan").values())[0]; right(b["x"] + 20, b["y"] + 10); choose("Copy"); do("key j", "wait 400", "frame 5")
    n = len(events("Weekly plan")); at = one("id:hours"); right(at["x"] + at["width"] * 1.5 / 7, at["y"] + 300); choose("Paste Weekly plan")
    check("with guests it asks first", lambda: find("id:guest-question")); shot("guests")
    do("click id:guests-cancel", "wait 200", "frame 4"); check("and without an answer nothing happens", lambda: len(events("Weekly plan")) == n and not find("id:held-event"))

    do("key t", "wait 300", "frame 5"); check("the keyboard works again after the question", lambda: events("Swimming") and (find("role:columnheader")[0]["label"] or "").startswith(day(0)))
    # What the user has declined is out of the way.
    talk = lambda: [1 for e in find("role:button within=calendar-pane") if "Evening talk" in (e["label"] or "")]
    do("wait 300", "frame 4"); check("a declined event is not on the days", lambda: not talk())

    # The month in the sidebar.
    check("a month stands in the sidebar", lambda: label("id:jump-name")); shot("month")
    was = label("id:jump-name"); do("click id:jump-after", "frame 4"); check("it turns by itself", lambda: label("id:jump-name") != was); shot("month-next")
    later = [e for e in find("role:button within=sidebar") if " 15 " in f' {e["label"] or ""} ' and any(c.isdigit() for c in e["label"] or "")]
    do(f'click {later[0]["bounds"]["x"] + 8:.0f} {later[0]["bounds"]["y"] + 8:.0f}', "wait 400", "frame 5")
    check("and a click goes there", lambda: any(e["label"] == later[0]["label"] for e in find("role:columnheader"))); shot("jumped")

    # The settings.
    do("click id:calendar-settings", "wait 200", "frame 5"); shot("settings")
    do("click id:week-6", "frame 3", "click id:week-numbers", "frame 3", "click id:work", "frame 3", "click id:length-30", "frame 3", "click id:declined", "frame 3", "click id:work-from-more", "frame 3"); shot("settings-set")
    do("key escape", "wait 300", "frame 5")
    do("key t", "wait 300", "frame 5")
    check("declined events are back when asked for", lambda: talk()); do("key j", "wait 300", "frame 4")
    check("weeks begin on Sunday", lambda: (find("role:columnheader")[0]["label"] or "").startswith("Sunday"))
    check("with their number", lambda: label("id:week-number").startswith("Week ")); shot("week-set")
    do("key m", "wait 300", "frame 4"); check("also in the month", lambda: any((e["label"] or "").startswith("Week ") for e in find("role:label within=weeks"))); shot("month-set"); do("key w", "wait 300", "frame 4")
    do("key c", "frame 4", 'type "Quick one 11:00"', "frame 4", "key enter", "wait 300", "frame 5")
    check("a new event takes half an hour", lambda: any("11:00–11:30" in l for l in events("Quick one")))
finally:
    try: do("quit")
    except Exception: pass
    app.terminate(); app.wait()
    if MAC: clip("load", FILES + "/clip"); os.remove(FILES + "/clip")
print(f"{failed} failed" if failed else "all ok"); sys.exit(1 if failed else 0)
