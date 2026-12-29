"""Online meetings in the real window with made-up events: a room at Jitsi, a link of the user's own that is offered again, and a wish
for Google Meet, each kept only when the event is saved and gone with undo. In other languages, small windows and both themes.
Build first: ./check.sh build --features driver.   Usage: meetings.py [SCREENSHOT_DIR]"""
import json, os, subprocess, sys, time
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
SHOTS = sys.argv[1] if len(sys.argv) > 1 else None
failed = 0
# Window, size of the text, language, theme.
for size, text, lang, theme in (("1320x840", 100, "en", "light"), ("760x480", 100, "de", "dark"), ("760x480", 130, "fr", "light"), ("1100x700", 130, "ja", "dark")):
    wide, tall = map(int, size.split("x"))
    app = subprocess.Popen([os.environ.get("UGOT_TEST_APP", ROOT + "/target/app/debug/ugot"), "--demo", "calendar"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
                           env={**os.environ, "UGOT_TEST_REGION": "de-DE", "UGOT_TEST_LANG": lang, "UGOT_TEST_THEME": theme, "UGOT_TEST_SIZE": str(text), "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": size})
    def do(*lines):
        for l in lines:
            app.stdin.write(l + "\n"); app.stdin.flush()
            while not (r := app.stdout.readline()).startswith('{"ok"'): assert r, "the app ended"
            r = json.loads(r); assert r["ok"], (l, r)
        return r
    def shot(n):
        if SHOTS: do("frame 3", f"screenshot {SHOTS}/meet-{size}-{text}-{lang}-{n}.png")
    def check(what, f, wait=5):
        global failed
        end = time.time() + wait
        while not (ok := bool(f())) and time.time() < end: do("frame 2"); time.sleep(0.1)
        failed += not ok
        print("ok  " if ok else "FAIL", size, lang, what, flush=True)
    find = lambda t: do("frame 2", "find " + t)["elements"]
    def one(t): e = find(t); return e[0]["bounds"] if e else None
    label = lambda t: (find(t) or [{}])[0].get("label") or ""
    inside = lambda b: b and b["x"] >= -1 and b["y"] >= -1 and b["x"] + b["width"] <= wide + 1 and b["y"] + b["height"] <= tall + 1
    def press(t):
        """In a small window the panel has to be scrolled to it first, and the bar that offers undo lies over it for a while."""
        end = time.time() + 15
        while find("id:toast-text") and wide < 1000 and time.time() < end: time.sleep(0.3)
        p = one("id:event-body"); at = f'{p["x"] + p["width"] / 2:.0f} {p["y"] + p["height"] / 2:.0f}'
        do(f"scroll {at} 0 2000", "frame 2")
        for _ in range(12):
            b = one(t)
            if b and (t == "id:event-save" or b["y"] > p["y"] + 4 and b["y"] + b["height"] < p["y"] + p["height"] - 4): break
            do(f"scroll {at} 0 -50", "frame 2")
        do(f"click {t}", "wait 150", "frame 4")
    def pick(words): do(f'type "{words}"', "frame 4", "key enter", "wait 200", "frame 5")
    title = lambda: [e for e in find("role:button within=calendar-pane") if (e["label"] or "").startswith("Huddle")]
    def reopen():
        if not one("id:event-panel"): b = title()[0]["bounds"]; do(f'click {b["x"] + 12:.0f} {b["y"] + 8:.0f}', "wait 200", "frame 4")
    try:
        time.sleep(1); do("frame 3", "key g", "key c", "wait 300", "frame 4", "key d", "wait 300", "frame 4", "key j", "key j", "key j", "wait 300", "frame 4")
        do("key c", "frame 4", 'type "Huddle 13:00"', "frame 4", "key enter", "wait 300", "frame 5")
        check("an event without a meeting", lambda: title()); reopen()
        check("offers one, and nothing to join", lambda: label("id:event-meeting-add") and not find("id:event-join")); shot("none")

        # Jitsi: a room is only a name.
        press("id:event-meeting-add"); shot("choose"); pick("jitsi")
        check("a room at Jitsi stands in the place", lambda: label("id:event-meeting") == "Jitsi" and "https://meet.jit.si/Ugot-" in str(find("role:textinput within=event-panel"))); shot("jitsi")
        check("but there is nothing to join before it is saved", lambda: not find("id:event-join"))
        press("id:event-save"); reopen(); check("saved, it can be joined", lambda: find("id:event-join")); shot("join")
        p = one("id:event-panel"); do(f'scroll {p["x"] + p["width"] / 2:.0f} {p["y"] + p["height"] / 2:.0f} 0 2000', "frame 2")
        check("and all is inside the window", lambda: inside(one("id:event-panel")) and inside(one("id:event-join")))
        do("key escape", "key escape", "frame 3", "key cmd-z", "wait 200", "frame 4"); reopen()
        check("gone with undo", lambda: label("id:event-meeting-add") and not find("id:event-join"))

        # The user's own.
        press("id:event-meeting-add"); do('type "slack"', "frame 4", "key enter", "wait 200", "frame 4"); shot("own")
        do('type "Team https://app.slack.com/huddle/T1/C1"', "frame 4"); shot("own-typed"); do("key enter", "wait 200", "frame 5")
        check("a link of one's own, by its name", lambda: label("id:event-meeting") == "Team")
        press("id:event-meeting-off"); check("taken off again", lambda: label("id:event-meeting-add"))
        press("id:event-meeting-add"); pick("Team"); check("and offered again", lambda: label("id:event-meeting") == "Team")
        press("id:event-save"); reopen(); check("saved with the event", lambda: label("id:event-meeting") == "Team" and find("id:event-join")); shot("team")
        do("key escape", "key escape", "frame 3", "key cmd-z", "wait 200", "frame 4"); reopen()

        # In a calendar of Google.
        press("id:event-calendar"); pick("Clients")
        check("Google Meet with one click", lambda: "Google Meet" in label("id:event-meeting-add")); shot("meet-offer")
        press("id:event-meeting-more"); shot("meet-choose"); do("key escape", "wait 100", "frame 3")
        press("id:event-meeting-add"); check("a wish until it is saved", lambda: label("id:event-meeting") == "Google Meet" and find("id:event-save")); shot("meet-wish")
        press("id:event-save"); reopen(); check("then the service is asked for it", lambda: label("id:event-meeting") == "Google Meet" and not find("id:event-save") and not find("id:event-join")); shot("meet-waits")
        do("key escape", "key escape", "frame 3", "key cmd-z", "wait 200", "frame 4"); reopen()
        check("undone, the wish is gone", lambda: label("id:event-meeting-add"))
    finally:
        try: do("quit")
        except Exception: pass
        app.terminate(); app.wait()
print(f"{failed} failed" if failed else "all ok"); sys.exit(1 if failed else 0)
