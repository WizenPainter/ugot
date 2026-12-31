"""The App Store version in Apple's sandbox, against a mail server on this Mac.
Build first: ./make_store.sh trial.   Usage: store.py [SCREENSHOT_DIR] [--front]   (--front takes the focus to test Quick Look)"""
import json, os, shutil, signal, subprocess, sys, time
from email.utils import formatdate
SHOTS = next((a for a in sys.argv[1:] if a != "--front"), None)
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
APP = ROOT + "/target/store/Trial/Ugot.app"
# The folder macOS gives the trial. The test never touches the one of the real app.
HOME = os.path.expanduser("~/Library/Containers/co.ugotmai.app.trial/Data")
OUTSIDE = os.path.join(ROOT, "target/store/outside"); shutil.rmtree(OUTSIDE, ignore_errors=True); os.makedirs(OUTSIDE)
b64 = "SGVsbG8gZnJvbSB0aGUgc2FuZGJveA=="
raw = ("From: Cy <cy@people.dev>\r\nTo: Jay <me@test.dev>\r\nSubject: Your invoice\r\nMessage-ID: <inv@x>\r\nDate: " + formatdate(time.time() - 3600) +
       "\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\nContent-Type: text/html\r\n\r\n<h1>The invoice</h1><p>Please see the file.</p>\r\n"
       "--B\r\nContent-Type: text/plain; name=\"invoice.txt\"\r\nContent-Disposition: attachment; filename=\"invoice.txt\"\r\nContent-Transfer-Encoding: base64\r\n\r\n" + b64 + "\r\n--B--\r\n")
box = lambda use: {"special-use": use, "messages": []}
storage = {"INBOX": {"messages": [{"raw": raw}]}, "": {"separator": "/", "folders": {"Sent": box("\\Sent"), "Trash": box("\\Trash"), "Archive": box("\\Archive"), "Junk": box("\\Junk")}}}
plugins = ["AUTH-PLAIN", "SASL-IR", "SPECIAL-USE", "MOVE", "UIDPLUS", "IDLE", "UNSELECT", "ID", "NAMESPACE", "LITERALPLUS"]
srv = subprocess.Popen(["node", ROOT + "/crates/mail/tests/fixture/server.mjs", json.dumps({"plugins": plugins, "storage": storage, "smtp": ""})], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
ports = json.loads(srv.stdout.readline())
def idle(): return int(subprocess.run("ioreg -c IOHIDSystem | awk '/HIDIdleTime/{print $NF; exit}'", shell=True, capture_output=True, text=True).stdout or 0) / 1e9
# Quick Look opens only for the window in front. That takes the focus from whoever is typing, so it waits for a Mac nobody
# is using.
def locked(): return "loginwindow" in subprocess.run(["osascript", "-l", "JavaScript", "-e", "ObjC.import('AppKit');$.NSWorkspace.sharedWorkspace.frontmostApplication.bundleIdentifier.js"], capture_output=True, text=True).stdout
FRONT = ("--front" in sys.argv or idle() > 60) and not locked()
ENV = {"GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": "980x640", "UGOT_TEST_SAVE": OUTSIDE, "UGOT_TEST_UPDATE": "9.0.0"}
ARGS = ["--test-server", str(ports["imap"]), str(ports["smtp"])]
app = subprocess.Popen([APP + "/Contents/MacOS/ugot", *ARGS], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, env={**os.environ, **ENV})
signal.alarm(100)   # never hang on an app that ended
def ask(l):
    app.stdin.write(l + "\n"); app.stdin.flush()
    while not (r := app.stdout.readline()).startswith('{"ok"'):
        if not r: raise SystemExit("the app ended")
    time.sleep(0.15)
    return json.loads(r)
def do(*lines):
    for l in lines: assert (r := ask(l))["ok"], (l, r)
def shot(n):
    do("frame 3")
    if SHOTS: do(f"screenshot {HOME}/tmp/{n}.png"); shutil.copy(f"{HOME}/tmp/{n}.png", SHOTS)
def windows():
    js = "ObjC.import('CoreGraphics');ObjC.bindFunction('CGWindowListCopyWindowInfo',['id',['unsigned int','unsigned int']]);ObjC.deepUnwrap($.CGWindowListCopyWindowInfo(1,0)).filter(w=>w.kCGWindowOwnerPID==%d&&w.kCGWindowBounds.Height>60).length" % app.pid
    return int(subprocess.run(["osascript", "-l", "JavaScript", "-e", js], capture_output=True, text=True).stdout or -1)
failed = 0
def check(what, f, wait=10):
    global failed
    end = time.time() + wait
    while not (ok := f()) and time.time() < end: do("frame 2"); time.sleep(0.2)
    failed += not ok; print("ok  " if ok else "FAIL", what, flush=True)
there = lambda label: ask(f'find label:"{label}"').get("count", 0) > 0
def command(text): do("key cmd-k", "wait 200", f"type {text}", "wait 300", "key enter", "wait 300")
try:
    do("wait 1500")
    check("it runs in a sandbox of its own", lambda: os.path.isdir(HOME))
    do("wait 1500", "key g g", "key enter", "wait 800")
    check("mail comes in over the network", lambda: there("Attachment invoice.txt"), 15); shot("store-mail")
    if FRONT:
        subprocess.run(["open", APP])   # as a click in the Dock: macOS does not let an app come forward by itself
        do("wait 1200"); before = windows(); do("key cmd-y", "wait 1000")
        check("Quick Look opens inside the app", lambda: windows() == before + 1)
        # The panel has the keys now, so this one goes through macOS, and only while the trial is in front.
        front = subprocess.run(["osascript", "-l", "JavaScript", "-e", "ObjC.import('AppKit');$.NSWorkspace.sharedWorkspace.frontmostApplication.bundleIdentifier.js"], capture_output=True, text=True).stdout
        if "co.ugotmai.app.trial" in front: subprocess.run(["osascript", "-e", 'tell application "System Events" to keystroke "y" using command down'])
        check("and closes with the same key", lambda: windows() == before)
    else: print("skip Quick Look, because this Mac is in use or locked")
    # The test names a folder without asking, which the sandbox must refuse.
    command("download all att"); shot("store-save")
    check("saving where the user did not choose is refused", lambda: not os.listdir(OUTSIDE), 0)
    do("key cmd-,", "wait 400"); shot("store-settings")
    check("there is no Scripts tab", lambda: not there("Scripts"), 0)
    do('click label:"AI apps"', "wait 200"); shot("store-apps")
    check("nothing changes other apps", lambda: not there("Connect Claude Code"), 0)
    do('click label:"General"', "wait 200"); shot("store-general")
    check("there is no updater", lambda: not there("Look for a new version once a day") and not there("Update to 9.0.0"), 0)
    do('click label:"AI provider"', "wait 200"); shot("store-ai")
finally:
    for p in (app, srv): p.terminate()
    shutil.rmtree(OUTSIDE, ignore_errors=True)
sys.exit(bool(failed))
