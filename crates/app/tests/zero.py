"""Leaving lists, newsletters and getting to zero, in the real window against a mail server on this Mac.
Build first: ./check.sh build --features driver.   Usage: zero.py [SCREENSHOT_DIR]"""
import json, os, shutil, subprocess, sys, tempfile, time
from email.utils import formatdate
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
FIX = os.path.join(ROOT, "crates/mail/tests/fixture")
SHOTS = sys.argv[1] if len(sys.argv) > 1 else None
OUT = tempfile.mkdtemp(prefix="ugot-zero-")
now = time.time()

def mail(id, frm, subject, hours, body="Hello", extra="Content-Type: text/plain; charset=utf-8"):
    d = formatdate(now - hours * 3600)
    return {"raw": f"From: {frm}\r\nTo: Jay <me@test.dev>\r\nSubject: {subject}\r\nMessage-ID: <{id}@x>\r\nDate: {d}\r\n{extra}\r\n\r\n{body}", "internaldate": d}
lists = lambda n: f"List-Unsubscribe: <mailto:leave-{n}@lists.dev?subject=unsubscribe>\r\nList-Id: <{n}.lists.dev>\r\nContent-Type: text/plain"
inbox = [mail("sho", "Shop <news@shop.dev>", "Big sale", 1, extra=lists("shop")), mail("wee", "Weekly <hi@weekly.dev>", "This week", 2, extra=lists("weekly")),
         mail("ana", "Ana <ana@people.dev>", "Lunch", 3), {**mail("old", "Bo <bo@people.dev>", "Last month", 800), "flags": ["\\Seen"]}]
box = lambda use, *m: {"special-use": use, "messages": list(m)}
storage = {"INBOX": {"messages": inbox}, "": {"separator": "/", "folders": {"Sent": box("\\Sent"), "Trash": box("\\Trash"), "Archive": box("\\Archive"), "Junk": box("\\Junk"), "Drafts": box("\\Drafts")}}}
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
    time.sleep(4); do("frame 3"); shot("start")
    # The way out of this one is a message: it is filled in and waits for the user.
    do("key g n", "frame 3"); shot("newsletters")
    do("type Weekly", "frame 3", "key enter", "frame 3"); shot("newsletter")
    do("key enter", "frame 4"); shot("message")
    check("nothing is sent by itself", lambda: ids("Sent") == [], 3)
    do("key escape", "frame 3", "key escape", "frame 3")
    everyone = ["ana", "old", "sho", "wee"]
    check("and nothing has moved", lambda: ids("INBOX") == everyone, 3)
    # Several at once: one question that names them, and no window thrown at the user.
    do("key tab", "frame 3", "key tab", "frame 3", "key cmd-a", "key cmd-u", "frame 4"); shot("several")
    do("key tab", "key enter", "frame 4", "wait 500", "frame 3"); shot("by-hand")
    do("click 556 470", "frame 4"); shot("show-them")
    do("key escape", "frame 3", "key escape", "frame 3", "key g i", "frame 3")
    check("asking to leave moves nothing", lambda: ids("INBOX") == everyone and ids("Sent") == [], 3)
    do("key shift-e", "frame 3"); shot("ages")
    do("type month", "frame 3", "key enter", "frame 4"); shot("question")
    check("it asks first", lambda: ids("Archive") == [], 2)
    do("key tab", "key enter", "frame 4")
    check("only the old mail is archived on the server", lambda: (ids("Archive"), ids("INBOX")) == (["old"], ["ana", "sho", "wee"]))
    do("key shift-e", "frame 3", "type Unread", "frame 3", "key enter", "frame 3", "type Everything", "frame 3", "key enter", "frame 4"); shot("everything")
    do("key tab", "key enter", "frame 4")
    check("everything is archived on the server", lambda: ids("INBOX") == [] and ids("Archive") == everyone); shot("zero")
    do("key z", "frame 3")
    check("undo brings the last sweep back", lambda: set(ids("INBOX")) >= {"ana", "sho", "wee"}); shot("undone")
finally:
    if app.poll() is None: app.kill()
    srv.stdin.close(); srv.wait(5); shutil.rmtree(OUT)
sys.exit(1 if failed else 0)
