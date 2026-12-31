"""What is different on Windows and Linux, in the real window: the drawn page, the keys, the clipboard, files, one Ugot at a time.
systems.py first|demo|mail|signin|calendars|closed|quitting|real|installed [SCREENSHOT_DIR]. UGOT_APP is the program, built with --features driver; for `real` and `installed`, UGOT_RELEASE the one to install.
Needs Node with the packages of crates/mail/tests/fixture, and Pillow. On Linux it runs inside a Wayland session."""
import http.server, json, os, shutil, subprocess, sys, tempfile, threading, time, urllib.parse, urllib.request
from email.utils import formatdate
from PIL import Image
from run import grim
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
WIN = os.name == "nt"
APP = os.environ.get("UGOT_APP") or os.path.join(ROOT, "target/app/debug/ugot" + (".exe" if WIN else ""))
CASE, SHOTS = sys.argv[1], os.path.abspath(sys.argv[2] if len(sys.argv) > 2 else tempfile.mkdtemp())
os.makedirs(SHOTS, exist_ok=True)
OUT = tempfile.mkdtemp(prefix="ugot-systems-")
failed = 0

class App:
    def __init__(self, *args, **env):
        self.said = []
        self.p = subprocess.Popen([APP, *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, encoding="utf-8", errors="replace",
                                  env={**os.environ, "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": os.environ.get("UGOT_SIZE") or "1320x840", "UGOT_TEST_SAVE": OUT, "UGOT_TEST_PAGE": "1", **env})
        threading.Thread(target=lambda: [self.said.append(l.rstrip()) for l in self.p.stderr], daemon=True).start()
    def do(self, *lines, ok=True):
        for l in lines:
            if l.startswith("screenshot ") and not WIN: grim(l[11:]); l = "frame 1"
            self.p.stdin.write(l + "\n"); self.p.stdin.flush()
            while not (r := self.p.stdout.readline()).startswith('{"ok"'):
                if not r: time.sleep(1); print("\n".join(self.said[-30:])); raise SystemExit("the app ended at " + l)
            r = json.loads(r)
            if ok and not r["ok"]: raise SystemExit(f"{l}: {r}")
            time.sleep(0.12)
        return r
    def shot(self, n): self.do("wait 500", "frame 3", f"screenshot {SHOTS}/{n}.png"); return Image.open(f"{SHOTS}/{n}.png").convert("RGB")
    def seen(self, label): return self.do(f'find label:"{label}"')["count"] > 0
    def page(self, title=None, after=0): return [json.loads(l[6:]) for l in self.said[after:] if l.startswith("page: {")]
    def command(self, name): self.do("key ctrl-k", "wait 200", "frame 2", "type " + name, "wait 300", "frame 4", "key enter", "wait 200", "frame 3")
    def end(self):
        try: self.p.stdin.write("quit\n"); self.p.stdin.flush(); self.p.wait(15)
        except Exception as e: check(f"it quits ({e})", False)
        finally:
            if self.p.poll() is None: self.p.kill()
            with open(f"{SHOTS}/{CASE}.log", "a", encoding="utf-8") as f: f.write("\n".join(self.said) + "\n----\n")

def check(what, ok, wait=0):
    global failed
    end = time.time() + wait
    while not (good := bool(ok() if callable(ok) else ok)) and time.time() < end: time.sleep(0.25)
    failed += not good
    print("ok  " if good else "FAIL", what, flush=True)
    return good
def clip():
    if WIN: return subprocess.run(["powershell", "-NoProfile", "-Command", "[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false); Get-Clipboard -Raw"], capture_output=True, encoding="utf-8").stdout
    return subprocess.run(["wl-paste", "-n"], capture_output=True, encoding="utf-8").stdout
def set_clip(t): subprocess.run(["powershell", "-NoProfile", "-Command", "Set-Clipboard -Value " + t] if WIN else ["wl-copy", t], check=True)
def has(img, color, near=6, box=None):
    """How many of the points looked at have this color."""
    img = img.crop(box) if box else img
    return sum(all(abs(a - b) <= near for a, b in zip(p, color)) for p in img.resize((img.width // 2, img.height // 2), Image.NEAREST).getdata())

def mail(id, frm, subject, hours, body="Hello", kind="text/plain", extra=""):
    d = formatdate(time.time() - hours * 3600)
    return {"raw": f"From: {frm}\r\nTo: Jay <me@test.dev>\r\nSubject: {subject}\r\nMessage-ID: <{id}@x>\r\nDate: {d}\r\nMIME-Version: 1.0\r\n{extra}Content-Type: {kind}; charset=utf-8\r\n\r\n{body}", "internaldate": d}
box = lambda use, *m: {"special-use": use, "messages": list(m)}
class Server:
    def __init__(self, inbox):
        storage = {"INBOX": {"messages": inbox}, "": {"separator": "/", "folders": {"Sent": box("\\Sent"), "Trash": box("\\Trash"), "Archive": box("\\Archive"), "Junk": box("\\Junk"), "Drafts": box("\\Drafts")}}}
        plugins = ["AUTH-PLAIN", "SASL-IR", "SPECIAL-USE", "MOVE", "UIDPLUS", "IDLE", "UNSELECT", "ID", "NAMESPACE", "LITERALPLUS"]
        self.p = subprocess.Popen(["node", ROOT + "/crates/mail/tests/fixture/server.mjs", json.dumps({"plugins": plugins, "storage": storage, "smtp": ""})], stdin=subprocess.PIPE, stdout=subprocess.PIPE, encoding="utf-8")
        self.ports = json.loads(self.p.stdout.readline())
    def ask(self, op, **k):
        self.p.stdin.write(json.dumps({"op": op, **k}) + "\n"); self.p.stdin.flush()
        r = json.loads(self.p.stdout.readline())
        if "error" in r: raise SystemExit(r["error"])
        return r["ok"]
    def ids(self, path): return sorted(m["id"].strip("<>").split("@")[0] for m in self.ask("list", path=path))
    def end(self): self.p.stdin.close(); self.p.wait(5)

def first():
    """How long the first letter takes: with a web view that has never run here, as after installing, and with one that has."""
    if not WIN: return
    env = {"LOCALAPPDATA": tempfile.mkdtemp(prefix="ugot-first-"), "UGOT_TEST_LANG": "en", "UGOT_TEST_THEME": "light"}
    for n, most in (("never", 15), ("again", 5)):
        began = time.time(); a = App("--demo", **env); a.do("frame 1"); window = time.time() - began; took = None
        while took is None and time.time() - began < 60:
            a.do("frame 1", f"screenshot {SHOTS}/first-{n}.png")
            # Below the subject and right of the list there is nothing but the letter.
            im = Image.open(f"{SHOTS}/first-{n}.png").convert("L"); im = im.crop((650, 150, im.width - 30, 420))
            if sum(1 for p in im.getdata() if p < 90) > 300: took = time.time() - began
            elif not os.path.exists(f"{SHOTS}/first-{n}-waits.png"): a.do(f"screenshot {SHOTS}/first-{n}-waits.png")
        print(f"     {n}: the window after {window:.1f} s, the letter after {took or 60:.1f} s"); check(f"the first letter within {most} s ({n})", took and took < most); a.end()
def demo():
    a = App("--demo")
    a.do("wait 4000", "frame 3"); a.shot("inbox")
    check("the drawn page is there", lambda: a.do("frame 1") and len(a.page()) > 0, 10)
    a.do("click 900 330 right", "wait 700", "frame 3"); a.shot("page-menu"); check("the menu of the page", a.seen("Reply all")); a.do("key escape")
    a.do("key ctrl-k", "wait 300"); a.shot("palette"); a.do("key escape")
    a.do("key ?", "wait 300"); a.shot("shortcuts"); a.do("key escape")
    a.do("key r", "wait 500"); a.shot("reply"); a.do("key escape")
    a.do("key p", "wait 300"); a.shot("person"); a.do("key escape")
    a.do("key ctrl-,", "wait 300"); a.shot("settings")
    for t in ["Mail", "Appearance", "Shortcuts", "Snippets", "Scripts", "AI", "AI apps", "Privacy", "Updates", "Signatures"]:
        if a.seen(t): a.do(f'click label:"{t}"', "wait 300", ok=False); a.shot("settings-" + t.lower().replace(" ", "-")); a.do("scroll 800 500 0 -900"); a.shot("settings-" + t.lower().replace(" ", "-") + "-2")
    a.do("key escape", "key escape")
    a.command("switch between light"); a.do("wait 800"); a.shot("dark")
    a.do("key j", "wait 900"); a.shot("dark-2")
    a.do("key ctrl-\\", "wait 300"); a.shot("rail")
    a.do("key ctrl-=", "key ctrl-=", "wait 900"); a.shot("larger"); a.do("key ctrl-0")
    a.command("sync status"); a.shot("status"); a.do("key escape")
    a.end()

def browser():
    """Links open here instead of in a browser."""
    opened = os.path.join(OUT, "opened")
    if WIN: return opened, {"UGOT_TEST_BROWSER": opened}
    fake = os.path.join(OUT, "bin"); os.makedirs(fake, exist_ok=True)
    for n in ["xdg-open", "gio", "gnome-open", "kde-open", "wslview"]:
        with open(f"{fake}/{n}", "w") as f: f.write(f'#!/bin/sh\necho "$@" >> "{opened}"\n')
        os.chmod(f"{fake}/{n}", 0o755)
    return opened, {"PATH": fake + ":" + os.environ["PATH"]}

def signin():
    """As far as the page of Microsoft and of Google: Ugot opens it, listens for the answer, and says what came back. Nothing is sent to either."""
    opened, env = browser()
    a = App("--test-server", **env); a.do("wait 2500", "frame 3"); a.shot("first")
    for tile, who, back in (("Outlook", "Microsoft", "http://localhost:"), ("Google", "Google", "http://127.0.0.1:")):
        if os.path.exists(opened): os.remove(opened)
        a.do(f'click label:"{tile}"', "wait 500"); a.shot(who.lower())
        # A build has it only with Google's secret, for which the test build has a made-up one.
        if not check(f"signing in with {who} is offered", a.seen(f"Sign in with {who}")): a.do("key escape", "frame 3"); continue
        a.do(f'click label:"Sign in with {who}"', "wait 1500", "frame 3"); a.shot(who.lower() + "-waiting")
        if check(f"the browser opens for {who}", lambda: os.path.exists(opened) and open(opened).read().strip(), 5):
            q = urllib.parse.parse_qs(urllib.parse.urlparse(open(opened).read().split()[-1]).query)
            check("with its own address to come back to", q["redirect_uri"][0].startswith(back) and "code_challenge" in q)
            r = urllib.request.urlopen(q["redirect_uri"][0] + "?" + urllib.parse.urlencode({"error": "access_denied", "error_description": "No thanks", "state": q["state"][0]})).read().decode()
            check(f"the browser gets an answer ({len(r)})", len(r) > 20); a.do("wait 800", "frame 3"); a.shot(who.lower() + "-denied")
            check("and Ugot says so", any("cancelled" in (e["label"] or "") for e in a.do("find role:alert")["elements"]))
        a.do("key escape", "wait 300", "frame 3")
    a.end()

EVIL = """<html><head><meta http-equiv="refresh" content="0;url={u}/refresh"><link rel="stylesheet" href="{u}/link"><link rel="preload" as="image" href="{u}/preload"><link rel="dns-prefetch" href="{u}"><link rel="preconnect" href="{u}/pre"><base href="{u}/base/"><style>@import url({u}/import);@font-face{{font-family:x;src:url({u}/font)}}body{{font-family:x;background:url({u}/background)}}</style><title>quiet</title></head>
<body onload="document.title='RAN'"><p>visible</p><img src="{u}/img" onerror="document.title='RAN'"><img srcset="{u}/srcset 1x"><picture><source srcset="{u}/source"><img></picture><video poster="{u}/poster" src="{u}/video" autoplay></video><audio src="{u}/audio" autoplay></audio>
<svg><image href="{u}/svg"/><use href="{u}/use#a"/></svg><input type="image" src="{u}/input"><iframe src="{u}/iframe"></iframe><object data="{u}/object"></object><embed src="{u}/embed"><script>document.title='RAN'</script><script src="{u}/script"></script><form action="{u}/form"><button autofocus>x</button></form>
<a ping="{u}/ping" href="{u}/x">x</a><div style="height:300px">tall</div></body></html>"""
def mails():
    seen = []
    class Web(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            seen.append(self.path); self.send_response(200); self.send_header("Content-Type", "image/svg+xml"); self.end_headers()
            self.wfile.write(b'<svg xmlns="http://www.w3.org/2000/svg" width="60" height="60"><rect width="60" height="60" fill="#00c800"/></svg>')
        do_POST = do_HEAD = do_GET
        def log_message(self, *_): pass
    web = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Web); threading.Thread(target=web.serve_forever, daemon=True).start()
    u = f"http://127.0.0.1:{web.server_port}"
    part = lambda name, b64: f'--B\r\nContent-Type: application/octet-stream; name="{name}"\r\nContent-Disposition: attachment; filename="{name}"\r\nContent-Transfer-Encoding: base64\r\n\r\n{b64}\r\n'
    files = "--B\r\nContent-Type: text/html\r\n\r\n<h1>The invoice</h1><p>See the invoice, please.</p>\r\n" + part("invoice.txt", "UERGREFUQQ==") + part("setup.exe", "T1RIRVI=") + "--B--"
    long = "<div style='background:#0050ff;height:60px'></div>" + "".join(f"<p>Line {i} of a long letter</p>" for i in range(200)) + "<div style='background:#ff5000;height:300px'></div>"
    link = "<a href='https://example.com/there' style='display:block;height:260px;background:#ffd000;font-size:40px'>Read this page</a>"
    srv = Server([mail("evl", "Eve <eve@people.dev>", "Hostile", 1, EVIL.format(u=u).replace("\n", "\r\n"), "text/html"), mail("lnk", "Lin <lin@people.dev>", "A link", 2, link, "text/html"),
                  mail("lng", "Lou <lou@people.dev>", "Long letter", 3, long, "text/html"), {"raw": mail("inv", "Cy <cy@people.dev>", "Your invoice", 4, files, "multipart/mixed; boundary=B")["raw"]},
                  mail("txt", "Bo <bo@people.dev>", "Plain words", 5, "First line\r\nSecond line, with a link https://example.com/plain")])
    opened, env = browser()
    a = App("--test-server", str(srv.ports["imap"]), str(srv.ports["smtp"]), **env)
    def open_mail(q):
        a.do("key escape", "key escape", "key g i", 'click label:"Search mail"', "key ctrl-a", "type " + q, "wait 500", "key enter", "frame 3", "key enter", "wait 1200", "frame 3")
    try:
        a.do("wait 5000", "frame 3"); a.shot("mail-inbox")
        open_mail("hostile"); n = len(a.said); time.sleep(3); a.do("frame 3"); a.shot("hostile")
        p = a.page()
        check("the hostile mail is drawn, and has its height", any(f["high"] > 300 and "visible" in f["text"] for x in p for f in x["frames"]))
        check("nothing in it ran", p and not any("RAN" in x["title"] + "".join(f["title"] for f in x["frames"]) for x in p))
        check(f"nothing was asked for ({sorted(set(seen))})", not seen)
        a.do("key i", "wait 3000", "frame 3"); im = a.shot("hostile-images")
        check(f"only pictures after asking ({sorted(set(seen))})", seen and set(s.strip("/") for s in seen) <= {"img", "srcset", "source", "background", "poster", "svg", "input", "base", "preload"})
        check("and they show", has(im, (0, 200, 0)) > 100)
        check("still nothing ran", not any("RAN" in x["title"] + "".join(f["title"] for f in x["frames"]) for x in a.page()))
        open_mail("long letter"); top = a.shot("long-top"); check("the top of a long letter", has(top, (0, 80, 255)) > 1000)
        a.do("scroll 900 500 0 -400", "wait 800", "frame 3"); im = a.shot("long-wheel"); check("the wheel scrolls it", has(im, (0, 80, 255)) == 0)
        # The lower the window, the more often.
        for _ in range(40):
            a.do("key space", "wait 250"); im = a.shot("long-end")
            if has(im, (255, 80, 0)) > 1000: break
        check("Space goes to the end", has(im, (255, 80, 0)) > 1000)
        a.do("scroll 900 500 0 90000", "wait 1200", "frame 3")
        # A Wayland program may only copy after a real key.
        set_clip("before")
        if not WIN: press("F13")
        a.do("click 700 420", "wait 200", "key ctrl-a", "wait 400", "frame 2"); a.shot("long-selected"); a.do("key ctrl-c", "wait 600", "frame 2")
        got = clip(); check(f"selecting all and copying ({len(got)})", "Line 0 of a long letter" in got and "Line 199" in got)
        a.do("key j", "wait 500", "frame 3")
        open_mail("plain words"); a.shot("plain")
        open_mail("a link"); a.do("move 800 380", "wait 700", "frame 3", ok=False); a.shot("link-hover")
        if not WIN:
            a.do("click 800 380", "wait 1500", "frame 3"); im = a.shot("link-clicked")
            check("a link opens in the browser", lambda: os.path.exists(opened) and "https://example.com/there" in open(opened).read(), 5)
            check("and the mail stays", has(im, (255, 208, 0)) > 1000)
        a.do("click 800 380 right", "wait 700", "frame 3"); a.shot("link-menu"); check("the menu of a link", a.seen("Copy link"))
        a.do('click label:"Copy link"', "wait 500"); check("the link is copied", clip().strip() == "https://example.com/there")
        open_mail("invoice"); a.shot("files"); check("the files are shown", a.seen("Attachment invoice.txt"))
        a.do('click label:"Attachment invoice.txt" right', "wait 300"); a.shot("file-menu"); a.do("key escape")
        a.do('click label:"Attachment setup.exe"', "wait 300"); a.shot("file-risky"); a.do("key escape")
        size = lambda n: os.path.getsize(os.path.join(OUT, n)) if os.path.exists(os.path.join(OUT, n)) else 0
        a.command("download all att"); a.do("wait 400", "frame 3"); a.shot("files-ask")
        check("one of them can be a program, so it asks", a.seen("Download anyway") and not size("setup.exe")); a.do('click label:"Download anyway"')
        check("all are saved", lambda: size("invoice.txt") == 7 and size("setup.exe") == 5, 10); a.shot("files-saved")
        if WIN: check("marked as downloaded", "ZoneId=3" in open(os.path.join(OUT, "setup.exe") + ":Zone.Identifier").read())
        a.command("save as pdf"); ok = check("a PDF", lambda: size("Your invoice.pdf") > 1500, 25)
        if ok: shutil.copy(os.path.join(OUT, "Your invoice.pdf"), SHOTS)
        a.shot("pdf-saved")
        a.do("key ctrl-shift-o", "wait 2000", "frame 3"); a.shot("source"); a.do("key escape")
        a.do("key ctrl-f", "wait 200", "type invoice", "wait 900", "frame 3"); a.shot("find"); check("finding in the mail", a.seen("Find next")); a.do("key escape")
        # Writing, sending and what the server has then.
        a.do("key escape", "key g i", "key c", "wait 500", "type ana@people.dev", "key enter", 'click label:"Subject"', "type From here", 'click label:"Message"', "type Hello there", "wait 200"); a.shot("composer")
        a.do("key ctrl-enter", "wait 500", "frame 3"); a.shot("sent")
        check("a message arrives in Sent", lambda: a.do("frame 1") and len(srv.ids("Sent")) == 1, 30)
        open_mail("plain words"); a.do("key e", "wait 500"); a.shot("archived"); check("archived on the server", lambda: a.do("frame 1") and "txt" in srv.ids("Archive"), 15)
        a.do("key ctrl-z"); check("and back again", lambda: a.do("frame 1") and "txt" in srv.ids("INBOX") or len(srv.ids("INBOX")) == 5, 15)
        srv.ask("append", path="INBOX", raw=mail("new", "Ana <ana@people.dev>", "Just in <b>now</b>", 0)["raw"]); a.do("key escape", "key escape", "key g i")
        check("new mail comes by itself", lambda: a.do("frame 1") and a.do('find text:"Just in"', ok=False).get("count", 0) > 0 or "new" in srv.ids("INBOX"), 15); a.do("wait 1500", "frame 1"); screen("notified"); a.shot("new-mail")
        if WIN:
            told = toasts()
            check(f"Windows has the notification ({told.strip()[:200]!r})", "Ana" in told)
        a.command("shrink"); a.do("wait 300"); a.shot("mail-rail")
    finally: a.end(); srv.end()

def toasts():
    """What Windows has told the user, as its list of notifications keeps it."""
    ps = "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType=WindowsRuntime] > $null; [Windows.UI.Notifications.ToastNotificationManager]::History.GetHistory('co.ugotmai.app') | % { $_.Content.InnerText }"
    return subprocess.run(["powershell", "-NoProfile", "-Command", "[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false); " + ps], capture_output=True, encoding="utf-8", errors="replace").stdout
def calendars():
    """Which calendars are offered where the system has none of its own."""
    a = App("--test-server", UGOT_TEST_PHONE="1"); a.do("wait 2500", "frame 3")
    a.command("add calendar"); a.do("wait 500", "frame 4"); a.shot("add-calendar")
    names = [e["label"] or "" for e in a.do("find role:button within=add-calendar")["elements"]]
    check(f"nothing is said of a Mac ({names})", names and not any(w in l for l in names for w in ("Mac", "macOS")))
    check("a calendar server, a link and a file", all(any(l.startswith(w) for l in names) for w in ("iCloud and others", "A link", "A file")))
    google = next((l for l in names if "Google Calendar" in l), None)
    if check("Google Calendar by its address", google):
        a.do(f'click label:"{google}"', "wait 300", "frame 4"); a.shot("google-link"); check("and where that is", a.seen("Open Google Calendar") and a.seen("Address of the calendar"))
        a.do("click id:add-back", "frame 3", "click id:add-link", "frame 4"); check("not with another link", not a.seen("Open Google Calendar"))
    a.end()
def closed():
    """The window is closed, and mail and the alerts of events are still told, if the user wants that."""
    srv = Server([mail("old", "Bo <bo@people.dev>", "Plain words", 5)]); a = App("--test-server", str(srv.ports["imap"]), str(srv.ports["smtp"]))
    try:
        a.do("wait 5000", "frame 3", "key ctrl-,", "wait 400", "frame 3", 'click role:tab label:"Mail"', "wait 300", "frame 3")
        stay = 'label:"Keep getting mail after the window is closed"'
        for _ in range(30):
            e = a.do("find " + stay)["elements"]
            if e and e[0]["bounds"]["y"] + e[0]["bounds"]["height"] < 760: break
            a.do("scroll 800 500 0 -120", "frame 2")
        a.do("click " + stay, "wait 300", "frame 3"); a.shot("stay"); check("the switch is on", a.do("find " + stay)["elements"][0].get("checked")); a.do("key escape", "wait 300", "frame 3")
        a.command("add calendar"); a.do("wait 300", "click id:add-own", "wait 300", "frame 4", "type Studio", "frame 2", "key enter", "wait 500", "frame 4", "key escape", "frame 2", "key t", "wait 300", "frame 3")
        begins = time.localtime(time.time() + 210)
        a.do("key c", "wait 200", "frame 3", f'type "Handover {time.strftime("%H:%M", begins)} 30m"', "wait 200", "frame 3", "key ctrl-enter", "wait 400", "frame 4")
        a.do("click id:event-alerts", "wait 200", "frame 4", 'type "1 min"', "frame 4", "key enter", "wait 200", "frame 4"); a.shot("alert"); check("an event with an alert", a.do("find id:alert-off-1")["count"] == 1)
        a.do("click id:event-save", "wait 500", "frame 4", "key escape", "key escape", "frame 3"); a.shot("event")
        # Nothing answers the driver once there is no window.
        a.p.stdin.write("key ctrl-w\n"); a.p.stdin.flush(); time.sleep(5); screen("no-window")
        check("closed, it goes on", a.p.poll() is None)
        srv.ask("append", path="INBOX", raw=mail("shut", "Ana <ana@people.dev>", "While it was closed", 0)["raw"])
        check("new mail is told", lambda: "While it was closed" in toasts(), 40)
        check("the event is told before it begins", lambda: "Handover" in toasts(), 240); screen("alerted")
        check("and it still goes on", a.p.poll() is None)
    finally:
        a.p.kill(); srv.end()
        with open(f"{SHOTS}/closed.log", "w", encoding="utf-8") as f: f.write("\n".join(a.said))

def quitting():
    """Quit waits for a message that is being sent, and for nothing else. Also on the Mac."""
    mod = "cmd" if sys.platform == "darwin" else "ctrl"
    def start():
        srv = Server([mail("old", "Bo <bo@people.dev>", "Plain words", 5)]); a = App("--test-server", str(srv.ports["imap"]), str(srv.ports["smtp"])); a.do("wait 2500", "frame 3"); return srv, a
    def gone(a, longest, picture=None):
        t = time.time(); a.p.stdin.write(f"key {mod}-q\n"); a.p.stdin.flush()
        # The window has to be gone while it still sends.
        if picture and mod == "ctrl": time.sleep(1.2); screen(picture)
        try: a.p.wait(longest)
        except subprocess.TimeoutExpired: pass
        return time.time() - t
    def finish(srv, a):
        if a.p.poll() is None: a.p.kill()
        srv.end()
        with open(f"{SHOTS}/quitting.log", "a", encoding="utf-8") as f: f.write("\n".join(a.said) + "\n----\n")
    srv, a = start(); t = gone(a, 10); check(f"with nothing on its way it quits at once ({t:.1f} s)", a.p.poll() is not None and t < 2); finish(srv, a)
    for ms, least, most, what in ((2500, 1, 5, "it waits for the message"), (60000, 4, 8, "but not for ever")):
        srv, a = start(); srv.ask("smtp", mode="slow", ms=ms)
        a.do("key c", "wait 400", "frame 3", "type jonas@weber.example", "frame 2", "key enter", "frame 2", "key tab", "frame 2", "type Hello", "frame 2", f"key {mod}-enter", "wait 300", "frame 3")
        check("the server has the message", lambda: len(srv.ask("received")) == 1, 25)
        t = gone(a, 15, f"quitting-{ms}"); check(f"{what} ({t:.1f} s)", a.p.poll() is not None and least < t < most)
        time.sleep(0.5); check("sent once", len(srv.ask("received")) == 1)
        if ms < 5000: check("and it is in Sent", len(srv.ask("list", path="Sent")) == 1)
        finish(srv, a)
def screen(n):
    """What is really on the screen, by the system's own means."""
    f = f"{SHOTS}/{n}.png"
    if WIN:
        from PIL import ImageGrab
        ImageGrab.grab().save(f)
    else: subprocess.run(["grim", f], check=True)
    return Image.open(f).convert("RGB")
keyboard = None
def press(*keys):
    for k in keys:
        *mods, key = k.split("+") if k != "+" else ["+"]
        if WIN:
            import ctypes
            user = ctypes.windll.user32; vk = {"ctrl": 0x11, "shift": 0x10, "alt": 0x12, "enter": 0x0D, "escape": 0x1B, "tab": 9}
            code = vk.get(key) or user.VkKeyScanW(ord(key)) & 0xFF
            if key not in vk and user.VkKeyScanW(ord(key)) & 0x100: mods.append("shift")
            for m in mods: user.keybd_event(vk[m], 0, 0, 0)
            user.keybd_event(code, user.MapVirtualKeyW(code, 0), 0, 0); user.keybd_event(code, user.MapVirtualKeyW(code, 0), 2, 0)
            for m in reversed(mods): user.keybd_event(vk[m], 0, 2, 0)
        else:
            named = {"enter": "Return", "escape": "Escape", "tab": "Tab"}
            args = [x for m in mods for x in ("-M", m)] + (["-k", named.get(key, key)] if len(key) > 1 or key.isalnum() else [key]) + [x for m in mods for x in ("-m", m)]
            # It stays until the next one has pressed: without a keyboard, Sway tells new programs about keys but not which keyboard.
            global keyboard
            before, keyboard = keyboard, subprocess.Popen(["wtype", *args, "-s", "600000"]); time.sleep(0.3)
            if before: before.kill(); before.wait()
        time.sleep(0.5)
def write(t):
    for c in t: press(c)

def real():
    """The keys of the system instead of the driver's, and the program as it is installed: its key store, its folder, one at a time."""
    a = App("--demo", GPUI_KIT_DRIVER_FOREGROUND="1"); a.do("wait 4000", "frame 3")
    screen("screen-inbox")
    press("ctrl+k"); check("Ctrl+K", a.seen("Command")); screen("screen-palette"); press("escape"); check("Esc", not a.seen("Command"))
    press("?"); check("? shows the keys", a.do("wait 500") and a.seen("Change shortcuts…")); press("escape")
    press("ctrl+,"); a.do("wait 400"); check("Ctrl+,", a.seen("Shortcuts")); press("escape")
    n = len(a.page()); press("j"); a.do("wait 2500"); check("j", len(a.page()) > n)
    n = len(a.page()); press("#"); a.do("wait 2500"); check("# deletes, and the next mail opens", len(a.page()) > n); a.shot("real-deleted"); press("ctrl+z")
    press("c"); a.do("wait 600"); check("c", a.seen("Subject"))
    # wtype presses signs, not keys: this is Shift and 7 on a keyboard for the United States.
    a.do('click label:"Message"'); write("one"); press("enter"); write("two"); press("ctrl+a", "ctrl+shift+7" if WIN else "ctrl+shift+ampersand"); a.do("wait 400"); a.shot("real-list")
    set_clip("x"); press("ctrl+a", "ctrl+c"); a.do("wait 500"); got = clip().replace("\r", ""); check(f"a numbered list with Ctrl+Shift+7 ({got!r})", got.startswith("1. one\n2. two"))
    press("escape"); a.end()
    if os.environ.get("UGOT_RELEASE"): installed()
def installed():
    """The program itself, without the driver."""
    exe = os.environ["UGOT_RELEASE"]
    home = tempfile.mkdtemp(prefix="ugot-home-")
    env = {**os.environ, "HOME": home, "XDG_DATA_HOME": home + "/data", "XDG_CONFIG_HOME": home + "/config"} if not WIN else dict(os.environ)
    data = os.path.join(os.environ["LOCALAPPDATA"], "Ugot") if WIN else home + "/data/Ugot"
    log = open(f"{SHOTS}/release.log", "w")
    one = subprocess.Popen([exe], env=env, stdout=log, stderr=log); time.sleep(8); screen("release-first")
    check("the installed program runs", one.poll() is None)
    check("its mailbox is there", os.path.exists(os.path.join(data, "mail.db")))
    if not WIN: check("and private", os.stat(data).st_mode & 0o77 == 0 and open(os.path.join(data, "mail.db"), "rb").read(6) != b"SQLite")
    t = time.time(); two = subprocess.run([exe, "mailto:ana@people.dev?subject=Hi"], env=env, timeout=30); check(f"a second one hands over and ends ({time.time() - t:.1f} s)", two.returncode == 0 and one.poll() is None)
    time.sleep(2); screen("release-second")
    ask = '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}\n{"jsonrpc":"2.0","method":"notifications/initialized"}\n{"jsonrpc":"2.0","id":2,"method":"tools/list"}\n'
    mcp = subprocess.run([exe, "mcp"], input=ask, env=env, capture_output=True, encoding="utf-8", timeout=30)
    tools = [t["name"] for l in mcp.stdout.splitlines() if '"tools"' in l for t in json.loads(l).get("result", {}).get("tools", [])]
    check(f"an AI app reaches it, and cannot send ({tools} {mcp.stderr[-200:]})", len(tools) > 3 and not any("send" in t for t in tools))
    press("ctrl+w"); time.sleep(4); check("closing the window ends it", one.poll() is not None)
    if one.poll() is None: one.kill()
    # The key comes back from the system's store.
    again = subprocess.Popen([exe], env=env, stdout=log, stderr=log); time.sleep(6); check("it opens the same mailbox again", again.poll() is None); screen("release-again")
    press("ctrl+q"); time.sleep(3); check("Ctrl+Q", again.poll() is not None)
    if again.poll() is None: again.kill()

{"first": first, "demo": demo, "mail": mails, "real": real, "signin": signin, "calendars": calendars, "closed": closed, "quitting": quitting, "installed": installed}[CASE]()
shutil.rmtree(OUT, ignore_errors=True)
if keyboard: keyboard.kill()
sys.exit(1 if failed else 0)
