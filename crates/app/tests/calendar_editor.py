"""The editor of an event in the real window with made-up events: start and end by clicking and by typing, whole days and several days,
how it repeats, alerts, another time zone, colors, and that the quick way stays quick.
Build first: ./check.sh build --features driver.   Usage: calendar_editor.py [SCREENSHOT_DIR]"""
import json, os, re, subprocess, sys, time
from datetime import datetime, timedelta
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
SHOTS = sys.argv[1] if len(sys.argv) > 1 else None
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
    if SHOTS: do(f"screenshot {SHOTS}/editor-{n}.png")
failed = 0
def check(what, f, wait=4):
    global failed
    end = time.time() + wait
    while not (ok := f()) and time.time() < end: do("frame 2"); time.sleep(0.1)
    failed += not ok
    print("ok  " if ok else "FAIL", what, flush=True)
    if not ok and SHOTS: do(f"screenshot {SHOTS}/editor-FAIL-{failed}.png")
def find(target): do("frame 2"); return do("find " + target)["elements"]
def box(target): e = find(target); assert e, target; return e[0]["bounds"]
def there(target): return len(find(target)) > 0
def events(title): return {e["label"]: e["bounds"] for e in find("role:button within=calendar-pane") if (e["label"] or "").startswith(title)}
one = lambda title: next(iter(events(title)), "")
has = lambda title, *words: (l := one(title)) != "" and all(w in l for w in words)
HOUR = 48
def morning():
    b = box("id:hours"); p = f'{b["x"] + b["width"] / 2:.0f} {b["y"] + 200:.0f}'
    do(f"scroll {p} 0 3000", "frame 2", f"scroll {p} 0 {-7.5 * HOUR:.0f}", "frame 3")
def at(day, hour, top=7.5): b = box("id:hours"); return f'{b["x"] + b["width"] * (day + 0.5) / 7:.0f} {b["y"] + (hour - top) * HOUR:.0f}'
def press(target): b = box(target); do(f'click {b["x"] + b["width"] / 2:.0f} {b["y"] + b["height"] / 2:.0f}', "frame 4")
def field(label): return next((e for e in find("role:textinput within=event-panel") if e["label"] == label), None)
def start(): return (field("Time it starts") or {}).get("value")
def end(): return (field("Time it ends") or {}).get("value")
def into(label): b = field(label)["bounds"]; do(f'click {b["x"] + b["width"] / 2:.0f} {b["y"] + b["height"] / 2:.0f}', "frame 4")
label = lambda target: next((e["label"] for e in find(target)), "")
panel = lambda: there("id:event-panel")
today = datetime.now()
monday = today - timedelta(days=today.weekday())
date = lambda n: monday + timedelta(days=7 + n)
day = lambda n: f"{(d := date(n)):%a} {d.day} {d:%b}"  # Windows has no %-d
number = lambda n: (date(n).date() - datetime(1970, 1, 1).date()).days
def month_day(n):
    """Of the small month that is open."""
    name = date(n).strftime("%A"); b = next(e["bounds"] for e in find("role:button within=day-picker") if (e["label"] or "").startswith(name) and re.search(rf"\b{date(n).day}\b", e["label"]))
    do(f'click {b["x"] + 12:.0f} {b["y"] + 12:.0f}', "frame 4")
