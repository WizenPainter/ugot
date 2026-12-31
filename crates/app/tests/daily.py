"""Spam, blocking, attachments, originals, PDF, finding and emptying Trash, in the real window against a mail server on this Mac.
Build first: ./check.sh build --features driver.   Usage: daily.py [SCREENSHOT_DIR]"""
import json, os, shutil, subprocess, sys, tempfile, time
from email.utils import formatdate
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
FIX = os.path.join(ROOT, "crates/mail/tests/fixture")
SHOTS = sys.argv[1] if len(sys.argv) > 1 else None
OUT = tempfile.mkdtemp(prefix="ugot-daily-")
now = time.time()

def mail(id, frm, subject, hours, body="Hello", extra="Content-Type: text/plain; charset=utf-8"):
    d = formatdate(now - hours * 3600)
    return {"raw": f"From: {frm}\r\nTo: Jay <me@test.dev>\r\nSubject: {subject}\r\nMessage-ID: <{id}@x>\r\nDate: {d}\r\n{extra}\r\n\r\n{body}", "internaldate": d}
part = lambda name, b64: f"--B\r\nContent-Type: application/octet-stream; name=\"{name}\"\r\nContent-Disposition: attachment; filename=\"{name}\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{b64}\r\n"
files = "--B\r\nContent-Type: text/html\r\n\r\n<h1>The invoice</h1><p>See the inv\u00f3ice, please.</p><p>INVOICE again</p>\r\n".encode().decode("latin1") + part("invoice.txt", "UERGREFUQQ==") + part("invoice.txt", "T1RIRVI=") + part("photo.jpg.command", "cm0gLXJm") + "--B--\r\n"
inbox = [mail("bad", "Prize <prize@spam.dev>", "You won", 1), mail("mut", "Loud <loud@people.dev>", "Endless thread", 2),
         mail("inv", "Cy <cy@people.dev>", "Your invoice", 3, files, "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=B"),
         mail("pst", "Pest <pest@people.dev>", "Buy this", 4), mail("bin", "Dan <dan@people.dev>", "Delete me", 5), mail("kee", "Bo <bo@people.dev>", "Keep me", 6)]
box = lambda use, *m: {"special-use": use, "messages": list(m)}
storage = {"INBOX": {"messages": inbox}, "": {"separator": "/", "folders": {"Sent": box("\\Sent"), "Trash": box("\\Trash"), "Archive": box("\\Archive"), "Junk": box("\\Junk", mail("jnk", "Ana <ana@people.dev>", "Real after all", 2))}}}
plugins = ["AUTH-PLAIN", "SASL-IR", "SPECIAL-USE", "MOVE", "UIDPLUS", "IDLE", "UNSELECT", "ID", "NAMESPACE", "LITERALPLUS"]

