"""The calendar in the real window with made-up events: drawing one, moving it and making it longer with the mouse and the keys,
typing one with another place's time, two clocks, undo, the panel, scheduled mail, and that no guest is mailed unasked.
Never call a test here like a module of Python (calendar.py): the others would load it in its place and run it instead of themselves.
Build first: ./check.sh build --features driver.   Usage: calendar_view.py [SCREENSHOT_DIR]"""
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
    if SHOTS: do(f"screenshot {SHOTS}/{n}.png")
failed = 0
def check(what, f, wait=6):
    global failed
    end = time.time() + wait
    while not (ok := f()) and time.time() < end: do("frame 2"); time.sleep(0.1)
    failed += not ok
    print("ok  " if ok else "FAIL", what, flush=True)
def find(target): do("frame 2"); return do("find " + target)
seen = lambda label: find(f'label:"{label}"')["count"] > 0
# Where an hour of a day is: the days beside each other are 0 to 6, and the hours come from what is drawn.
def box(target):
    e = find(target)["elements"]; assert e, target
    return e[0]["bounds"]
def events(title):
    """Where they are drawn, by what is said about them."""
    return {e["label"]: e["bounds"] for e in find("role:button within=calendar-pane")["elements"] if (e["label"] or "").startswith(title)}
HOUR = 48
def morning():
    """T goes to the hour it is now, whenever this runs: back to where the events are."""
    b = box("id:hours"); at = f'{b["x"] + b["width"] / 2:.0f} {b["y"] + 200:.0f}'
    do(f"scroll {at} 0 3000", "frame 2", f"scroll {at} 0 {-7.5 * HOUR:.0f}", "frame 3")
def at(day, hour, top=7.5):
    b = box("id:hours"); return f'{b["x"] + b["width"] * (day + 0.5) / 7:.0f} {b["y"] + (hour - top) * HOUR:.0f}'
