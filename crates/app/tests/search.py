"""The search in the real window: deleted mail, filters as chips and as text, the keyboard alone, actions on many, and the mail servers. Made-up mail on this computer.
Build first: ./check.sh build --features driver.   Usage: search.py [SCREENSHOT_DIR]   Elsewhere than on a Mac: run.py search.py
SEARCH_PART=use is only the search, SEARCH_PART=fits only the pictures in every language and size."""
import json, os, shutil, subprocess, sys, tempfile, time
import fits
from email.utils import formatdate
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
FIX = os.path.join(ROOT, "crates/mail/tests/fixture")
SHOTS = sys.argv[1] if len(sys.argv) > 1 else None
OUT = tempfile.mkdtemp(prefix="ugot-search-")
now, failed = time.time(), 0
PART, MAC = os.environ.get("SEARCH_PART"), sys.platform == "darwin"

def mail(id, frm, subject, days, body="Hello", kind="text/plain; charset=utf-8"):
    d = formatdate(now - days * 86400)
    return {"raw": f"From: {frm}\r\nTo: Jay <me@test.dev>\r\nSubject: {subject}\r\nMessage-ID: <{id}@x>\r\nDate: {d}\r\nContent-Type: {kind}\r\n\r\n{body}", "internaldate": d}
PDF = "--b\r\nContent-Type: text/plain\r\n\r\nThe ticket is attached.\r\n--b\r\nContent-Type: application/pdf; name=ticket.pdf\r\nContent-Disposition: attachment; filename=ticket.pdf\r\nContent-Transfer-Encoding: base64\r\n\r\nUERGREFUQQ==\r\n--b--"
class Server:
    def __init__(self, inbox, **boxes):
        box = lambda use, k: {**({"special-use": use} if use else {}), "messages": boxes.get(k, [])}
        folders = {"Sent": box("\\Sent", "sent"), "Trash": box("\\Trash", "trash"), "Archive": box("\\Archive", "archive"), "Junk": box("\\Junk", "junk"), "Drafts": box("\\Drafts", "drafts"), "Clients": box(None, "clients")}
        cfg = {"plugins": ["AUTH-PLAIN", "SASL-IR", "SPECIAL-USE", "MOVE", "UIDPLUS", "IDLE", "UNSELECT", "ID", "NAMESPACE", "LITERALPLUS"], "storage": {"INBOX": {"messages": inbox}, "": {"separator": "/", "folders": folders}}, "smtp": ""}
        self.p = subprocess.Popen(["node", FIX + "/server.mjs", json.dumps(cfg)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.ports = json.loads(self.p.stdout.readline())
    def ask(self, op, **k):
        self.p.stdin.write(json.dumps({"op": op, **k}) + "\n"); self.p.stdin.flush()
        r = json.loads(self.p.stdout.readline())
        if "error" in r: raise SystemExit(r["error"])
        return r["ok"]
    def ids(self, path): return sorted(m["id"].strip("<>").split("@")[0] for m in self.ask("list", path=path))
class App:
    def __init__(self, *args, size="1180x760", **env):
        # The way into the page of a mail, which only the Mac has: see src/real.rs.
        self.pipe, self.said = tempfile.mktemp(dir=OUT), open(OUT + "/said", "w+")
        if MAC: os.mkfifo(self.pipe); env["UGOT_REAL"] = self.pipe
        self.p = subprocess.Popen([ROOT + "/target/app/debug/ugot", *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.said, text=True, env={**os.environ, "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": size, "UGOT_TEST_SAVE": OUT, **env})
        time.sleep(4); self.do("frame 3"); self.real = MAC and open(self.pipe, "w", buffering=1)
    def do(self, *lines):
        for l in lines:
            self.p.stdin.write(l + "\n"); self.p.stdin.flush()
            while not (r := self.p.stdout.readline()).startswith('{"ok"'): assert r, "the app ended"
            r = json.loads(r); assert r["ok"], (l, r)
            time.sleep(0.12)
        return r
    def js(self, code):
        """What this gives in the page of the open mail."""
        self.said.seek(0, 2); at = self.said.tell()
        self.real.write("js " + code + "\n"); time.sleep(0.6); self.said.seek(at)
        return ([l[6:].strip() for l in self.said if l.startswith("real: ")] or [""])[-1]
    def click_in_page(self, css):
        """The page itself clicks, as a window that is not in front gets no mouse there, and this one does not take the focus from whoever works on this Mac."""
        assert self.js(f"(() => {{ document.querySelector('{css}').click(); return 'clicked' }})()") == "clicked"; self.do("wait 500", "frame 3")
    def high(self, label): return [e["bounds"]["height"] for e in self.do(f'find label:"{label}"')["elements"]]
    def seen(self, label): return self.do(f'find label:"{label}"')["count"] > 0
    def shot(self, n):
        self.do("frame 3")
        if SHOTS: self.do(f"screenshot {SHOTS}/{n}.png")
    def command(self, name): self.do("key cmd-k", "frame 2", "type " + name, "frame 4", "key enter", "frame 3")
    def search(self, text): self.do("key /", "frame 2", "key cmd-a", "key backspace", "type " + text, "frame 4")
    def leave(self): self.do("key /", "key escape", "key escape", "key escape", "frame 3")
    def stop(self):
        if self.p.poll() is None: self.p.kill(); self.p.wait()
        self.said.close()
def check(what, f, wait=8):
    global failed
    end = time.time() + wait
    while not (ok := f()) and time.time() < end: a.do("frame 2"); time.sleep(0.2)
    failed += not ok
    print("ok  " if ok else "FAIL", what, flush=True)
    if not ok and a.p.poll() is None: a.shot(f"failed-{failed}")

ANA, BO = "Ana Lind <ana@people.dev>", "Bo Berg <bo@people.dev>"
main = Server([mail("m1", ANA, "Invoice of March", 2, "The invoice for the garden"), mail("m2", BO, "Invoice of April", 3, "One more invoice"), mail("m3", BO, "Invoice of May", 4), mail("m4", "Win <win@prizes.dev>", "Invoice you never asked for", 0.1), mail("m5", ANA, "Lunch", 1)],
              trash=[mail("t1", ANA, "Ticket to Lisbon", 300, PDF, "multipart/mixed; boundary=b"), mail("t2", BO, "Ticket to Porto", 301)], junk=[mail("j1", "Win <win@prizes.dev>", "Ticket for free", 200, "<a href='https://bad.test'>Click</a>", "text/html")])
gone, slow = Server([mail("g1", BO, "Ticket office", 1)]), Server([mail("s1", BO, "Ticket machine", 1)])
servers = [main, gone, slow]
a = None
def use():
    global a
    more = [{"name": n, "imap": s.ports["imap"], "smtp": s.ports["smtp"]} for n, s in (("Studio", gone), ("Home", slow))]
    a = App("--test-server", str(main.ports["imap"]), str(main.ports["smtp"]), UGOT_TEST_MORE=json.dumps(more))
    check("the mail is there", lambda: a.seen("Lunch") or a.do('find label:"Search mail"')["count"] > 0)
    time.sleep(2)

    # Thrown away here, then looked for.
    a.search("march"); a.do("key enter", "frame 3", "key #", "frame 3"); a.leave()
    check("it is deleted on the server", lambda: "m1" in main.ids("Trash"))
    a.search("asked"); a.do("key enter", "frame 3", "key !", "frame 3"); a.leave()
    check("and the other one is in Spam", lambda: "m4" in main.ids("Junk"))
    a.search("invoice")
    check("deleted mail is found, under the mail", lambda: a.seen("In Trash (1)")); a.shot("found")
    check("Spam is only counted", lambda: a.seen("1 more in Spam") and not a.do('find label:"Invoice you never asked for"')["count"], 2)

    # All of them: only the mail.
    a.do("key enter", "frame 3", "key cmd-a", "frame 3")
    check("what is here is not listed again", lambda: a.seen("Nothing more on the mail servers"), 15)
    check("and one low line says so for all accounts", lambda: a.do('find label:"Nothing more on the mail servers"')["count"] == 1 and max(a.high("Nothing more on the mail servers") + a.high("In Trash (1)") + a.high("1 more in Spam")) <= 30, 1)
    a.shot("all")
    a.do("key e", "frame 4")
    check("archiving all leaves Trash and Spam alone", lambda: {"m2", "m3"} <= set(main.ids("Archive")) and "m1" in main.ids("Trash") and "m4" in main.ids("Junk"))
    a.do("key z", "frame 4")
    check("and undo brings them back", lambda: {"m2", "m3"} <= set(main.ids("INBOX")))
    a.leave()

    # Opened from Trash with the keys alone, and back to the inbox.
    a.search("in:trash march")
    check("what is typed becomes a chip", lambda: a.do("find id:chip")["count"] > 0 or a.seen("Remove In Trash"))
    a.do("key enter", "frame 4"); a.shot("trash-open")
    check("it says where it is", lambda: a.seen("Move to inbox"))
    a.do("key shift-i", "frame 4")
    check("it is in the inbox again", lambda: "m1" in main.ids("INBOX") and "m1" not in main.ids("Trash"))
    a.leave()

    # Chips and text, both ways, and Backspace.
    a.search("from:ana lunch ")
    check("from:ana is a chip", lambda: a.seen("Remove From ana"))
    a.do("key cmd-a", "key backspace", "key backspace", "frame 3")
    check("Backspace takes it away", lambda: not a.seen("Remove From ana"))
    a.do("key escape", "key escape", "frame 3")
    a.do("key cmd-shift-s", "frame 4"); a.shot("filters")
    a.do("type bo", "frame 4", 'click label:"Unread"', "frame 3")
    check("the filters are chips", lambda: a.seen("Remove From bo") and a.seen("Remove Unread")); a.shot("filters-set")
    a.do("click id:by-unread", "frame 3")
    check("once more leaves it out", lambda: a.seen("Remove Not: Unread"))
    a.do("click id:no-filters", "frame 3")
    check("and all can be cleared", lambda: not a.seen("Remove From bo"))
    a.do("click id:filters-done", "frame 3"); a.leave()
    a.do("key /", "type an", "frame 4"); a.shot("ideas")
    a.do("key down", "key enter", "frame 4")
    check("a suggestion is taken with the keys", lambda: a.seen("Remove From ana@people.dev")); a.leave()
    a.search("zebra"); check("nothing found says so", lambda: a.seen("Search with filters…")); a.shot("nothing"); a.leave()

    # The servers: one works, one is away, one never answers.
    gone.ask("gate", what="imap", mode="down"); slow.ask("gate", what="imap", mode="hang")
    main.ask("log")
    a.search("ticket")
    check("no letter asks a server", lambda: not any("SEARCH" in l and "ticket" in l.lower() for l in main.ask("log")), 1)
    check("but they can be asked", lambda: a.seen("Search on the mail servers"))
    a.do("key enter", "frame 4")
    check("what only the server has is found", lambda: a.do('find label:"3 more on the server of me@test.dev"')["count"] > 0)
    check("one is away", lambda: a.seen("No connection to Studio. The mail server is not answering"), 20)
    check("one is still searched", lambda: a.seen("Searching Home…"), 2); a.shot("servers")
    everything = lambda: [s for p in ("INBOX", "Trash", "Junk", "Archive") for s in main.ids(p)]
    before = [main.ids(p) for p in ("INBOX", "Trash", "Junk", "Archive")]
    a.do("key cmd-a", "frame 2", "key escape", "frame 2")
    check("selecting all has none of them", lambda: before == [main.ids(p) for p in ("INBOX", "Trash", "Junk", "Archive")], 1)
    for _ in range(4):
        if a.do("find id:far-reader")["count"]: break
        a.do("key j", "frame 3")
    check("the keys go on to them", lambda: a.do("find id:far-reader")["count"] > 0)
    a.do("wait 600", "frame 4"); a.shot("server-open")
    # Its page is the web view of any mail: a click on the sender opens the card, which copies nothing by itself.
    if MAC:
        a.click_in_page("a.av")
        check("a name in it opens the card of the person", lambda: a.seen("Copy address"), 3); a.shot("server-person")
        a.do("key escape", "frame 3")
    else: print("left out: a click in the page of the mail, which only the test on the Mac can do", flush=True)
    check("and Escape closes only that", lambda: not a.seen("Copy address") and a.do("find id:far-reader")["count"] > 0, 3)
    a.do("key e", "key #", "key r", "frame 3")
    check("archive, delete and answer do nothing there", lambda: before == [main.ids(p) for p in ("INBOX", "Trash", "Junk", "Archive")], 1)
    for _ in range(3):
        if a.do("find id:save-far-0")["count"]: break
        a.do("key j", "wait 600", "frame 3")
    a.do("click id:save-far-0", "frame 4")
    check("a file of it is saved", lambda: os.path.exists(OUT + "/ticket.pdf") and open(OUT + "/ticket.pdf", "rb").read() == b"PDFDATA")
    a.do("key shift-i", "frame 4", "wait 800", "frame 4")
    check("it goes to the inbox", lambda: len(main.ids("INBOX")) == len(before[0]) + 1)
    check("and is listed as mail, once", lambda: a.seen("2 more on the server of me@test.dev") and a.do('find label:"1 more conversation"')["count"] == 0); a.shot("server-moved")
    a.leave()
    # Trash has nothing that Ugot put there, but the server's has.
    a.do("key g b", "frame 4")
    check("an empty Trash says whose it is", lambda: a.do("find id:trash-on-servers")["count"] == 1); a.shot("trash-empty")
    a.command("empty trash"); a.do("frame 3")
    a.shot("trash-empty-said")
    a.do("click id:trash-on-servers", "wait 700", "frame 4")
    check("what other apps deleted is found on the server", lambda: a.seen("1 more on the server of me@test.dev")); a.shot("trash-server")
    a.leave()
    # A refused password is not tried again: the line leads to signing in.
    gone.ask("refuse", command="AUTHENTICATE", answer="NO [AUTHENTICATIONFAILED] Invalid credentials"); gone.ask("gate", what="imap", mode="ok")
    a.command("sync now"); a.do("wait 3000")
    def refused():
        a.search("ticket"); a.do("key enter", "wait 700", "frame 4")
        return a.do("find id:far-sign-1")["count"] > 0
    check("a refused account offers to sign in", refused, 40); a.shot("sign-in")
    a.do("click id:far-sign-1", "frame 4")
    check("and leads there", lambda: a.seen("Password")); a.do("key escape", "frame 3")
    a.stop()
try:
    if PART != "fits": use()
    if PART == "use": sys.exit(1 if failed else 0)
    for theme, size, lang in (("light", "760x600", "en"), ("dark", "1366x768", "en"), ("light", "1366x768", "de"), ("dark", "760x600", "ja")):
        n = f"{theme}-{size}-{lang}"
        a = App("--demo", size=size, UGOT_TEST_THEME=theme, UGOT_TEST_LANG=lang)
        a.do("key j", "key #", "frame 3"); a.search("the"); a.do("key enter", "frame 4"); a.do("wait 9000"); a.shot("list-" + n)
        a.do("key cmd-shift-s", "frame 4"); a.shot("filters-" + n)
        a.stop()
    # Everything fits, in every language and with large text: chips of all kinds, the filters, and that nothing is found.
    for lang in ("en", "es", "pt-BR", "fr", "de", "it", "zh-Hans", "zh-Hant", "ja", "ko"):
        bad = []
        for size, text in (("760x600", "100"), ("980x980", "150")):
            a = App("--demo", size=size, UGOT_TEST_THEME="light", UGOT_TEST_LANG=lang, UGOT_TEST_SIZE=text)
            def fit(n):
                a.do("move 5 5", "wait 250", "frame 3", f"screenshot {OUT}/fit.png")
                if SHOTS: shutil.copy(OUT + "/fit.png", f"{SHOTS}/fit-{lang}-{size}-{n}.png")
                bad.extend(f"{size} {n}: {w}" for w in fits.check(lambda q: [e for e in a.do("find " + q).get("elements", []) if q[:3] == "id:" or "list-column" in e["path"]], OUT + "/fit.png", int(size.split("x")[0]), True))
            a.search("from:ana -in:trash older:2w has:pdf larger:5M is:vip "); fit("chips")
            a.do("key cmd-shift-s", "frame 4"); fit("filters"); a.do("key escape", "frame 3"); a.leave()
            a.search("the"); a.do("key enter", "key cmd-a", "frame 4"); fit("list"); a.leave(); a.stop()
        check(f"everything fits in {lang} {bad[:6]}", lambda: not bad, 0)
finally:
    if a: a.stop()
    for s in servers: s.p.kill()
    shutil.rmtree(OUT, ignore_errors=True)
sys.exit(1 if failed else 0)
