"""The mail server refuses several changes at once. The window has to tell each of them for its full time, one after the other, a line with Undo first,
and many as one line that opens a list. The window has to be in front: time in which nobody can see it does not count.
Build first: ./check.sh build --features driver.   Usage: told.py [SCREENSHOT_DIR]"""
import json, os, subprocess, sys, tempfile, time
from email.utils import formatdate
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
SHOTS = sys.argv[1] if len(sys.argv) > 1 else None
raw = lambda id: f"From: {id} <{id}@people.dev>\r\nTo: me@test.dev\r\nSubject: {id}\r\nMessage-ID: <{id}@x>\r\nDate: {formatdate()}\r\nContent-Type: text/plain\r\n\r\nHello"
box = lambda use: {"special-use": use, "messages": []}
storage = {"INBOX": {"messages": [{"raw": raw(f"Letter{i}"), "internaldate": formatdate()} for i in range(9)]}, "": {"separator": "/", "folders": {"Sent": box("\\Sent"), "Trash": box("\\Trash"), "Archive": box("\\Archive"), "Drafts": box("\\Drafts")}}}
plugins = ["AUTH-PLAIN", "SASL-IR", "SPECIAL-USE", "MOVE", "UIDPLUS", "IDLE", "UNSELECT", "ID", "NAMESPACE", "LITERALPLUS"]
srv = subprocess.Popen(["node", ROOT + "/crates/mail/tests/fixture/server.mjs", json.dumps({"plugins": plugins, "storage": storage, "smtp": ""})], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
ports = json.loads(srv.stdout.readline())
def ask(op, **k):
    srv.stdin.write(json.dumps({"op": op, **k}) + "\n"); srv.stdin.flush()
    r = json.loads(srv.stdout.readline())
    if "error" in r: raise SystemExit(r["error"])
    return r["ok"]
app = subprocess.Popen([ROOT + "/target/app/debug/ugot", "--test-server", str(ports["imap"]), str(ports["smtp"])], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
                       env={**os.environ, "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": "1320x840", "UGOT_TEST_NO_BRIDGE": "1"})
def do(line):
    app.stdin.write(line + "\n"); app.stdin.flush()
    while not (r := app.stdout.readline()).startswith('{"ok"'):
        if not r: raise SystemExit("the app ended")
    return json.loads(r)
def toast():
    do("frame 2")
    e = do("find id:toast-text")["elements"]
    return (e[0]["label"] or "") if e else ""
def shot(name):
    if SHOTS: do(f"screenshot {SHOTS}/{name}.png")
failed = 0
def check(what, f, wait=12):
    global failed
    end = time.time() + wait
    while not (ok := f()) and time.time() < end: time.sleep(0.2)
    failed += not ok
    print("ok  " if ok else "FAIL", what, flush=True)
    if not ok: print("     ", repr(toast()), flush=True)
    return ok
refused = lambda: "did not accept" in toast()
inbox = lambda: len(ask("raws", path="INBOX"))

try:
    check("the mail is there", lambda: "Letter0" in json.dumps(do("find role:button")) + do('click label:"no such thing"').get("error", ""))
    ask("refuse", command="UID MOVE", answer="NO Not today")
    do("key e")
    check("first the line with Undo", lambda: "Archived" in toast(), 2)
    begun = time.time()
    check("then what was refused", refused, 20)
    check("Undo had its time", lambda: time.time() - begun > 6, 0)
    shot("refused")
    begun = time.time()
    check("it stays until it can be read, and then goes", lambda: not toast(), 25)
    check("not too soon", lambda: time.time() - begun > 9, 0)
    for _ in range(2): do("key e"); time.sleep(1.5)
    check("two are told", refused, 25)
    begun = time.time()
    check("until both were read", lambda: not toast(), 45)
    check("one after the other", lambda: time.time() - begun > 20, 0)
    for _ in range(5): do("key e"); time.sleep(1.5)
    check("many are one line", lambda: "5 notices about your mail" in toast(), 40)
    shot("many")
    do('click label:"Show"'); do("frame 3")
    check("that opens a list", lambda: len(do("find id:refused-4")["elements"]) == 1, 3)
    shot("list")
    do("key escape")
    check("after which there is nothing more to tell", lambda: not toast(), 3); time.sleep(4)
    check("nor later", lambda: not toast(), 0)
    check("nothing was moved on the server", lambda: inbox() == 9, 0)
finally:
    try: do("quit"); app.wait(6)
    except (OSError, SystemExit, subprocess.TimeoutExpired): app.kill()
    srv.stdin.close(); srv.wait(5)
print("FAILED:" if failed else "all fine", failed or "")
sys.exit(bool(failed))
