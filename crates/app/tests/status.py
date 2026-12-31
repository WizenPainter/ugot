"""Takes the mail server away and back while the window is open, and reads what the window says.
Then asks for a check of six accounts, every one with a server of its own.
Build first: ./check.sh build --features driver.   Usage: status.py [SCREENSHOT_DIR [LANGUAGE …]]"""
import json, os, subprocess, sys, tempfile, time
from email.utils import formatdate
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
SHOTS = sys.argv[1] if len(sys.argv) > 1 else None
raw = lambda id: f"From: Dan <dan@people.dev>\r\nTo: me@test.dev\r\nSubject: {id}\r\nMessage-ID: <{id}@x>\r\nDate: {formatdate()}\r\nContent-Type: text/plain\r\n\r\nHello"
box = lambda use: {"special-use": use, "messages": []}
storage = {"INBOX": {"messages": [{"raw": raw("first"), "internaldate": formatdate()}]}, "": {"separator": "/", "folders": {"Sent": box("\\Sent"), "Trash": box("\\Trash"), "Archive": box("\\Archive"), "Drafts": box("\\Drafts")}}}
plugins = ["AUTH-PLAIN", "SASL-IR", "SPECIAL-USE", "MOVE", "UIDPLUS", "IDLE", "UNSELECT", "ID", "NAMESPACE", "LITERALPLUS"]
def server(**more):
    p = subprocess.Popen(["node", ROOT + "/crates/mail/tests/fixture/server.mjs", json.dumps({"plugins": plugins, "storage": storage, "smtp": "", **more})], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    return p, json.loads(p.stdout.readline())
srv, ports = server()
def ask(op, of=None, **k):
    p = of or srv
    p.stdin.write(json.dumps({"op": op, **k}) + "\n"); p.stdin.flush()
    r = json.loads(p.stdout.readline())
    if "error" in r: raise SystemExit(r["error"])
    return r["ok"]
gate = lambda what, mode: ask("gate", what=what, mode=mode)

# This file stands for the Mac's network connection.
net = os.path.join(tempfile.mkdtemp(), "network"); open(net, "w").close()
def start(ports, **env):
    return subprocess.Popen([ROOT + "/target/app/debug/ugot", "--test-server", str(ports["imap"]), str(ports["smtp"])], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            stderr=subprocess.DEVNULL, text=True, env={**os.environ, "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": "1320x840", "UGOT_TEST_NETWORK": net, **env})
saved = tempfile.mkdtemp()
app = start(ports, UGOT_TEST_SAVE=saved)
def do(line):
    app.stdin.write(line + "\n"); app.stdin.flush()
    while not (r := app.stdout.readline()).startswith('{"ok"'):
        if not r: raise SystemExit("the app ended")
    return json.loads(r)
def labels():
    """Everything the window offers to a screen reader."""
    do("frame 2")
    # The error names only the first twenty things, the buttons come in full.
    return do('click label:"no such thing"').get("error", "") + " " + ", ".join(e["label"] or "" for role in ("button", "label") for e in do(f"find role:{role}")["elements"] if e["visible"])
def shot(name):
    if SHOTS: do("frame 3"); do(f"screenshot {SHOTS}/{name}.png")
failed = 0
def check(what, f, wait=12):
    global failed
    end = time.time() + wait
    while not (ok := f()) and time.time() < end: time.sleep(0.2)
    failed += not ok
    print("ok  " if ok else "FAIL", what, flush=True)
    if not ok: print("     ", labels()[-700:])
says = lambda *words: lambda: all(w in labels() for w in words)
line = lambda text: says(f"Sync status: {text}")
def click(label): r = do(f'click label:"{label}"'); do("frame 2"); return r["ok"]

try:
    check("up to date at first", line("Up to date"))
    shot("fine")
    gate("imap", "down")
    check("a server that is gone is named", line("me@test.dev is not answering"))
    check("the banner comes when it lasts", says("may be missing", "Try now", "Details"))
    shot("down")
    gate("imap", "ok"); ask("append", path="INBOX", raw=raw("second")); click("Try now")
    check("it recovers", line("Up to date"))
    check("and the banner goes", lambda: "may be missing" not in labels())
    gate("imap", "hang")
    check("so is one that says nothing", line("me@test.dev is not answering"), 20)
    gate("imap", "ok")
    check("and that ends too", line("Up to date"), 20)
    gate("imap", "busy")
    check("a busy server asks to wait", line("me@test.dev asks to wait"), 20)
    gate("imap", "ok")
    check("until it does not", line("Up to date"), 20)

    os.remove(net); gate("", "down")
    check("a Mac without network is offline", line("Offline since"))
    check("and the banner says so", says("You are offline"))
    shot("offline")
    open(net, "w").close(); gate("", "ok")
    check("and online again", line("Up to date"), 20)

    gate("smtp", "down")
    do("key c"); do("frame 3"); do("type dan@people.dev"); do("key tab"); do("type Hello"); do("key cmd-enter")
    check("a message that cannot leave is not silent", line("me@test.dev cannot send"), 40)
    check("the list needs no banner for that", lambda: "may be missing" not in labels(), 0)
    check("nothing was sent", lambda: not ask("received"), 0)
    shot("unsent")
    gate("smtp", "ok")
    check("it goes out by itself later", lambda: len(ask("received")) == 1, 20)
    check("and all is well", line("Up to date"), 20)
    time.sleep(3)
    check("it was sent once", lambda: len(ask("received")) == 1, 0)
    # It leaves, but the server takes no copy for Sent.
    ask("refuse", command="APPEND", answer="NO [OVERQUOTA] Full")
    do("key c"); do("frame 3"); do("type ana@people.dev"); do("key tab"); do("type Lunch"); do("key cmd-enter")
    check("what is not in Sent is no secret", lambda: len(ask("received")) == 2 and click("Outbox"), 30)
    check("the outbox shows it with a way out", says("Try again", "Save as file…"))
    shot("unfiled")
    click("Save as file…")
    check("the file is the whole message", lambda: "ana@people.dev" in "".join(open(os.path.join(saved, f)).read() for f in os.listdir(saved) if f == "Lunch.eml"))
    ask("refuse"); click("Try again")
    check("then the copy is there, once", lambda: len(ask("raws", path="Sent")) == 2 and "Save as file…" not in labels(), 20)
    check("and it was not sent again", lambda: len(ask("received")) == 2, 0)
    do("key cmd-k"); do("type sync status"); do("frame 3"); do("key enter")
    check("the panel opens from the palette", says("Copy report", "Check all"))
    shot("panel")
finally:
    try: do("quit"); app.wait(6)
    except (OSError, SystemExit, subprocess.TimeoutExpired): app.kill()
    srv.stdin.close(); srv.wait(5)

def checks(lang, dark):
    """Six accounts are checked: all well, some not, offline, and one alone."""
    global app
    said = {} if lang == "en" else json.load(open(f"{ROOT}/crates/core/lang/{lang}.json"))
    # Without a country it is the Spanish of Spain.
    if lang == "es": said |= json.load(open(f"{ROOT}/crates/core/lang/es-ES.json"))
    def t(key, **k):
        s = said.get(key, key)
        s = s if isinstance(s, str) else s[1]
        for a, b in k.items(): s = s.replace("{%s}" % a, str(b))
        return s
    part = lambda key, **k: t(key, **k).split("{")[0]
    names = ["Studio", "Family", "Office", "Club", "Bridge"]
    extra = {"Office": {"pop": [raw("one")]}, "Club": {"jmap": [raw("two")], "me": "club@test.dev"}}
    # The server of Family tells nobody of new mail by itself.
    all = {n: server(**extra.get(n, {}), **({"plugins": [p for p in plugins if p != "IDLE"]} if n == "Family" else {})) for n in names}
    kind = {"Office": "pop", "Club": "jmap"}
    more = [{"name": n, "smtp": all[n][1]["smtp"], kind.get(n, "imap"): all[n][1][kind.get(n, "imap")], "bridge": n == "Bridge"} for n in names]
    first, ports = server()
    app = start(ports, UGOT_TEST_MORE=json.dumps(more), UGOT_TEST_LANG=lang, UGOT_TEST_THEME="dark" if dark else "light")
    of = lambda n: all[n][0]
    gate = lambda n, mode: ask("gate", of(n), what=kind.get(n, "imap"), mode=mode)
    look = "dark" if dark else "light"
    snap = lambda name: shot(f"check-{name}-{lang}-{look}")
    def palette(words): do("key cmd-k"); do("type " + words); do("frame 3"); do("key enter"); do("frame 3")
    says = lambda *words: lambda: (lambda l: [w for w in words if w not in l] == [])(labels())
    try:
        palette(t("Sync status"))
        check(f"{lang} {look}: six accounts", says(t("Check all"), t("Check {} now").replace("{}", "Studio")), 20)
        fine = part("All {n} accounts are up to date, checked at {time}", n=6)
        for n in names: gate(n, "slow")
        click(t("Check all"))
        check("the press shows at once", says(t("Checking {n} accounts for new mail and changes", n=6), t("Checking…")), 0)
        check("and cannot be repeated", lambda: t("Check all") not in labels(), 0)
        read = set()
        def watch():
            l = labels()
            read.update(w for w in ["Inbox", "Sent", "Archive"] if t("Checking {folder}…", folder=t(w)) in l)
            return read and part("Checking {n} accounts for new mail and changes, {done} done", n=6) in l
        check("it tells the folder and how many are done", watch)
        snap("running")
        ask("append", of("Family"), path="INBOX", raw=raw(f"news-{lang}"))
        check("in the end all are up to date", says(fine), 30)
        check("nothing is left turning", lambda: t("Checking…") not in labels(), 0)
        for n in names: gate(n, "ok")
        do("wait 1500")
        check("the summary stays", says(fine), 0)
        gate("Family", "slow"); click(t("Check all")); ask("append", of("Family"), path="INBOX", raw=raw(f"more-{lang}"))
        check("new mail is counted", says(t("Up to date, {n} new messages", n=1) if isinstance(said.get("Up to date, {n} new messages"), str) else (said.get("Up to date, {n} new messages") or ["Up to date, 1 new message"])[0].replace("{n}", "1"), fine), 30)
        snap("fine"); gate("Family", "ok")

        gate("Family", "hang"); ask("refuse", of("Studio"), command="AUTHENTICATE", answer="NO [AUTHENTICATIONFAILED] Invalid credentials")
        gate("Studio", "down"); gate("Studio", "ok"); gate("Bridge", "down"); ask("gate", of("Bridge"), what="smtp", mode="down")
        do("wait 1000"); began = time.time(); click(t("Check all")); seen = labels(); took = time.time() - began
        # The app gives up on a silent server after 1.5 s here, so a slow computer may look too late.
        if took < 1.4: check("one that hangs is still being checked", lambda: t("Checking…") in seen, 0)
        check("what failed is named", says(part("{fine} of {n} accounts are up to date, checked at {time}", fine=3, n=6), t("{name} could not be checked. Sign in again to get its mail.", name="Studio"),
              t("{name} could not be checked, because its server does not answer. Ugot keeps trying.", name="Family"), t("Proton Mail Bridge is not running. Start it on this computer, then check again."), t("Sign in to {}").replace("{}", "Studio")), 40)
        snap("trouble")
        if lang == "en" and not dark:
            click("Close"); do("wait 9000"); palette("Sync now")
            check("without the page a notice tells what came of it", says("3 of 6 accounts are up to date", "Details"), 40)
            shot("check-notice-en-light")
            click("Details")
            check("and leads to the page", says("Copy report"))
        ask("refuse", of("Studio")); gate("Family", "ok"); gate("Bridge", "ok"); ask("gate", of("Bridge"), what="smtp", mode="ok")
        click(t("Check {} now").replace("{}", "Studio"))
        check("one account alone", says(part("{name} is up to date, checked at {time}", name="Studio")), 20)
        snap("one")
        os.remove(net)
        for n in names: gate(n, "down")
        ask("gate", first, what="", mode="down")
        do("wait 1500"); click(t("Check all"))
        check("offline is said once", says(t("You are offline. Ugot checks again as soon as you are back."), part("None of the {n} accounts is up to date, checked at {time}", n=6)), 40)
        snap("offline")
        open(net, "w").close(); ask("gate", first, what="", mode="ok")
        for n in names: gate(n, "ok")
        check("and it is made good when all are back", says(fine), 40)
    finally:
        open(net, "w").close()
        try: do("quit"); app.wait(6)
        except (OSError, SystemExit, subprocess.TimeoutExpired): app.kill()
        for p in [first] + [p for p, _ in all.values()]: p.stdin.close(); p.wait(5)
for lang in sys.argv[2:] or ["en"]:
    for dark in [False, True] if SHOTS else [False]: checks(lang, dark)
sys.exit(1 if failed else 0)
