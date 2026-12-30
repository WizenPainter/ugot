"""The calendar in the smallest window, with the largest text and in other languages: the panel never hides the event that it is about,
and panels, dialogs and the card of an invitation stay inside the window.
Build first: ./check.sh build --features driver.   Usage: calendar_fits.py [SCREENSHOT_DIR]"""
import json, os, re, subprocess, sys, time
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
SHOTS = sys.argv[1] if len(sys.argv) > 1 else None
failed = 0
# Window, size of the text, language, theme. The second is what a laptop of 1366 by 768 leaves.
for size, text, lang, theme in (("1320x840", 100, "en", "dark"), ("1366x688", 100, "es", "light"), ("760x480", 100, "de", "light"), ("760x480", 130, "de", "dark"), ("1100x700", 130, "ja", "light")):
    wide, tall = map(int, size.split("x"))
    app = subprocess.Popen([os.environ.get("UGOT_TEST_APP", ROOT + "/target/app/debug/ugot"), "--demo", "calendar"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
                           env={**os.environ, "UGOT_TEST_REGION": "de-DE", "UGOT_TEST_LANG": lang, "UGOT_TEST_THEME": theme, "UGOT_TEST_SIZE": str(text), "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": size})
    name = f"{size}-{text}-{lang}"
    def do(*lines):
        for l in lines:
            app.stdin.write(l + "\n"); app.stdin.flush()
            while not (r := app.stdout.readline()).startswith('{"ok"'): assert r, "the app ended"
            r = json.loads(r); assert r["ok"], (l, r)
        return r
    def shot(n):
        if SHOTS: do("frame 3", f"screenshot {SHOTS}/fits-{name}-{n}.png")
    def check(what, ok):
        global failed
        failed += not ok
        print("ok  " if ok else "FAIL", name, what, flush=True)
    find = lambda t: do("frame 2", "find " + t)["elements"]
    def one(t): e = find(t); return e[0]["bounds"] if e else None
    inside = lambda b: b and b["x"] >= -1 and b["y"] >= -1 and b["x"] + b["width"] <= wide + 1 and b["y"] + b["height"] <= tall + 1
    TITLES = ("Trade fair", "Hugo stays", "Town holiday", "Stand-up", "Weekly plan", "Site visit", "Floor plan", "Call with", "Samples", "Lunch with", "Drawing", "Budget", "Photos", "Swimming", "Contract", "Dinner", "Market", "Night train")
    def events(): return {e["label"]: e["bounds"] for e in find("role:button within=calendar-pane") if (e["label"] or "").startswith(TITLES)}
    def panels(view):
        """Each event that is in sight is opened. What it is called has to stay in sight."""
        area = one("id:hours") or one("id:weeks"); n, bad = 0, []
        for label in list(events()):
            b = events().get(label)  # The hours move with each one.
            if not b: continue
            y = b["y"] + min(8, b["height"] / 2); x = max(b["x"], area["x"]) + 14
            if y > area["y"] + area["height"] - 4 or x > wide - 4 or b["height"] < 6 or (b["y"] < area["y"] and b["y"] + b["height"] > area["y"] + 1): continue
            do(f"click {x:.0f} {y:.0f}", "frame 5"); p = one("id:event-panel"); now = events().get(label)
            # The days have moved since: that was empty time, and a new event.
            if p and one("id:held-event"): do("key escape", "key escape", "frame 2"); continue
            if not p or not now: do("key escape", "frame 2"); continue
            n += 1
            tx, ty = max(now["x"], area["x"]) + 10, now["y"] + 7
            hidden = p["x"] - 1 < tx + 20 and tx < p["x"] + p["width"] and p["y"] - 1 < ty + 6 and ty - 4 < p["y"] + p["height"]
            if hidden or not inside(p) or not 0 < ty < tall: bad.append((label[:40], now, p)); shot(f"{view}-bad")
            if n in (1, 6): shot(f"{view}-panel{n}")
            do("key escape", "key escape", "frame 3")
        for b in bad[:4]: print("    ", b)
        check(f"{view}: {n} events stay in sight beside their panel", n > (0 if view == "day" else 5) and not bad)
    try:
        time.sleep(1); do("frame 3", "key g", "key c", "wait 300", "frame 4", "key w", "wait 300", "frame 4")
        def top():
            b = one("id:hours"); at = f'{b["x"] + b["width"] / 2:.0f} {b["y"] + b["height"] / 2:.0f}'
            do(f"scroll {at} 0 3000", "frame 2", f"scroll {at} 0 {-8.5 * 48 * text / 100:.0f}", "frame 3")
        top(); shot("week"); panels("week")
        do("key m", "wait 300", "frame 4"); shot("month"); panels("month")
        do("key w", "key k", "key d", "wait 300", "frame 4"); top(); shot("day"); panels("day"); do("key w", "key t", "wait 300", "frame 4")

        # The dialogs.
        do("key cmd-k", "frame 4", "type caldav", "frame 4", "key enter", "wait 200", "frame 4")
        for page in ("add-server", "add-link", "add-account"):
            e = find(f"id:{page}")
            if page == "add-server": shot("add"); check("add calendar is inside the window", inside(one("id:add-calendar")))
            if not e: continue
            do(f"click id:{page}", "wait 200", "frame 4"); shot(page); check(f"{page} is inside the window", inside(one("id:add-calendar"))); do("click id:add-back", "frame 3")
        do("key escape", "frame 3")
        do("key g", "key i", "wait 400", "frame 5", f"click 410 {126 * text / 100:.0f}", "wait 500", "frame 5"); shot("invitation")
        card = one("id:invitation"); check("the invitation is inside the window", inside(card))
        b = [one(f"id:invite-{a}") for a in ("yes", "maybe", "no")]; check("and so are its answers", all(inside(x) for x in b))
        do("key c", "wait 300", "frame 4", "type jonas", "wait 400", "frame 4", "key enter", "wait 300", "frame 4", "key cmd-shift-t", "wait 400", "frame 5", "key enter", "wait 400", "frame 5"); shot("offer")
        check("choosing times for a message is inside the window", inside(one("id:offer-card")) and all(inside(one(f"id:offer-{b}")) for b in ("put", "suggest", "cancel")) and one("id:hours")["width"] > 250)
        chosen = [e["bounds"] for e in find("role:label within=calendar-pane") if re.search(r"\d\d:\d\d–\d\d:\d\d.*Jonas|Jonas.*\d\d:\d\d–\d\d:\d\d", e["label"] or "")]
        check("and what was chosen is above the card", chosen and min(b["y"] + b["height"] for b in chosen) <= one("id:offer-card")["y"] + 1)
    finally:
        try: do("quit")
        except Exception: pass
        app.terminate(); app.wait()
print(f"{failed} failed" if failed else "all ok"); sys.exit(1 if failed else 0)