srv = subprocess.Popen(["node", FIX + "/server.mjs", json.dumps({"plugins": plugins, "storage": storage, "smtp": ""})], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
ports = json.loads(srv.stdout.readline())
def ask(op, **k):
    srv.stdin.write(json.dumps({"op": op, **k}) + "\n"); srv.stdin.flush()
    r = json.loads(srv.stdout.readline())
    if "error" in r: raise SystemExit(r["error"])
    return r["ok"]
ids = lambda path: sorted(m["id"].strip("<>").split("@")[0] for m in ask("list", path=path))

app = subprocess.Popen([ROOT + "/target/app/debug/ugot", "--test-server", str(ports["imap"]), str(ports["smtp"])], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
                       env={**os.environ, "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": "980x560", "UGOT_TEST_SAVE": OUT})
def do(*lines):
    for l in lines:
        app.stdin.write(l + "\n"); app.stdin.flush()
        while not (r := app.stdout.readline()).startswith('{"ok"'): assert r, "the app ended"
        r = json.loads(r); assert r["ok"], (l, r)
        time.sleep(0.15)
    return r
def shot(n):
    do("frame 3")
    if SHOTS: do(f"screenshot {SHOTS}/{n}.png")
failed = 0
def check(what, f, wait=10):
    global failed
    end = time.time() + wait
    while not (ok := f()) and time.time() < end: do("frame 2"); time.sleep(0.2)
    failed += not ok
    print("ok  " if ok else "FAIL", what, flush=True)
def command(name): do("key cmd-k", "frame 2", "type " + name, "frame 4", "key enter", "frame 3")
seen = lambda label: do(f'find label:"{label}"')["count"] > 0
saved = lambda name: os.path.join(OUT, name)
size = lambda name: os.path.getsize(saved(name)) if os.path.exists(saved(name)) else 0

try:
    time.sleep(4); do("frame 3", "key g j"); shot("spam")
    do("key !")
    check("not spam goes back to the inbox", lambda: "jnk" in ids("INBOX") and not ids("Junk"))
    do("key g i", "key g g"); shot("inbox"); do("key !")
    check("a report reaches the junk folder", lambda: ids("Junk") == ["bad"])
    # Ana's message came back between the two others.
    command("next unread"); do("key g g")
    do("key j"); command("mute conv")
    check("muting archives", lambda: len(ids("Archive")) == 1)
    quiet = ids("Archive")[0]
    ask("append", path="INBOX", raw=mail("re1", "Loud <loud@people.dev>", "Re: thread", 0, extra=f"In-Reply-To: <{quiet}@x>\r\nReferences: <{quiet}@x>")["raw"])
    check("and so do replies to it", lambda: "re1" in ids("Archive"))
    do('click label:"Search mail"', "type invoice", "key enter", "frame 3", "key enter"); shot("files")
    check("the files are shown", lambda: seen("Attachment photo.jpg.command"))
    do("scroll 700 440 0 -90", "frame 3")
    do('click label:"Attachment photo.jpg.command" right', "frame 4"); shot("file-menu"); do("key escape")
    do('click label:"Attachment photo.jpg.command"', "frame 3"); shot("risky")
    looking = lambda: subprocess.run(["pgrep", "-P", str(app.pid), "qlmanage"], capture_output=True).returncode == 0
    do("key escape", "key cmd-y")
    check("Quick Look opens", looking)
    do("key cmd-y")
    check("and closes with the same key", lambda: not looking())
    do("key space")
    check("and Space opens it again", looking); do("key escape")
    check("until Escape", lambda: not looking())
    command("download all att"); do("frame 4", "wait 300"); shot("download-ask")
    check("one of them can be a program, so it asks", lambda: seen("Download anyway") and not size("invoice.txt"), 2); do('click label:"Download anyway"')
    check("all are saved, none over another", lambda: size("invoice.txt") == 7 and size("invoice (2).txt") == 5 and size("photo.jpg.command") == 6)
    check("marked as downloaded", lambda: subprocess.run(["xattr", "-p", "com.apple.quarantine", saved("photo.jpg.command")], capture_output=True).returncode == 0, 0)
    shot("saved")
    command("save as pdf")
    check("a PDF with pages", lambda: size("Your invoice.pdf") > 2000 and open(saved("Your invoice.pdf"), "rb").read(5) == b"%PDF-", 20)
    if SHOTS: shutil.copy(saved("Your invoice.pdf"), SHOTS)
    command("save original")
    check("the original", lambda: size("Your invoice.eml") > 500 and b"Message-ID: <inv@x>" in open(saved("Your invoice.eml"), "rb").read())
    do("key cmd-alt-u"); time.sleep(1.5); shot("source"); do("key escape")
    do("key cmd-f", "type invoice"); time.sleep(0.6); shot("find")
    do("key enter"); time.sleep(0.4); shot("find-next"); do("key cmd-g", "key cmd-g"); time.sleep(0.4); shot("find-last"); do("key escape")
    do("key escape", "key g i")
    command("empty trash"); do("frame 3")
    check("nothing to empty yet", lambda: not ids("Trash"), 0)
    do('click label:"Search mail"', "type buy", "key enter", "frame 3", "key enter"); command("block sender"); shot("block"); do("key enter")
    ask("append", path="INBOX", raw=mail("ps2", "Pest <pest@people.dev>", "Buy more", 0)["raw"])
    check("a blocked sender goes to the bin", lambda: ids("Trash") == ["ps2"])
    do("key escape", "key g i", 'click label:"Search mail"', "type delete me", "key enter", "frame 3", "key enter", "key #", "key escape")
    check("the bin fills", lambda: ids("Trash") == ["bin", "ps2"])
    do("key g b"); shot("trash"); command("empty trash"); shot("ask")
    check("only a question so far", lambda: len(ids("Trash")) == 2, 0)
    do('click label:"Delete forever"')
    check("the bin is empty on the server too", lambda: not ids("Trash")); shot("emptied")
    check("and nothing else is gone", lambda: {"kee", "inv", "pst", "jnk"} <= set(ids("INBOX") + ids("Archive")), 0)
    command("settings mail"); shot("settings"); do("scroll 800 400 0 -700", "frame 3"); shot("settings-2")
    do("quit"); app.wait(5)
finally:
    if app.poll() is None: app.kill()
    srv.stdin.close(); srv.wait(5); shutil.rmtree(OUT)
sys.exit(1 if failed else 0)
