"""Send later with time zones, reminders, snippets, introductions and undo, in the real window against a mail server on this Mac.
Build first: ./check.sh build --features driver.   Usage: later.py [SCREENSHOT_DIR]
Its two halves need nothing of each other, so they run side by side, each with its own window and server."""
import json, os, re, shutil, subprocess, sys, tempfile, time
from datetime import datetime, timedelta, timezone
from email.utils import format_datetime
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
FIX = os.path.join(ROOT, "crates/mail/tests/fixture")
PART = os.environ.get("LATER_PART")
if not PART:
    halves = [subprocess.Popen([sys.executable, *sys.argv], env={**os.environ, "LATER_PART": p}) for p in ("time", "text")]
    sys.exit(max([abs(h.wait()) for h in halves]))
SHOTS = sys.argv[1] if len(sys.argv) > 1 else None
OUT = tempfile.mkdtemp(prefix="ugot-later-")

def mail(id, frm, subject, hours, zone=0, body="Hello", to="Jay <me@test.dev>", extra="", path=None):
    d = format_datetime(datetime.now(timezone(timedelta(hours=zone))) - timedelta(hours=hours))
    return {"raw": f"From: {frm}\r\nTo: {to}\r\nSubject: {subject}\r\nMessage-ID: <{id}@x>\r\nDate: {d}\r\n{extra}Content-Type: text/plain; charset=utf-8\r\n\r\n{body}", "internaldate": d}
