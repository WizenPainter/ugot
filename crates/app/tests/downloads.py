"""Downloading what is attached, in the real window against a mail server on this computer: what the button tells, where the file goes, and what happens
when it goes wrong. Everything lands in a folder of this test. Build first: ./check.sh build --features driver.
Usage: downloads.py [SCREENSHOT_DIR]   Elsewhere than on a Mac: run.py downloads.py"""
import base64, json, os, shutil, subprocess, sys, tempfile, time
import fits
from email.utils import formatdate
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
FIX = os.path.join(ROOT, "crates/mail/tests/fixture")
SHOTS = sys.argv[1] if len(sys.argv) > 1 else None
OUT, now, failed, MAC = tempfile.mkdtemp(prefix="ugot-downloads-"), time.time(), 0, sys.platform == "darwin"

def mail(id, subject, hours, files):
    d = formatdate(now - hours * 3600)
    parts = "".join(f"--B\r\nContent-Type: application/octet-stream; name=\"{n}\"\r\nContent-Disposition: attachment; filename=\"{n}\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{base64.b64encode(what.encode()).decode()}\r\n" for n, what in files)
    return {"raw": f"From: Ana Lind <ana@people.dev>\r\nTo: Jay <me@test.dev>\r\nSubject: {subject}\r\nMessage-ID: <{id}@x>\r\nDate: {d}\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\nContent-Type: text/plain\r\n\r\nHello Jay, here is what we talked about.\r\n{parts}--B--\r\n", "internaldate": d}
five = [("plan.pdf", "the plan"), ("Minutes of the meeting in the town hall, second version.txt", "minutes"), ("garden.png", "picture"), ("costs.csv", "1;2;3"), ("letters.zip", "zipped")]
inbox = [mail("a", "Garden", 1, five), mail("b", "Kitchen", 2, [("plan.pdf", "another plan")]), mail("c", "Contract", 3, [("contract.pdf", "signed")]),
         mail("d", "Broken line", 4, [("report.txt", "report")]), mail("e", "Tools", 5, [("setup.command", "echo")]), mail("f", "Roof", 6, [("roof.txt", "tiles")]), mail("g", "Lunch", 7, [])]
