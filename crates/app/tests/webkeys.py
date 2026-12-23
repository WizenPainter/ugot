"""Real key presses while the web view of an open mail has the keyboard, which the driver's own keys cannot show.
The window comes to the front for some seconds, so this waits until nobody has touched the Mac for a while.
Build first: ./check.sh build --features driver"""
import json, os, re, shutil, subprocess, sys, tempfile, threading, time
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
DIR = tempfile.mkdtemp(prefix="ugot-webkeys-")
PIPE = DIR + "/real"; os.mkfifo(PIPE)
def idle(): return int(re.search(r'"HIDIdleTime" = (\d+)', subprocess.run(["ioreg", "-c", "IOHIDSystem"], capture_output=True, text=True).stdout)[1]) / 1e9
for _ in range(60):
    if idle() > 15: break
    time.sleep(5)
else: shutil.rmtree(DIR); sys.exit("skipped: someone is using this Mac")
app = subprocess.Popen([ROOT + "/target/app/debug/ugot", "--demo"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                       env={**os.environ, "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": "1200x760", "GPUI_KIT_DRIVER_FOREGROUND": "1", "UGOT_REAL": PIPE})
said = []
threading.Thread(target=lambda: [said.append(l.strip()[6:]) for l in app.stderr if l.startswith("real: ")], daemon=True).start()
def do(*lines):
    for l in lines:
        app.stdin.write(l + "\n"); app.stdin.flush()
        while not (r := app.stdout.readline()).startswith('{"ok"'): assert r, "the app ended"
        r = json.loads(r); assert r["ok"], (l, r)
    return r
out = open(PIPE, "w")
def real(line, wait=0.4):
    if idle() < 1.5: app.kill(); sys.exit("stopped: someone is back at this Mac")
    n = len(said); out.write(line + "\n"); out.flush(); time.sleep(wait); do("frame 2"); return (said[n:] or [""])[-1]
def shows(label): return do(f'find label:"{label}"')["count"] > 0
def in_mail():
    real("click 850 330"); f = real("focus"); assert f.startswith("UgotMailView key=true"), f
who = lambda: real("js document.body.innerText.slice(0, 40)")
picked = lambda: int(real("js String([window, ...[...document.querySelectorAll('iframe')].map(f => f.contentWindow)].reduce((n, w) => n + w.getSelection().toString().length, 0))"))
try:
    do("wait 1500", "frame 3")
    for key in ["cmd-k", "cmd-shift-p"]:
        in_mail(); real("press " + key); assert shows("Command"), key; real("press " + key); assert not shows("Command"), key
    in_mail(); a = who(); real("press j"); b = who(); assert a != b; in_mail(); real("press k"); assert who() == a
    in_mail(); real("press down"); assert who() == b; in_mail(); real("press e"); assert who() != b; in_mail(); real("press z"); assert who() == b
    in_mail(); real("press p"); assert shows("Copy address"); do("key escape", "frame 2")
    in_mail(); real("press cmd-f"); assert shows("Find next"); do("key escape", "frame 2")
    in_mail(); real("press shift-/", 0.8); assert shows("Change shortcuts…"); do("key escape", "wait 500", "frame 3")
    # Two keys at once, faster than the page could answer.
    in_mail(); a = who(); real("press g e", 0.7); c = who(); assert c != a, c; in_mail(); real("press g i", 0.7); assert c != who()
    in_mail(); assert shows("Forward"); real("press tab"); assert not shows("Forward"), "Tab goes to the next category, empty in the demo"; do("key shift-tab", "wait 500", "frame 3")
    # The page keeps what it is there for: scrolling, and selecting and copying text.
    in_mail(); real("js document.body.style.minHeight = '6000px'; ''"); real("press space", 1.2); y = float(real("js String(scrollY)")); assert y > 100, y
    real("press shift-space", 1.2); assert float(real("js String(scrollY)")) < y
    in_mail(); real("press cmd-a"); n = picked(); assert n > 20, n; assert not shows("Clear selection")
    kinds = subprocess.run(["osascript", "-e", "clipboard info"], capture_output=True, text=True).stdout
    if all(k in kinds for k in ["string"]) and not any(k in kinds for k in ["picture", "PNG", "TIFF", "furl", "RTF", "HTML"]):
        was = subprocess.run(["pbpaste"], capture_output=True).stdout
        try: real("press cmd-c"); assert len(subprocess.run(["pbpaste"], capture_output=True).stdout) > 20
        finally: subprocess.run(["pbcopy"], input=was)
        print("copying works, and the clipboard is as it was")
    else: print("copying not tried: the clipboard holds more than plain text")
    # With words selected the keys still work.
    in_mail(); real("drag 640 330 900 380"); assert picked() > 0; a = who(); real("press j"); assert who() != a
    # A key of the user's own, alone and as two in a row.
    do("key cmd-,", "wait 400", "frame 3", 'click label:"Shortcuts"', "frame 3", 'click label:"Search shortcuts"', "type archive", "frame 3")
    for old, new in [("E", "w"), ("W", "q q")]:
        do(f'click label:"Change {old} for Archive"', "frame 2", *["key " + k for k in new.split()], "wait 1200", "frame 3")
    assert shows("Change Q then Q for Archive")
    do('click label:"Close"', "wait 400", "frame 3")
    in_mail(); a = who(); real("press e"); real("press w"); assert who() == a; real("press q q", 0.8); assert who() != a
    do("quit"); app.wait(5); print("ok")
finally:
    if app.poll() is None: app.kill()
    shutil.rmtree(DIR, ignore_errors=True)