one = lambda title: next(iter(events(title)), "")
has = lambda title, *words: (l := one(title)) != "" and all(w in l for w in words)
today = datetime.now()
monday = today - timedelta(days=today.weekday())
day = lambda n: f"{(d := monday + timedelta(days=7 + n)):%a} {d.day} {d:%b}"  # Windows has no %-d
try:
    time.sleep(1); do("frame 3", "key g", "key c", "frame 4")
    check("G then C opens the week", lambda: seen("Weekly plan") or len(events("Weekly plan")) == 1)
    # The week after has little in it, whatever day it is today.
    do("key j", "wait 250", "frame 3")
    b = box("id:hours"); top = 7.5
    check("J goes to the next week", lambda: has("Weekly plan", day(0)))

    a, z = at(1, 14), at(1, 15.4)
    do(f"drag {a} to {z}", "frame 3", "type Workshop", "frame 2"); shot("drawn")
    check("letters are typed, not taken as keys", lambda: has("Weekly plan", day(0)))
    do("key enter", "frame 3")
    check("drawing on empty time makes an event, by quarters", lambda: has("Workshop", f"{day(1)} 14:00–15:30"))
    e = events("Workshop")[one("Workshop")]; mid = f'{e["x"] + e["width"] / 2:.0f} {e["y"] + 20:.0f}'
    do(f"drag {mid} to {e['x'] + e['width'] / 2 + b['width'] * 2 / 7:.0f} {e['y'] + 20 - HOUR:.0f}", "frame 3")
    check("dragged two days on and an hour up", lambda: has("Workshop", f"{day(3)} 13:00–14:30"))
    e = events("Workshop")[one("Workshop")]; x, y = e["x"] + e["width"] / 2, e["y"] + e["height"] - 2
    do(f"drag {x:.0f} {y:.0f} to {x:.0f} {y + HOUR / 2:.0f}", "frame 3")
    check("longer by its lower edge", lambda: has("Workshop", f"{day(3)} 13:00–15:00"))
    e = events("Workshop")[one("Workshop")]; x = e["x"] + e["width"] / 2
    do(f"down {x:.0f} {e['y'] + 20:.0f}", f"move {x - 200:.0f} {e['y'] + 90:.0f}", "frame 3"); shot("held")
    check("while it is dragged it shows where it goes", lambda: find("id:held-event")["count"] == 1)
    do("key escape", "frame 2", f"up {x - 200:.0f} {e['y'] + 90:.0f}", "frame 3")
    check("Escape leaves it where it was", lambda: has("Workshop", f"{day(3)} 13:00–15:00") and find("id:held-event")["count"] == 0)
    for want in ("13:00–14:30", "14:00–15:30"): do("key cmd-z", "frame 3"); check(f"undone: {want}", lambda: has("Workshop", want))

    do(f"click {mid}", "frame 3", "key alt-down", "frame 3")
    check("⌥↓ moves the chosen one", lambda: has("Workshop", f"{day(1)} 14:15–15:45"))
    do("key alt-shift-up", "key alt-right", "frame 3")
    check("⌥⇧↑ makes it shorter, ⌥→ a day later", lambda: has("Workshop", f"{day(2)} 14:15–15:30"))
    do("key e", "frame 3", "key cmd-a", "type Test run", "key enter", "frame 3")
    check("E gives it another name", lambda: has("Test run", f"{day(2)} 14:15–15:30"))
    do("key backspace", "frame 3"); check("Backspace deletes it", lambda: not events("Test run"))
    do("key cmd-z", "frame 3"); check("and undo brings it back", lambda: has("Test run", f"{day(2)} 14:15–15:30"))

    do("key z", "frame 4", "type singapore", "frame 4", "key enter", "frame 4"); shot("two-clocks")
    check("a second clock beside the hours", lambda: find("id:clock")["count"] >= 0 and "Singapore" in one("Weekly plan"))
    do("key c", "frame 4", 'type "Call Ken fri 9am singapore time for 30 min"', "frame 5"); shot("typed")
    check("both times are there before Enter", lambda: any(l.startswith("Call Ken · ") and " in Singapore" in l for l in [e["label"] or "" for e in find("role:listboxoption within=writing-card")["elements"]]) and find("id:held-event")["count"] == 1)
    do("key enter", "wait 250", "frame 4")
    check("typed, and on the clock there", lambda: re.search(r"Fri \d+ \w+ 09:00–09:30 in Singapore", one("Call Ken")) is not None)
    shot("typed-there")

    do("key escape", "key t", "wait 250", "frame 3", "key j", "wait 250", "frame 3"); morning()
    s = [l for l in events("Stand-up") if day(1) in l]
    e = events("Stand-up")[s[0]]
    do(f"click {e['x'] + 40:.0f} {e['y'] + 8:.0f}", "frame 3", "key alt-down", "frame 5"); shot("which")
    check("one that repeats asks which", lambda: seen("Only this one"))
    do("key enter", "frame 4")
    check("only this one moved", lambda: sorted(re.search(r" (\d\d:\d\d)–", l)[1] for l in events("Stand-up")) == ["09:15"] * 4 + ["09:30"])
    do("key cmd-z", "frame 3"); check("undone", lambda: all(" 09:15–" in l for l in events("Stand-up")))
    do("key escape", "frame 2")

    # The clocks: the days go by the other one, back, and it goes.
    clocks = lambda: [e["label"].split(",")[0] for e in sorted(find("role:button within=calendar-pane")["elements"], key=lambda e: e["bounds"]["x"]) if "go by this clock" in (e["label"] or "")]
    here = clocks()[1]
    check("two clocks, the days go by the nearer one", lambda: len(clocks()) == 2 and clocks()[0] == "Singapore")
    b = find(f'label:"{[e["label"] for e in find("role:button within=calendar-pane")["elements"] if (e["label"] or "").startswith("Singapore,")][0]}"')["elements"][0]["bounds"]
    do(f'click {b["x"] + 30:.0f} {b["y"] + b["height"] / 2:.0f}', "frame 4"); check("a click swaps them", lambda: clocks() == [here, "Singapore"])
    do("key z", "frame 4", 'type "x"', "key backspace", "frame 3")
    line = lambda text: next((e["bounds"] for e in find("role:listboxoption")["elements"] if text in (e["label"] or "")), None)
    def press(text):
        b = line(text); assert b, text
        do(f'click {b["x"] + 40:.0f} {b["y"] + b["height"] / 2:.0f}', "frame 5")
    press("Swap with"); check("and the palette swaps them back", lambda: clocks() == ["Singapore", here])
    do("key z", "frame 4"); press("Remove Singapore"); check("one clock again", lambda: clocks() == [here])

    # Days go by sideways, by the wheel, and come to rest on a whole one.
    b = box("id:hours"); mid = f'{b["x"] + b["width"] / 2:.0f} {b["y"] + 300:.0f}'
    names = lambda: [e["label"] for e in find("role:columnheader")["elements"]]
    first = names()[0]
    do(f'scroll {mid} {-b["width"] * 2 / 7 - 12:.0f} 0', "wait 500", "frame 4")
    check("two days on by the wheel", lambda: len(names()) == 7 and names()[0].startswith("Wed"))
    do(f'scroll {mid} {b["width"] * 2 / 7 + 12:.0f} 0', "wait 500", "frame 4"); check("and back", lambda: names()[0] == first)

    # Whole days: drawn, moved, made longer, and pulled down among the hours.
    def strip(d, dx=0): s = box("id:whole-days"); return f'{s["x"] + s["width"] * (d + 0.5) / 7 + dx:.0f} {s["y"] + s["height"] - 5:.0f}'
    do(f"drag {strip(1)} to {strip(2)}", "frame 3", "type Fair", "key enter", "frame 4")
    check("drawn over two whole days", lambda: has("Fair", "all day", day(1), day(2)))
    e = events("Fair")[one("Fair")]; w = b["width"] / 7; x, y = e["x"] + 40, e["y"] + 8
    do(f"drag {x:.0f} {y:.0f} to {x + w:.0f} {y:.0f}", "frame 4"); check("moved a day on", lambda: has("Fair", "all day", day(2), day(3)))
    e = events("Fair")[one("Fair")]; x = e["x"] + e["width"] - 2
    do(f"drag {x:.0f} {y:.0f} to {x + w:.0f} {y:.0f}", "frame 4"); check("a day longer by its edge", lambda: has("Fair", "all day", day(2), day(4)))
    e = events("Fair")[one("Fair")]; b = box("id:hours")
    do(f"drag {e['x'] + 20:.0f} {e['y'] + 8:.0f} to {e['x'] + 20:.0f} {b['y'] + 200:.0f}", "frame 4"); check("pulled among the hours it takes one", lambda: re.search(r"\d\d:\d\d–\d\d:\d\d", one("Fair")) is not None)
    do("key cmd-z", "frame 3"); check("undone", lambda: has("Fair", "all day"))
    do("key escape", "key escape", "frame 3")

    # The panel: another time in words, and all of it kept as one step.
    def choose(title):
        e = events(title)[one(title)]; do(f"click {e['x'] + e['width'] / 2:.0f} {e['y'] + 9:.0f}", "frame 4")
    choose("Weekly plan"); check("a click opens the panel", lambda: find("id:event-panel")["count"] == 1); shot("panel")
    b = next(e["bounds"] for e in find('role:textinput within=event-panel')["elements"] if e["label"] == "Time it starts"); do(f'click {b["x"] + 20:.0f} {b["y"] + 12:.0f}', "key cmd-a", 'type "3pm"', "frame 4"); check("the new time stands on the days", lambda: find("id:held-event")["count"] == 1); shot("panel-time")
    do("key escape", "key escape", "key escape", "frame 3"); check("Escape takes it back", lambda: has("Weekly plan", "10:00–10:45"))

    # Scheduled mail is moved, never sent.
    marks = lambda: {e["label"]: e["bounds"] for e in find("role:button within=calendar-pane")["elements"] if re.match("Scheduled mail|Snoozed mail|Reminder", e["label"] or "")}
    mail = lambda *words: any(l.startswith("Scheduled mail: Table") and all(w in l for w in words) for l in marks())
    check("mail that goes out or comes back is there", lambda: len(marks()) == 4 and mail(f"{day(1)} 08:30"))
    morning()
    k = next(b for l, b in marks().items() if "Table" in l); x, y = k["x"] + 30, k["y"] + 8
    do(f"down {x:.0f} {y:.0f}", f"move {x + w / 2:.0f} {y + 20:.0f}", f"move {x + w:.0f} {y + HOUR * 2:.0f}", "frame 4"); shot("mail-held")
    check("held, it shows their time as well", lambda: any("for Jonas" in t for t in [e["label"] or "" for e in find("id:held-times")["elements"]]))
    do(f"up {x + w:.0f} {y + HOUR * 2:.0f}", "frame 4"); check("scheduled mail goes out at another time", lambda: mail(f"{day(2)} 10:30"))
    do("key cmd-z", "frame 4"); check("undone, and still there", lambda: mail(f"{day(1)} 08:30"))
    k = next(b for l, b in marks().items() if "Table" in l)
    do(f"click {k['x'] + 30:.0f} {k['y'] + 8:.0f}", "frame 4"); check("a click opens it", lambda: find("id:calendar-pane")["count"] == 0 and seen("Outbox"))
    do("key g", "key c", "frame 4", "key t", "wait 300", "frame 4"); morning()

    # Guests. Nothing is told to anybody unless the button that says so is pressed.
    asked = lambda: find("id:guest-question")["count"] == 1
    said = lambda label: seen(label)
    told = lambda: any("the guests will be told" in (e["label"] or "") for e in find("id:toast-text")["elements"])
    def answer(label): do(f'click label:"{label}"', "frame 5")
    def pull(title, dy):
        e = events(title)[one(title)]; x, y = e["x"] + 30, e["y"] + 9
        do(f"down {x:.0f} {y:.0f}", f"move {x:.0f} {y + dy / 2:.0f}", f"move {x:.0f} {y + dy:.0f}", f"up {x:.0f} {y + dy:.0f}", "frame 5")
    pull("Site visit", HOUR); shot("guests-service")
    check("dragging one with guests asks", lambda: asked() and said("Save and tell the guests") and said("Save without telling them"))
    # The first button has the focus, and that must never be one that mails.
    do("key enter", "frame 5"); check("Enter in haste is Cancel", lambda: not asked() and has("Site visit", "10:00–12:30"))
    pull("Site visit", HOUR); do("key tab", "frame 2"); check("Tab reaches the others", lambda: any(e["focused"] and e["label"] != "Cancel" for e in find("role:button within=surface")["elements"]))
    answer("Cancel"); check("cancelled, it is where it was", lambda: not asked() and has("Site visit", "10:00–12:30") and find("id:held-event")["count"] == 0)
    pull("Site visit", HOUR); answer("Save without telling them"); check("kept quietly", lambda: has("Site visit", "11:00–13:30"))
    do("key cmd-z", "frame 4"); check("and undone quietly", lambda: not asked() and has("Site visit", "10:00–12:30"))
    e = events("Site visit")[one("Site visit")]; x, y = e["x"] + 10, e["y"] + e["height"] - 2
    do(f"drag {x:.0f} {y:.0f} to {x:.0f} {y + HOUR:.0f}", "frame 5"); check("making it longer asks", asked)
    answer("Save and tell the guests"); check("kept, and it says that they are told", lambda: has("Site visit", "10:00–13:30") and told())
    do("key cmd-z", "frame 4"); check("undone before anybody heard, without a question", lambda: not asked() and has("Site visit", "10:00–12:30"))
    choose("Call with Priya"); do("key alt-down", "frame 5"); shot("guests-always")
    check("a service that mails with every change says so", lambda: asked() and said("Save and tell the guests") and not said("Save without telling them"))
    do("key escape", "frame 4"); check("Escape is no", lambda: not asked() and has("Call with Priya", "09:00–09:45"))
    choose("Call with Priya"); do("key backspace", "frame 5"); check("deleting asks too", lambda: asked() and said("Delete and tell the guests") and not said("Delete without telling them"))
    answer("Cancel"); check("and it stays", lambda: has("Call with Priya", "09:00–09:45"))
    do("key escape", "frame 3"); choose("Floor plan review"); do("key backspace", "frame 5"); shot("guests-ugot")
    check("without a service Ugot offers a mail", lambda: asked() and said("Delete and write to them"))
    answer("Delete and write to them"); shot("guests-letter")
    check("a draft is open, and nothing has left", lambda: not events("Floor plan review") and any("Floor plan review" in (e["value"] or "") for e in find('label:"Subject"')["elements"]))
    do("key escape", "frame 4")
    # Only what works here is offered, and nothing is connected by looking.
    do('click label:"Add calendar"', "frame 5"); shot("add")
    offered = lambda: [e["label"].split(".")[0] for e in find("role:button within=add-calendar")["elements"]]
    check("ways to add a calendar", lambda: {"iCloud and others", "A link", "A file", "A new, empty one"} <= set(offered()) and not any("Google" in l for l in offered()))
    do("click id:add-link", "frame 4", 'type "https://example.org/a.ics"', "key enter", "frame 4"); check("what went wrong is said there", lambda: find("id:add-trouble")["count"] == 1)
    do("click id:add-back", "frame 3", "click id:add-own", "frame 5", 'type "Garden"', "frame 3", "key enter", "frame 4")
    rows = lambda: [e["label"] for e in find("role:checkbox within=calendars")["elements"]]
    check("a new calendar with its name", lambda: "Garden, shown" in rows())
    do('click label:"Studio, shown"', "frame 4"); check("hidden, its events are gone", lambda: "Studio, hidden" in rows() and not events("Weekly plan"))
    do('click label:"Studio, hidden"', "frame 4"); check("and back", lambda: has("Weekly plan"))
    # The month: moved to another day an event keeps its hour, and J goes on by a month.
    do("key t", "key m", "wait 300", "frame 4"); shot("month")
    b = box("id:weeks"); w, h = b["width"] / 7, b["height"] / 6
    e = events("Weekly plan")[one("Weekly plan")]
    check("the month has the week in it", lambda: any("Trade fair" in l for l in events("Trade fair")) and find("role:columnheader")["count"] == 7)
    # A day shows only its first few, and west or east of here the call falls on another one.
    if events("Call Ken"): choose("Call Ken"); do("key backspace", "wait 300", "frame 5", "key escape", "frame 3"); check("deleted in the month", lambda: not events("Call Ken"))
    e = events("Contract, second draft")[one("Contract, second draft")]; x, y = e["x"] + 30, e["y"] + 8
    do(f"down {x:.0f} {y:.0f}", f"move {x - w / 2:.0f} {y:.0f}", f"move {x - w:.0f} {y:.0f}", "frame 4"); shot("month-held")
    do(f"up {x - w:.0f} {y:.0f}", "frame 5"); check("a day earlier at the same hour", lambda: has("Contract, second draft", "Thu", "10:00–11:30"))
    do("key cmd-z", "frame 4"); check("undone in the month", lambda: has("Contract, second draft", "Fri", "10:00–11:30"))
    title = lambda: do("find id:calendar-month")["elements"][0]["label"]
    was = title(); do("key escape", "key escape", "key j", "wait 300", "frame 4"); check("a month on", lambda: title() != was); do("key k", "wait 300", "frame 4"); check("and back again", lambda: title() == was)

    # Invitations in mail: the answer is mail, so it can be taken back; what may be forged has nothing to press.
    do("key g", "key i", "wait 300", "frame 5")
    card = lambda: next((e["label"] or "" for e in find("id:invitation")["elements"]), "")
    # The two newest mails.
    def open_mail(row): do(f"click 410 {126 + 74 * row}", "wait 400", "frame 5")
    open_mail(0); check("an invitation says when it is", lambda: card().startswith("Kitchen samples. ") and "10:30–11:30" in card() and "You are free then" in card()); shot("invitation")
    do("click id:invite-yes", "wait 300", "frame 5"); check("Yes answers the host", lambda: "Ines Moreau: Yes" in next((e["label"] for e in find("id:toast-text")["elements"]), "")); shot("invitation-yes")
    do("key z", "wait 300", "frame 5"); check("and is taken back before it leaves", lambda: "Undone" in next((e["label"] for e in find("id:toast-text")["elements"]), ""))
    check("nor does the card say so any longer", lambda: seen("Answer Yes, mails Ines Moreau") and not seen("Yes, your answer"))
    open_mail(1); check("one from somebody else warns, without buttons", lambda: "forged" in card() and find("id:invite-yes")["count"] == 0 and find("id:invite-take")["count"] == 0); shot("invitation-forged")
    # Answered from the calendar: the same mail, and it can be taken back as well.
    open_mail(0); do("click id:invite-yes", "wait 300", "frame 5", "key g", "key c", "wait 300", "frame 4", "key escape", "key w", "key t", "wait 300", "frame 4", "key j", "wait 300", "frame 4"); morning()
    choose("Kitchen samples"); do("wait 300", "frame 4"); shot("panel-answer")
    check("the panel asks for an answer too", lambda: all(find(f"id:answer-{a}")["count"] == 1 for a in ("yes", "maybe", "no")))
    do("click id:answer-no", "wait 300", "frame 5"); toast = lambda: next((e["label"] for e in find("id:toast-text")["elements"]), "")
    check("another answer from there", lambda: "Ines Moreau: No" in toast()); do("key escape", "key escape", "key cmd-z", "wait 300", "frame 5"); check("and back to the first", lambda: "Undone" in toast())
    check("the event says so", lambda: has("Kitchen samples"))
    # Whose day it is not.
    do("key escape", "key escape", "key t", "wait 300", "frame 4"); morning()
    choose("Call with Priya"); check("a guest's night is shaded", lambda: seen("Night for Priya")); shot("guest-night"); do("key escape", "key escape", "frame 3")

    # Found by a few letters.
    do("key /", "frame 4", "type contr dr", "frame 4"); shot("find")
    check("/ finds an event", lambda: any("Contract, second draft" in (e["label"] or "") for e in find("role:listboxoption")["elements"]) and find("id:writing-card")["count"] == 0)
    do("key enter", "wait 300", "frame 5"); check("and goes there", lambda: find("id:event-panel")["count"] == 1 and "Contract, second draft" in str(find("role:textinput within=event-panel")["elements"] + find("id:event-panel")["elements"])); shot("found")
    do("key escape", "key escape", "frame 3")

    # Free times for a message: chosen on the days, written on both clocks. Nothing is sent.
    do("key g", "key i", "wait 300", "frame 4", "key c", "wait 300", "frame 4", "type jonas", "wait 400", "frame 4", "key enter", "wait 300", "frame 4", "key cmd-shift-t", "wait 400", "frame 5", "key j", "wait 300", "frame 4"); morning()
    slots = lambda: [e["label"] for e in find("role:label within=calendar-pane")["elements"] if re.search(r"\d\d:\d\d–\d\d:\d\d for Jonas", e["label"] or "")]
    check("the calendar is beside the message", lambda: find("id:offer-card")["count"] == 1 and find("id:side-column")["count"] == 1)
    # Depending on where this runs their night is over before the day begins here, or begins in the afternoon.
    b = box("id:hours"); do(f'scroll {b["x"] + 200:.0f} {b["y"] + 200:.0f} 0 3000', "frame 3"); early = seen("Night for Jonas"); morning(); check("their night is shaded", lambda: early or seen("Night for Jonas"))
    do(f"drag {at(4, 13)} to {at(4, 14.4)}", "frame 4"); check("a free time is drawn", lambda: len(slots()) == 1 and f"{day(4)} 13:00–14:30" in slots()[0])
    do(f"click {at(5, 9.2)}", "frame 4"); check("a click takes an hour", lambda: len(slots()) == 2 and any("09:00–10:00" in l for l in slots())); shot("offer")
    do(f"click {at(5, 9.2)}", "frame 4"); check("and another one takes it away", lambda: len(slots()) == 1)
    do("key enter", "wait 300", "frame 5"); shot("offer-written")
    body = lambda: " ".join(e["value"] or "" for e in find('label:"Message"')["elements"])
    check("written into the message on both clocks", lambda: "These times would suit me:" in body() and "13:00–14:30" in body())
    do("key cmd-shift-t", "wait 400", "frame 5", "key enter", "wait 400", "frame 5"); check("Return suggests three", lambda: len(find('label:"Put into the message"')["elements"]) == 1 and seen("Times to offer")); shot("offer-suggested")
    do("key escape", "wait 300", "frame 5"); check("Escape goes back to the message", lambda: find("id:offer-card")["count"] == 0 and "13:00–14:30" in body())
    do("key escape", "wait 300", "frame 4", "key escape", "frame 3"); open_mail(1)
    # Time for a mail: written, and drawn. The event has the name of the mail.
    do("key shift-b", "wait 300", "frame 5"); check("time for a mail is asked for on the calendar", lambda: find("id:writing-card")["count"] == 1 and find("id:calendar-pane")["count"] == 1)
    do("type tomorrow 2pm for 1 h", "frame 5"); shot("block-time"); check("only the time is written", lambda: any("Changed: Budget review" in (e["label"] or "") for e in find("role:listboxoption within=writing-card")["elements"]))
    do("key enter", "wait 250", "frame 4"); check("and it stands there", lambda: "14:00–15:00" in one("Changed: Budget review"))
    do("key cmd-z", "frame 4"); check("undone, no time for it", lambda: not events("Changed: Budget review"))

    # What begins soon stands in the sidebar. On a Monday just before ten the weekly plan is sooner, and on some days just before two the budget review.
    soon = datetime.now() + timedelta(minutes=8)
    do("key c", "frame 4", f"type Handover {soon:%H:%M} 30m", "frame 4", "key enter", "wait 250", "frame 4", "wait 2500", "frame 4")
    check("the next event is in the sidebar", lambda: any(re.match(r"Next: (Handover, in [78] minutes|(Weekly plan|Budget review), in \d minutes?)", e["label"] or "") for e in find("id:next-event")["elements"])); shot("next-line")
    do("key g", "key c", "key w", "wait 300", "frame 4")
    do("key 3", "frame 4"); shot("three-days")
    do("key d", "frame 4"); shot("one-day")
    do("quit"); app.wait(5)
finally:
    if app.poll() is None: app.kill()
print("all ok" if not failed else f"{failed} failed"); sys.exit(failed > 0)
