"""Sharing a calendar in the real window, with made-up people: who has access, giving, changing and taking it away, a mail only where the
user wants one, the address for everybody, offers, and a copy as a file or a mail. Also in small windows, other languages and both themes.
Build first: ./check.sh build --features driver.   Usage: sharing.py [SCREENSHOT_DIR]
It copies for real, so on a Mac it keeps everything on the clipboard and puts it back."""
import json, os, subprocess, sys, tempfile, time
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
SHOTS = os.path.abspath(sys.argv[1]) if len(sys.argv) > 1 else None
FILES = tempfile.mkdtemp(prefix="ugot-sharing-")
MAC = sys.platform == "darwin"
if MAC:
    from clip import clip
    assert clip("save", FILES + "/clip") == "true"
def give_back():
    if MAC and os.path.exists(FILES + "/clip"): clip("load", FILES + "/clip"); os.remove(FILES + "/clip")
failed = 0
# What the service is like, window, size of the text, language, theme.
for how, size, text, lang, theme in (("", "1200x900", 100, "en", "light"), ("maybe", "1200x900", 100, "en", "dark"), ("never", "760x480", 100, "de", "light"), ("offers", "760x480", 130, "de", "dark"), ("public", "760x480", 130, "de", "light"), ("untold", "1200x900", 100, "en", "dark"),
                                     ("ask", "760x480", 130, "fr", "light"), ("fails", "1100x700", 130, "ja", "dark"), ("elsewhere", "760x480", 100, "ko", "light")):
    wide, tall = map(int, size.split("x"))
    words = json.load(open(f"{ROOT}/crates/core/lang/{lang}.json", encoding="utf8")) if lang != "en" else {}
    t = lambda s: words.get(s, s.split("||")[0])
    browser = f"{FILES}/browser-{how}"
    app = subprocess.Popen([os.environ.get("UGOT_TEST_APP", ROOT + "/target/app/debug/ugot"), "--demo", "calendar"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
                           env={**os.environ, "UGOT_TEST_REGION": "de-DE", "UGOT_TEST_LANG": lang, "UGOT_TEST_THEME": theme, "UGOT_TEST_SIZE": str(text), "UGOT_TEST_SHARING": how, "UGOT_TEST_SAVE": FILES, "UGOT_TEST_BROWSER": browser, "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": size})
    def do(*lines):
        for l in lines:
            app.stdin.write(l + "\n"); app.stdin.flush()
            while not (r := app.stdout.readline()).startswith('{"ok"'): assert r, "the app ended: " + l
            r = json.loads(r); assert r["ok"], (l, r)
        return r
    def shot(n):
        if SHOTS: do("frame 3", f"screenshot {SHOTS}/share-{how or 'choice'}-{size}-{text}-{lang}-{n}.png")
    def check(what, f, wait=5):
        global failed
        end = time.time() + wait
        while not (ok := bool(f())) and time.time() < end: do("frame 2"); time.sleep(0.1)
        failed += not ok
        print("ok  " if ok else "FAIL", how or "choice", size, lang, what, flush=True)
    find = lambda s: do("frame 2", "find " + s)["elements"]
    label = lambda s: (find(s) or [{}])[0].get("label") or ""
    people = lambda: [e["label"] for e in find("role:listitem within=share-people")] or [label(f"id:share-person-{i}") for i in range(9) if find(f"id:share-person-{i}")]
    def one(s): e = find(s); return e[0]["bounds"] if e else None
    def press(s):
        """What is further down in the dialog has to be scrolled to first."""
        at = f"{wide / 2:.0f} {tall / 2:.0f}"
        do(f"scroll {at} 0 3000", "frame 2")
        for _ in range(40):
            b = one(s)
            if b and b["y"] > 60 and b["y"] + b["height"] < tall - 40: break
            do(f"scroll {at} 0 -60", "frame 2")
        assert b, s
        inside(s, b); do(f"click {b['x'] + b['width'] / 2:.0f} {b['y'] + b['height'] / 2:.0f}", "frame 4")
    def inside(s, b):
        global failed
        if b["x"] < 0 or b["x"] + b["width"] > wide + 1: failed += 1; print("FAIL", how, size, lang, s, "leaves the window", b)
    def open_it(name):
        do("key escape", "frame 2", "key cmd-k", "frame 3", f"type {t('Share {name}…||a calendar').format(name=name)}", "frame 4", "key enter", "wait 300", "frame 4")
        check(f"the window about {name} opens", lambda: find("id:share"))
    def close():
        do("key escape", "wait 200", "frame 3"); check("Escape closes it", lambda: not find("id:share"))
    choose = lambda n: do(*["key down"] * n, "key enter", "frame 4")
    try:
        time.sleep(1); do("frame 3", "key g", "key c", "wait 300", "frame 4")
        if how == "":
            # The menu of a calendar leads there too, and a name that is typed there is still a name.
            row = next(e for e in find("role:checkbox") if (e["label"] or "").startswith("Studio"))["bounds"]
            do(f"click {row['x'] + 40:.0f} {row['y'] + 10:.0f} right", "frame 4"); check("the menu of a calendar has it", lambda: find(f'label:"{t("Share…")}"')); do("key escape", "frame 2")
            open_it("Studio"); check("one that is only here cannot be shared", lambda: not find("id:share-people") and find("id:share-file")); shot("here"); close()
        open_it("Clients"); shot("open")
        if how in ("", "maybe", "never", "offers", "fails"):
            check("everybody is listed with what they may do", lambda: len(people()) == 4 and t("See everything") in people()[2] and t("has not answered yet") in people()[2])
        if how == "":
            check("nothing can be given to nobody", lambda: find("id:share-add")[0].get("disabled", True))
            do("click id:share-to", "frame 2", "type jonas", "wait 200", "frame 4"); shot("suggest"); check("names are suggested", lambda: (b := one("id:contacts")) and b["height"] > 20 and find("id:contact-0"))
            do("key enter", "frame 3", "type ann@test.example", "key enter", "frame 3")
            press("id:share-role"); shot("roles"); choose(1)
            check("the box about a mail is there and empty", lambda: find("id:share-mail") and not find("id:share-mail")[0].get("checked")); shot("ready")
            press("id:share-add"); check("both have access, once each", lambda: len(people()) == 6 and "ann@test.example" in people()[5] and t("See only when I am busy") in people()[5]); check("and that is said", lambda: "ann@test.example" in label("id:share-done")); shot("added")
            press("id:share-right-1"); choose(1); check("a change is asked about first", lambda: "Marta" in label("id:share-question") and find("id:share-mail")); shot("change")
            press("id:share-back"); check("Back changes nothing", lambda: t("Change events") in people()[1])
            press("id:share-right-1"); choose(1); press("id:share-yes"); check("and the button does it", lambda: t("See only when I am busy") in people()[1])
            press("id:share-off-2"); shot("end"); press("id:share-yes"); check("access is taken away", lambda: len(people()) == 5 and not any("tom@" in p for p in people()))
            press("id:share-link"); check("public is asked about first", lambda: find("id:share-question") and not find("id:share-address")); shot("public"); press("id:share-yes")
            check("the address is there", lambda: label("id:share-address").startswith("https://")); shot("address")
            press("id:share-copy"); check("copied", lambda: label("id:share-done") == t("The address is copied") and (not MAC or clip("text") == label("id:share-address")))
            give_back()
            press("id:share-link-off"); shot("private"); press("id:share-yes"); check("and it is gone again", lambda: not find("id:share-address"))
            press("id:share-file"); shot("copy"); check("it says that titles and places are as they are written", lambda: find("id:share-why")); press("id:share-notes"); check("only where links stay out", lambda: not find("id:share-why")); press("id:share-yes")
            check("the file is there with nobody's address in it", lambda: os.path.exists(FILES + "/Clients.ics") and "Site visit" in (f := open(FILES + "/Clients.ics").read()) and "@moreau" not in f)
            check("and the window is closed", lambda: not find("id:share")); shot("saved")
            open_it("Clients"); press("id:share-by-mail"); press("id:share-busy"); shot("copy-mail"); press("id:share-yes"); do("wait 400", "frame 4"); shot("mail")
            check("a message is open with the file, and nobody in it", lambda: not find("id:share") and find("id:from")); do("key escape", "wait 300", "frame 3")
            # Without the mouse.
            open_it("Clients")
            seen = []
            for _ in range(24):
                do("key tab", "frame 2"); seen += [(r, e["label"]) for r in ("button", "text-input", "checkbox") for e in find("role:" + r) if e["focused"]]
            check("Tab reaches everything, and all of it has a name", lambda: all(l for _, l in seen) and all(any(w in l for _, l in seen) for w in ("What Marta Lind may do", "Take the access of Marta Lind away", "Give access to", "What they may do", "Google sends them a mail", "Make it public", "Send as a file", "Send by mail", "Close")) or print(seen)); close()
            open_it("Holidays"); check("somebody else's cannot be shared", lambda: not find("id:share-people")); close()
        if how in ("maybe", "never", "offers"):
            do("click id:share-to", "frame 2", "type ann@test.example", "key enter", "frame 3") if how == "maybe" else None
        if how == "maybe":
            check("it is said that the service may mail", lambda: find("id:share-may-mail") and not find("id:share-mail") and find(f'label:"{t("Give access, even if they get a mail")}"')); shot("may")
            press("id:share-add"); check("and then it is done", lambda: len(people()) == 5)
            press("id:share-off-1"); check("also before access is taken away", lambda: find("id:share-may-mail")); shot("may-end"); press("id:share-yes"); check("done", lambda: len(people()) == 4)
        if how == "never":
            check("no box where nothing is mailed", lambda: not find("id:share-mail") and not find("id:share-may-mail"))
            press("id:share-link-off"); shot("secret"); press("id:share-yes"); check("the secret address is gone", lambda: not find("id:share-address")); press("id:share-link"); shot("make"); press("id:share-yes"); check("and there is a new one", lambda: find("id:share-address"))
            press("id:share-file"); shot("copy"); press("id:share-back")
        if how == "maybe": check("where the service says nothing of an address, that is said", lambda: find("id:share-why"))
        if how in ("public", "untold"):
            check("an address that cannot be shown is there all the same, and why", lambda: find("id:share-why") and find("id:share-link-off") and not find("id:share-address") and not find("id:share-link")); shot(how)
            press("id:share-link-off"); press("id:share-yes"); check("it can be taken away", lambda: find("id:share-link") and not find("id:share-why") and not find("id:share-link-off"))
        if how == "offers":
            press("id:share-accept-0"); check("an offer is taken", lambda: "Harbour Street" in label("id:share-done") and not find("id:share-offer-1")); shot("offers"); press("id:share-decline-0"); check("another declined", lambda: "Samples" in label("id:share-done") and not find("id:share-offer-0"))
        if how == "ask":
            check("it says why another permission is needed", lambda: find("id:share-allow") and not find("id:share-people")); press("id:share-allow"); check("and goes on with it", lambda: len(people()) == 4)
        if how == "elsewhere":
            press("id:share-page"); check("the button leads to the page", lambda: os.path.exists(browser) and "icloud.com" in open(browser).read())
            press("id:share-file"); check("macOS does not say what is private, and that is said", lambda: find("id:share-mac") and not find("id:share-private")); shot("mac"); press("id:share-busy"); check("but not where only Busy is in it", lambda: not find("id:share-mac")); press("id:share-back")
        if how == "fails":
            do("click id:share-to", "frame 2") if one("id:share-to") and one("id:share-to")["y"] < tall - 60 else press("id:share-to")
            do("type ann@test.example", "key enter", "frame 3"); press("id:share-add"); check("what went wrong is said, and the list is as it is there", lambda: "502" in label("id:share-trouble") and len(people()) == 4); shot("trouble")
        close()
    finally:
        try: do("quit")
        except Exception: pass
        app.terminate(); app.wait()
        give_back()
print(f"{failed} failed" if failed else "all ok"); sys.exit(1 if failed else 0)
