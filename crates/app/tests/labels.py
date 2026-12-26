"""An account like that of Proton Mail Bridge in the window: folders and labels side by side, and what a label does to mail.
Build first: ./check.sh build --features driver.   Usage: labels.py [SCREENSHOT_DIR [LANGUAGE]]"""
import json, os, subprocess, sys, time
from email.utils import formatdate
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
SHOTS, LANG = (sys.argv[1:] + [None, None])[:2]
said = json.load(open(f"{ROOT}/crates/core/lang/{LANG}.json")) if LANG else {}
if LANG == "es": said |= json.load(open(f"{ROOT}/crates/core/lang/es-ES.json"))
t = lambda key: said.get(key, key)
raw = lambda id: f"From: Dan <dan@people.dev>\r\nTo: me@test.dev\r\nSubject: {id}\r\nMessage-ID: <{id}@x>\r\nDate: {formatdate()}\r\nContent-Type: text/plain\r\n\r\nHello"
box = lambda use, *mail: {"special-use": use, "messages": [{"raw": raw(m), "internaldate": formatdate()} for m in mail]}
none = lambda **inside: {"flags": ["\\Noselect"], "folders": inside}
storage = {"INBOX": box("", "lunch", "plan"), "": {"separator": "/", "folders": {"Sent": box("\\Sent"), "Trash": box("\\Trash"), "Archive": box("\\Archive"), "Spam": box("\\Junk"), "Drafts": box("\\Drafts"),
    "Scheduled": box("", "later"), "Recovered Messages": box("", "saved"), "Folders": none(Work={}, Family={}), "Labels": none(Blue={}, Urgent={})}}}
srv = subprocess.Popen(["node", ROOT + "/crates/mail/tests/fixture/server.mjs", json.dumps({"plugins": ["AUTH-PLAIN", "SPECIAL-USE", "MOVE", "UIDPLUS", "IDLE", "UNSELECT", "ID"], "storage": storage, "smtp": "", "bridge": True})], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
ports = json.loads(srv.stdout.readline())
def ask(op, **k):
    srv.stdin.write(json.dumps({"op": op, **k}) + "\n"); srv.stdin.flush()
    r = json.loads(srv.stdout.readline())
    if "error" in r: raise SystemExit(r["error"])
    return r["ok"]
app = subprocess.Popen([ROOT + "/target/app/debug/ugot", "--test-server", str(ports["imap"]), str(ports["smtp"])], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
                       env={**os.environ, "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": "1320x840", **({"UGOT_TEST_LANG": LANG} if LANG else {})})
def do(line):
    app.stdin.write(line + "\n"); app.stdin.flush()
    while not (r := app.stdout.readline()).startswith('{"ok"'):
        if not r: raise SystemExit("the app ended")
    return json.loads(r)
def labels():
    do("frame 2")
    return do('click label:"no such thing"').get("error", "") + " " + ", ".join(e["label"] or "" for role in ("button", "label", "option") for e in do(f"find role:{role}")["elements"] if e["visible"])
def shot(name):
    if SHOTS: do("frame 3"); do(f"screenshot {SHOTS}/{name}.png")
failed = 0
def check(what, f, wait=15):
    global failed
    end = time.time() + wait
    while not (ok := f()) and time.time() < end: time.sleep(0.2)
    failed += not ok
    print("ok  " if ok else "FAIL", what, flush=True)
    if not ok: print("     ", labels()[-900:])
ids = lambda path: sorted(m["id"] for m in ask("list", path=path))
try:
    check("the mail is there", lambda: t("Archive") in labels())
    time.sleep(2)
    do("frame 3"); do("click 167 390"); do("frame 3")  # what opens the account's folders
    shot("sidebar")
    do("key t"); do("frame 3"); shot("label")
    do("type Blue"); do("frame 3"); do("key enter")
    check("the label is on it at the server", lambda: len(ids("Labels/Blue")) == 1)
    check("and it is still in the inbox", lambda: len(ids("INBOX")) == 2, 0)
    shot("labelled")
    do("key v"); do("frame 3"); shot("move")
    do("type Work"); do("frame 3"); do("key enter")
    check("V moves it into a folder", lambda: len(ids("Folders/Work")) == 1 and len(ids("INBOX")) == 1)
    check("where it keeps the label", lambda: len(ids("Labels/Blue")) == 1, 0)
    do("click 90 521"); do("frame 3"); shot("one-label")
    do("click 90 445"); do("frame 3"); shot("recovered")
    do("click 90 445 right"); do("frame 4"); shot("recovered-menu"); do("key escape")
finally:
    try: do("quit"); app.wait(6)
    except (OSError, SystemExit, subprocess.TimeoutExpired): app.kill()
    srv.stdin.close(); srv.wait(5)
print("all well" if not failed else f"{failed} failed")
sys.exit(bool(failed))