# Far enough from the clock of this Mac, wherever it is.
here = datetime.now().astimezone().utcoffset().total_seconds() / 3600
far = 8 if here < 1 else -7
inbox = [mail("far", "Wei Tan <wei@far.dev>", "Quote", 2, far), mail("int", "Ana Ruiz <ana@people.dev>", "Intro: Jay and Bo", 3, 0, "Jay, meet Bo. Bo, meet Jay.", "Jay <me@test.dev>, Bo Lee <bo@people.dev>"), mail("kee", "Cy <cy@people.dev>", "Keep me", 6)]
box = lambda use, *m: {"special-use": use, "messages": list(m)}
storage = {"INBOX": {"messages": inbox}, "": {"separator": "/", "folders": {"Sent": box("\\Sent"), "Trash": box("\\Trash"), "Archive": box("\\Archive"), "Junk": box("\\Junk")}}}
plugins = ["AUTH-PLAIN", "SASL-IR", "SPECIAL-USE", "MOVE", "UIDPLUS", "IDLE", "UNSELECT", "ID", "NAMESPACE", "LITERALPLUS"]
srv = subprocess.Popen(["node", FIX + "/server.mjs", json.dumps({"plugins": plugins, "storage": storage, "smtp": ""})], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
ports = json.loads(srv.stdout.readline())
def ask(op, **k):
    srv.stdin.write(json.dumps({"op": op, **k}) + "\n"); srv.stdin.flush()
    r = json.loads(srv.stdout.readline())
    if "error" in r: raise SystemExit(r["error"])
    return r["ok"]
received = lambda: ask("received")

app = subprocess.Popen([ROOT + "/target/app/debug/ugot", "--test-server", str(ports["imap"]), str(ports["smtp"])], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
                       env={**os.environ, "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": "1320x840", "UGOT_TEST_SAVE": OUT})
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
def write(to, subject, body): do("key c", "frame 3", "type " + to, "key enter", 'click label:"Subject"', "type " + subject, 'click label:"Message"', "type " + body, "frame 2")

try:
    time.sleep(4); do("frame 3"); shot("start")
    if PART == "time":
        # The clock of someone far away, beside the recipient.
        write("wei@far.dev", "Offer", "Here it is"); shot("their-time")
        check("one step to nine o'clock there", lambda: seen("Send at 9:00 their time"))
        do("key cmd-shift-l", "frame 4"); shot("send-later")
        do("type fri 9am CST", "frame 4"); shot("several-zones")
        do("key cmd-a", "type fri 9am narnia", "frame 4", "key enter", "frame 3"); shot("no-guess")
        check("nothing is planned for a place nobody knows", lambda: seen("Send at 9:00 their time") and not received(), 1)
        do("key cmd-a", "type tomorrow morning singapore time", "frame 4"); shot("singapore")
        do("key enter", "frame 4"); shot("planned")
        # Below Drafts in the sidebar, whose places have no labels for the driver.
        do("click 60 227", "frame 4"); shot("outbox")
        check("it waits in the outbox", lambda: seen("Change time") and not received())
        do('click label:"Change time"', "frame 4", "type in 2 hours", "frame 3", "key enter", "frame 4"); shot("changed")
        do("key z", "frame 4"); shot("change-undone")
        do('click label:"Edit"', "frame 4")
        # Undo right after sending.
        do("key cmd-enter", "frame 4", "key z", "frame 4"); shot("undone")
        check("z brings a sent message back", lambda: seen("Message") and not received(), 2)
        # A reminder with the message, then it is sent.
        do("key cmd-shift-h", "frame 4"); shot("remind")
        do("key enter", "frame 4"); shot("reminder-set")
        do("key cmd-enter")
        check("sent, once", lambda: len(received()) == 1, 20)
        check("it is waiting for a reply", lambda: do("key g r", "frame 2") and seen("Take off")); shot("waiting")
        id = received()[0]["raw"].split("Message-ID: ")[1].split("\r\n")[0]
        refs = f"In-Reply-To: {id}\r\nReferences: {id}\r\n"
        ask("append", path="INBOX", raw=mail("away", "Wei Tan <wei@far.dev>", "Automatic reply: Offer", 0, far, "Away", extra=refs + "Auto-Submitted: auto-replied\r\n")["raw"])
        time.sleep(3)
        check("an out-of-office note is no reply", lambda: seen("Take off"), 1)
        ask("append", path="INBOX", raw="From: MAILER-DAEMON <d@test.dev>\r\nTo: me@test.dev\r\nSubject: Undelivered\r\nMessage-ID: <bnc@x>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/report; boundary=R\r\n\r\n--R\r\nContent-Type: text/plain\r\n\r\nNo such user\r\n--R\r\nContent-Type: message/delivery-status\r\n\r\nReporting-MTA: dns; x\r\n\r\nAction: failed\r\n\r\n--R\r\nContent-Type: message/rfc822\r\n\r\nMessage-ID: " + id + "\r\n\r\nx\r\n--R--\r\n")
        do("key g i", "key g g")
        check("a bounce brings it back", lambda: seen("Follow up"), 15); shot("bounced")
        do('click label:"Follow up"', "frame 4"); shot("follow-up")
        check("follow up only opens a message", lambda: seen("Message") and len(received()) == 1, 2)
        do("key escape", "frame 3", "resize 980 560", "frame 3"); shot("bounced-small"); do("resize 1320 840")
        do('click label:"Done"', "frame 4")
        check("done", lambda: not seen("Follow up"))
    else:
        # Snippets.
        command("settings snippets"); do('click label:"New snippet"', "frame 3", "type hi", 'click label:"Text"', "type Hi {first_name}, about {topic}. {cursor}", "frame 2"); shot("snippet-form")
        do('click label:"Save"', "frame 3"); shot("snippets")
        do("key escape", "frame 3"); write("wei@far.dev", "Snip", ";h"); shot("snippet-offer")
        do("key tab", "frame 3"); shot("snippet-in")
        do("key cmd-enter", "frame 3"); shot("snippet-asks")
        check("a hole is asked about first", lambda: seen("Send anyway") and not received(), 2)
        do("key escape", "frame 3")
        # The introduction.
        do("key g i", 'click label:"Search mail"', "type intro", "key enter", "frame 3", "key enter", "frame 4"); shot("intro")
        command("reply to an introduction"); shot("intro-reply")
        do("type Thanks both", "frame 2"); shot("intro-typed")
        do("key cmd-enter")
        check("the introducer is only copied blind", lambda: len(received()) == 1 and sorted(received()[0]["to"]) == ["ana@people.dev", "bo@people.dev"] and "ana@people.dev" not in received()[0]["raw"].split("\r\n\r\n")[0], 20)
        check("typing replaces the suggestion", lambda: received()[0]["text"].startswith("Thanks both") and "nice to meet" not in received()[0]["text"], 0)
        # The person card.
        do("key escape", "key g i", 'click label:"Search mail"', "type quote", "key enter", "frame 3", "key enter", "frame 3", "key p", "frame 3"); shot("card")
        do('click label:"Set city"', "frame 2", "type sao paulo", "frame 3"); shot("card-city"); do("key enter", "frame 3"); shot("card-set")
        check("a city set by hand wins", lambda: seen("Change") and seen("Clear"), 2)
        do("resize 980 560", "frame 3"); shot("card-small")
finally:
    try: do("quit")
    except Exception: pass
    for p in (app, srv):
        try: p.wait(3)
        except Exception: p.kill()
    shutil.rmtree(OUT, ignore_errors=True)
print(PART, "failed:", failed); sys.exit(failed > 0)