box = lambda use: {"special-use": use, "messages": []}
storage = {"INBOX": {"messages": inbox}, "": {"separator": "/", "folders": {"Sent": box("\\Sent"), "Trash": box("\\Trash"), "Archive": box("\\Archive"), "Junk": box("\\Junk")}}}
srv = subprocess.Popen(["node", FIX + "/server.mjs", json.dumps({"plugins": ["AUTH-PLAIN", "SASL-IR", "SPECIAL-USE", "MOVE", "UIDPLUS", "IDLE", "UNSELECT", "ID", "NAMESPACE", "LITERALPLUS"], "storage": storage, "smtp": ""})], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
ports = json.loads(srv.stdout.readline())
def ask(op, **k):
    srv.stdin.write(json.dumps({"op": op, **k}) + "\n"); srv.stdin.flush()
    r = json.loads(srv.stdout.readline())
    if "error" in r: raise SystemExit(r["error"])
    return r["ok"]
class App:
    def __init__(self, size="1180x700", **env):
        self.p = subprocess.Popen([ROOT + "/target/app/debug/ugot", "--test-server", str(ports["imap"]), str(ports["smtp"])], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
                                  env={**os.environ, "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": size, "UGOT_TEST_SAVE": OUT, **env})
        time.sleep(4); self.do("frame 3")
    def do(self, *lines):
        for l in lines:
            self.p.stdin.write(l + "\n"); self.p.stdin.flush()
            while not (r := self.p.stdout.readline()).startswith('{"ok"'): assert r, "the app ended"
            r = json.loads(r); assert r["ok"], (l, r)
        return r
    def seen(self, label): return self.do(f'find label:"{label}"')["count"] > 0
    def shot(self, n):
        self.do("frame 3")
        if SHOTS: self.do(f"screenshot {SHOTS}/{n}.png")
    def open(self, subject): self.do("key /", "frame 2", "key cmd-a", "key backspace", "type " + subject, "frame 4", "wait 400", "key enter", "frame 4", "wait 300", "frame 3")
    def command(self, name): self.do("key cmd-k", "frame 2", "type " + name, "frame 4", "wait 200", "key enter", "frame 3")
    def stop(self):
        if self.p.poll() is None: self.p.kill(); self.p.wait()
def click(label, more=""):
    # Only the first rows are shown until one asks for more.
    e = a.do(f'find label:"{label}"')["elements"]
    if e and not e[0]["visible"]: a.do("click id:files-more", "frame 4")
    a.do(f'click label:"{label}"{more}')
def check(what, f, wait=8):
    global failed
    end = time.time() + wait
    while not (ok := f()) and time.time() < end: a.do("frame 2"); time.sleep(0.1)
    failed += not ok
    print("ok  " if ok else "FAIL", what, flush=True)
    if not ok and a.p.poll() is None: a.shot(f"failed-{failed}")
def has(name, what): p = os.path.join(OUT, name); return os.path.exists(p) and open(p, "rb").read() == what.encode()
files = lambda: sorted(os.listdir(OUT))
# How often a part of a message was asked for since the last time.
asked = lambda: sum("BODY.PEEK[" in l and "HEADER" not in l and "BODY.PEEK[]" not in l for l in ask("log"))
SLOW = "UID FETCH [0-9]+ .*BODY"
a = None
try:
    a = App(UGOT_TEST_THEME="light")
    check("the mail is there", lambda: a.do('find label:"Search mail"')["count"] > 0); time.sleep(1.5)
    a.open("garden")
    check("each file has a button of its own", lambda: all(a.seen("Download " + n) for n, _ in five))
    def whole():
        b = a.do("find id:files")["elements"][0]["bounds"]; low = b["y"] + b["height"]
        return [n for n, _ in five for f in [a.do(f'find label:"Attachment {n}"')["elements"][0]["bounds"]] if f["y"] < low - 1 and f["y"] + f["height"] > low + 1] == []
    check("no file is cut in the middle, and a button says that there are more", lambda: whole() and a.do("find id:files-more")["count"] == 1); a.shot("more")
    a.do("click id:files-more", "frame 4"); check("it shows them all", lambda: whole() and a.seen("Show less") and a.do('find label:"Attachment letters.zip"')["elements"][0]["visible"]); a.shot("more-open")
    a.do("click id:files-more", "frame 4"); check("and fewer again", lambda: not a.do('find label:"Attachment letters.zip"')["elements"][0]["visible"])
    a.do("move 5 5", "wait 200"); asked(); ask("pause", command=SLOW, ms=2500)
    click("Download plan.pdf"); at = time.time()
    check("at once it says that it is on its way", lambda: a.seen("Downloading plan.pdf") and time.time() - at < 1, 0); a.do("move 5 5", "wait 100"); a.shot("downloading")
    click("Downloading plan.pdf"); click("Downloading plan.pdf")
    check("then that it is there", lambda: a.seen("Downloaded plan.pdf") and has("plan.pdf", "the plan")); a.do("move 5 5"); a.shot("downloaded")
    check("a second click while it runs did nothing", lambda: files() == ["plan.pdf"] and asked() == 1, 0)
    if MAC: check("marked as downloaded", lambda: subprocess.run(["xattr", "-p", "com.apple.quarantine", OUT + "/plan.pdf"], capture_output=True).returncode == 0, 0)
    a.open("kitchen")
    check("the same name in another mail is another file", lambda: a.seen("Download plan.pdf") and not a.seen("Downloaded plan.pdf"))
    click("Download plan.pdf")
    check("and gets a free name", lambda: has("plan (2).pdf", "another plan") and has("plan.pdf", "the plan") and a.seen("Downloaded plan.pdf"))
    a.open("garden"); check("the first one still tells that it is there", lambda: a.seen("Downloaded plan.pdf"))
    os.remove(OUT + "/plan.pdf")
    check("once it is deleted, it is offered again", lambda: a.seen("Download plan.pdf") and not a.seen("Downloaded plan.pdf"))

    # What the pointer had fetched already is not fetched again, and still the click is seen.
    a.open("contract"); a.do("move 5 5", "wait 300"); a.shot("rest"); asked()
    a.do('move label:"Attachment contract.pdf"', "wait 700", "frame 3"); a.shot("hover-file"); a.do('move label:"Download contract.pdf"', "wait 300", "frame 3"); a.shot("hover-button")
    click("Download contract.pdf")
    check("a quick one is seen to be busy, too", lambda: a.seen("Downloading contract.pdf"), 0)
    check("and is there", lambda: a.seen("Downloaded contract.pdf") and has("contract.pdf", "signed"))
    check("without asking the server twice", lambda: asked() == 1, 0)
    with open(OUT + "/contract.pdf", "w") as f: f.write("mine")
    a.do('click label:"Downloaded contract.pdf" mods=alt', "frame 3")
    check("with Alt it goes to the chosen place, which was asked about", lambda: has("contract.pdf", "signed") and "contract (2).pdf" not in files())

    a.open("broken"); a.do("move 5 5"); ask("refuse", command=SLOW, answer="NO [UNAVAILABLE] Try later")
    click("Download report.txt")
    check("a failure is told on the file", lambda: a.seen("Try to download report.txt again"), 30); a.do('move label:"Try to download report.txt again"', "wait 900"); a.shot("failed")
    check("and leaves nothing behind", lambda: "report.txt" not in files(), 0)
    ask("refuse"); click("Try to download report.txt again")
    check("one more click tries again", lambda: a.seen("Downloaded report.txt") and has("report.txt", "report"), 20)

    # Whoever turns to something else does not stop it, and new mail does not either.
    a.open("roof"); a.do("move 5 5"); ask("pause", command=SLOW, ms=4000); click("Download roof.txt")
    ask("append", path="INBOX", raw=mail("n", "Just arrived", 0, [])["raw"]); a.do("wait 1200", "frame 3")
    check("new mail does not change what it tells", lambda: a.seen("Downloading roof.txt"), 0)
    a.open("lunch")
    check("elsewhere a message tells when it is there", lambda: a.seen("Downloaded roof.txt") and has("roof.txt", "tiles")); a.shot("elsewhere")
    a.open("roof"); check("and so does its button", lambda: a.seen("Downloaded roof.txt"))

    a.open("tools"); click("Download setup.command"); a.do("frame 4", "wait 300")
    check("a file that can be a program asks first", lambda: a.seen("Download anyway") and "setup.command" not in files(), 2); a.shot("risky")
    a.do("move 5 5"); a.shot("risky-2"); click("Download anyway"); check("and is only saved", lambda: has("setup.command", "echo") and a.seen("Downloaded setup.command"))

    # All of them: those that are there already stay as they are.
    a.open("garden"); click("Download costs.csv"); check("one of five", lambda: has("costs.csv", "1;2;3") and a.seen("Downloaded costs.csv"))
    a.do("move 5 5"); a.shot("all-rest"); ask("line", what="imap", slow=900)
    click("Download all")
    check("all: it counts", lambda: any(a.seen(f"{n} of 5") for n in (2, 3, 4, 5)), 3); a.do("move 5 5", "wait 60"); a.shot("all-busy")
    check("all: until each is there", lambda: a.do("find id:save-all")["elements"][0].get("label") == "Downloaded" and all(a.seen("Downloaded " + n) and has(n, w) for n, w in five), 60)
    ask("line", what="imap", slow=0); a.shot("all-done")
    check("and none twice", lambda: "costs (2).csv" not in files() and "plan (3).pdf" not in files(), 0)
    for n, _ in five: os.remove(os.path.join(OUT, n))
    check("deleted ones are offered again", lambda: a.seen("Download all"))
    a.command("save all attachments as")
    check("and can all go to a chosen folder", lambda: all(has(n, w) for n, w in five), 20)
    a.stop()

    # Between the smallest window and a wide one: a file has the row to itself, and what is about all of them is beneath.
    for n in files(): os.remove(os.path.join(OUT, n))
    a = App(size="980x600", UGOT_TEST_THEME="light"); time.sleep(1.5); a.open("garden"); a.do("move 5 5"); a.shot("medium")
    at = lambda q: a.do("find " + q)["elements"][0]["bounds"]
    check("in a window of 980 px a name has the row", lambda: at('label:"Attachment plan.pdf"')["width"] > 240 and at("id:save-all")["y"] > at("id:files-more")["y"])
    a.do("click id:save-all", "wait 100"); a.shot("medium-busy"); a.stop()

    # The same in dark, and that the longest words fit in the smallest window.
    for lang, theme in [("en", "dark")] + [(l, "light") for l in ("de", "es", "pt-BR", "fr", "it", "zh-Hans", "zh-Hant", "ja", "ko")]:
        for n in files(): os.remove(os.path.join(OUT, n))
        bad, dark = [], theme == "dark"
        a = App(size="1180x700" if dark else "760x600", UGOT_TEST_THEME=theme, UGOT_TEST_LANG=lang); time.sleep(1.5)
        def fit(n):
            a.do("move 5 5", "wait 250", "frame 3", f"screenshot {OUT}/fit.png")
            if SHOTS: shutil.copy(OUT + "/fit.png", f"{SHOTS}/{lang}-{theme}-{n}.png")
            if not dark: bad.extend(f"{n}: {w}" for w in fits.check(lambda q: [e for e in a.do("find " + q).get("elements", []) if q[:3] == "id:" or "side-column" in e["path"]], OUT + "/fit.png", 760, True))
            os.remove(OUT + "/fit.png")
        a.open("garden"); fit("rest")
        if dark:
            box = a.do('find label:"Attachment plan.pdf"')["elements"][0]["bounds"]; a.do(f"move {box['x'] + 20} {box['y'] + 10}", "wait 300", "frame 3"); a.shot("en-dark-hover-file")
            a.do('move label:"Download plan.pdf"', "wait 300", "frame 3"); a.shot("en-dark-hover-button")
        a.do("move 5 5"); ask("line", what="imap", slow=900); a.do("click id:save-all", "wait 500"); fit("busy")
        check(f"{lang}: all are downloaded", lambda: all(has(n, w) for n, w in five), 60)
        ask("line", what="imap", slow=0); a.do("wait 600"); fit("done")
        if dark:
            a.open("broken"); a.do("move 5 5"); ask("refuse", command=SLOW, answer="NO [UNAVAILABLE] Try later"); click("Download report.txt")
            check("dark: a failure", lambda: a.seen("Try to download report.txt again"), 30); a.shot("en-dark-failed"); ask("refuse")
        check(f"{lang}: everything fits {bad[:6]}", lambda: not bad, 0)
        a.stop()
finally:
    if a: a.stop()
    srv.kill(); shutil.rmtree(OUT, ignore_errors=True)
sys.exit(1 if failed else 0)