try:
    time.sleep(1); do("frame 3", "key g", "key c", "frame 4", "key j", "wait 250", "frame 3"); morning()
    # As fast as ever.
    do(f"click {at(1, 14)}", "frame 3", "type Workshop", "key enter", "frame 4")
    check("a click, a title and Return are enough", lambda: has("Workshop", f"{day(1)} 14:00–15:00"))
    do("key cmd-z", "key escape", "frame 3")
    do(f"click {at(1, 14)}", "frame 4"); shot("new")
    check("the same editor for a new event", lambda: panel() and start() == "14:00" and end() == "15:00" and day(1) in label("id:start-day") and there("id:event-all-day") and there("id:held-event"))
    do(f"click {at(3, 14)}", "frame 4"); check("left empty it is let go", lambda: not panel() and not there("id:held-event"))
    b = at(2, 11); do(f"click {b}", f"click {b}", "frame 5"); check("a double click opens it as well", lambda: panel() and start() == "11:00")
    do("key escape", "frame 3"); check("and Escape closes it", lambda: not panel())
    press("id:new-event"); check("so does the button", lambda: panel() and field("Title") is not None)
    do("key escape", "frame 3"); 

    # Times by the list and by typing.
    do(f"click {at(1, 14)}", "frame 3", "type Tasting", "frame 3")
    into("Time it starts"); check("a list in quarter hours", lambda: len(find("role:listboxoption within=time-list")) == 96); shot("start-list")
    do("key down", "key down", "frame 3"); check("arrows go through it, and the length stays", lambda: (start(), end()) == ("14:30", "15:30"))
    do("key cmd-a", 'type "2:10pm"', "frame 3"); check("typed as well", lambda: end() == "15:10")
    do("key enter", "frame 3"); check("Return takes it", lambda: start() == "14:10" and not there("id:time-list") and panel())
    into("Time it ends"); shot("end-list"); check("the ends say how long it would be", lambda: any(re.search(r"^14:55, 45 min$", e["label"] or "") for e in find("role:listboxoption within=time-list")))
    do("key cmd-a", "type 1640", "key enter", "frame 3"); check("another end is another length", lambda: end() == "16:40" and label("id:event-length") == "2 h 30 min")
    do("key cmd-a", "type soon", "frame 3"); check("what is no time says so", lambda: there("id:time-list") and not find("role:listboxoption within=time-list")); shot("no-time")
    do("key escape", "frame 3"); check("and Escape goes back", lambda: end() == "16:40" and panel())

    # Several days with hours.
    press("id:end-day"); shot("month"); check("a small month", lambda: there("id:day-picker"))
    month_day(3); check("two days longer, at the same hour", lambda: day(3) in label("id:end-day") and end() == "16:40" and not there("id:day-picker"))
    check("it stands among the whole days", lambda: there("id:held-day")); shot("several-days")
    press("id:end-day"); do("key left", "key left", "key left", "frame 3", "key enter", "frame 4"); check("the end before the start is said", lambda: there("id:event-wrong")); shot("wrong")
    press("id:event-save"); check("and not saved", lambda: panel() and not events("Tasting"))
    press("id:end-day"); do('type "' + f"{date(3).day} {date(3):%b}" + '"', "frame 3"); shot("month-typed"); do("key enter", "frame 4"); check("a day can be typed", lambda: day(3) in label("id:end-day") and not there("id:event-wrong"))
    press("id:start-day"); do(f'type "30.2.{today.year + 1}"', "frame 3", "key enter", "frame 3"); check("a day that does not exist is not taken", lambda: there("id:day-picker") and there("id:day-unread")); shot("no-day")
    press("id:event-save"); check("and holds the event", lambda: panel() and there("id:day-odd") and "30.2." in label("id:start-day") and not events("Tasting")); shot("no-day-held")
    press("id:start-day"); do("key cmd-a", f'type "{date(1).strftime("%d.%m.%Y")}"', "frame 3"); check("a day is typed over it", lambda: there("id:day-picker") and not there("id:day-unread"))
    press("id:event-save"); check("a day that is understood counts without Return, and it is saved over three days", lambda: has("Tasting", day(1), "14:10", day(3), "16:40")); shot("saved")
    do("key escape", "key escape", "frame 3")

    # Whole days and back.
    b = events("Tasting")[one("Tasting")]; do(f'click {b["x"] + 60:.0f} {b["y"] + 9:.0f}', "frame 5")
    press("id:event-all-day"); check("all day", lambda: start() is None and day(1) in label("id:start-day") and day(3) in label("id:end-day") and label("id:event-length") == "3 days"); shot("all-day")
    press("id:event-all-day"); check("and back with its hours", lambda: (start(), end()) == ("14:10", "16:40"))
    press("id:event-discard") if there("id:event-discard") else None
    do("key escape", "key escape", "frame 3")
    b = events("Tasting")[one("Tasting")]; w = box("id:hours")["width"] / 7; x, y = b["x"] + b["width"] - 2, b["y"] + 9
    do(f"drag {x:.0f} {y:.0f} to {x + w:.0f} {y:.0f}", "frame 5"); check("a day longer by its right edge, at the same hours", lambda: has("Tasting", "14:10", day(4), "16:40"))
    b = events("Tasting")[one("Tasting")]; x = b["x"] + 2
    do(f"drag {x:.0f} {y:.0f} to {x + w:.0f} {y:.0f}", "frame 5"); check("and shorter by its left one", lambda: has("Tasting", day(2), "14:10", day(4), "16:40"))
    b = events("Tasting")[one("Tasting")]; x = b["x"] + 60
    do(f"drag {x:.0f} {y:.0f} to {x - w:.0f} {y:.0f}", "frame 5"); check("moved it keeps its hours", lambda: has("Tasting", day(1), "14:10", day(3), "16:40"))
    do("key escape", "key escape", "frame 3")

    # Drawn from one evening into the next morning, and moved while the editor is open.
    morning(); do(f"drag {at(4, 19)} to {at(5, 9.9)}", "frame 4", "type Night shift", "frame 3"); shot("overnight")
    check("drawn into the next day", lambda: start() == "19:00" and end() == "10:00" and day(5) in label("id:end-day"))
    b = max((e["bounds"] for e in find("id:held-event")), key=lambda b: b["y"]); do(f'drag {b["x"] + 20:.0f} {b["y"] + 30:.0f} to {b["x"] + 20 - w:.0f} {b["y"] + 30 - HOUR:.0f}', "frame 5")
    check("the box is moved, and the editor stays", lambda: panel() and start() == "18:00" and end() == "09:00" and day(3) in label("id:start-day") and not events("Night shift"))
    b = max((e["bounds"] for e in find("id:held-event")), key=lambda b: b["y"]); do(f'drag {b["x"] + 40:.0f} {b["y"] + 2:.0f} to {b["x"] + 40:.0f} {b["y"] + 2 - HOUR:.0f}', "frame 5")
    check("pulled at its beginning", lambda: start() == "17:00" and end() == "09:00")
    do("key escape", "key escape", "frame 3"); check("nothing was kept", lambda: not events("Night shift"))

    # Another time zone.
    do(f"click {at(2, 9)}", "frame 3", "type Flight", "frame 3"); press("id:event-zone"); do("type tokyo", "frame 4", "key enter", "frame 5")
    check("by the clock of another place", lambda: "Tokyo" in label("id:event-zone") and start() == "09:00"); shot("zone")
    press("id:event-end-zone"); do("type london", "frame 4", "key enter", "frame 5"); check("and of a third one for the end", lambda: "London" in label("id:event-end-zone")); shot("flight")
    do("key escape", "key escape", "frame 3")

    # Repeating. The flight has scrolled the day to where it is.
    morning()
    do(f"click {at(1, 16)}", "frame 3", "type Choir", "frame 3"); press("id:event-repeats"); shot("repeat")
    press("id:repeat-2"); check("every week", lambda: "week" in label("id:event-repeats").lower() and there("id:repeat-next")); press("id:repeat-every-more"); press("id:weekday-4"); shot("repeat-week")
    check("every second week on two days", lambda: "2 weeks" in label("id:event-repeats") and "Fri" in label("id:event-repeats") + label("id:repeat-next"))
    press("id:repeat-3"); check("by the month, with places", lambda: there("id:place-1")); press("id:place-1"); shot("repeat-month")
    press("id:end-times"); shot("repeat-times"); check("a number of times", lambda: there("id:repeat-times-more")); press("id:end-on"); check("or until a date", lambda: there("id:until-day")); shot("repeat-until")
    was = label("id:until-day"); press("id:until-day"); do('type "31.6.2030"', "frame 3"); b = box("id:event-save"); do(f'click {b["x"] + 6:.0f} {b["y"] + 12:.0f}', "wait 200", "frame 4"); check("an odd last day holds the event as well", lambda: panel() and "31.6.2030" in label("id:until-day") and there("id:day-odd")); shot("until-odd")
    press("id:until-day"); do("key cmd-a", 'type "1.1.2020"', "frame 3", "key enter", "frame 3"); check("and one before it begins", lambda: there("id:day-odd") and "2020" in label("id:until-day"))
    press("id:until-day"); do("key cmd-a", 'type "' + was[-11:].split(" ", was[-11:].count(" ") - 2)[-1] + '"', "frame 3"); shot("until-typed"); do("key enter", "frame 3"); check("until the day that stood there", lambda: label("id:until-day") == was and not there("id:day-odd"))
    press("id:repeat-0"); check("and never", lambda: not there("id:repeat-next"))
    # Alerts.
    press("id:event-alerts"); do('type "25 min"', "frame 4"); shot("alert-step"); do("key enter", "frame 4"); check("an alert of one's own", lambda: there("id:alert-off-25"))
    press("id:event-alerts"); do("key enter", "frame 4"); check("and another", lambda: len([e for e in find("role:button within=event-panel") if (e["label"] or "").startswith("Take ")]) == 2); shot("alerts")
    do("key escape", "key escape", "frame 3")

    # The month.
    do("key m", "wait 300", "frame 4"); m = box("id:weeks"); mw, mh = m["width"] / 7, m["height"] / 6
    x, y = m["x"] + mw * 1.5, m["y"] + mh * 4.6
    do(f"drag {x:.0f} {y:.0f} to {x + 2 * mw:.0f} {y:.0f}", "frame 4", "type Camp", "frame 3"); shot("month-drawn")
    check("drawn over days of the month", lambda: panel() and label("id:event-length") == "3 days"); do("key enter", "frame 4")
    b = events("Camp")[one("Camp")]; do(f'drag {b["x"] + b["width"] - 4:.0f} {b["y"] + 8:.0f} to {b["x"] + b["width"] - 4 + mw:.0f} {b["y"] + 8:.0f}', "frame 5")
    do("key escape", "key escape", "frame 3"); check("and longer by its edge", lambda: abs(events("Camp")[one("Camp")]["width"] - 4 * mw) < 12); shot("month-longer")
    do("key w", "wait 300", "frame 4")
    # One line, and going to a date.
    heads = lambda: " ".join(e["label"] or "" for e in find("role:columnheader"))
    do("key escape", "key escape", "key c", "frame 3", 'type "Lunch 30.2.2028 13:00"', "wait 200", "frame 3"); check("a line with a day that is none names no other", lambda: "30.2.2028" in label("id:written-0") and ":" not in label("id:written-0")); shot("line-odd")
    do("key enter", "wait 300", "frame 4"); check("and leads to the field for it", lambda: panel() and there("id:day-odd") and "30.2.2028" in label("id:start-day") and start() == "13:00"); shot("line-odd-form")
    do("key escape", "key escape", "key escape", "frame 3", "key .", "wait 200", "frame 3", 'type "31.4.2028"', "wait 200", "frame 3"); shot("go-odd"); check("no other day to go to", lambda: any("understand" in (e["label"] or "") for e in find("role:listboxoption") + find("role:label") + find("role:text")) or not any(re.search(r"20\d\d", e["label"] or "") for e in find("role:listboxoption")))
    do("key cmd-a", 'type "25.1.2028"', "wait 200", "frame 3", "key enter", "wait 700", "frame 4"); shot("went"); check("a date with a year is that date", lambda: "25" in heads() and label("id:jump-name") == "January 2028")
finally:
    try: do("quit")
    except Exception: pass
    app.terminate(); app.wait()
print(f"{failed} failed" if failed else "all ok"); sys.exit(1 if failed else 0)
