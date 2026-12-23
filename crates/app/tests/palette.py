"""The command palette and the unread filter, in the real window with the demo mail.
Build first: ./check.sh build --features driver.   Usage: palette.py [SCREENSHOT_DIR]"""
import json, os, subprocess, sys, time
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
SHOTS = sys.argv[1] if len(sys.argv) > 1 else None
app = subprocess.Popen([ROOT + "/target/app/debug/ugot", "--demo"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
                       env={**os.environ, "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": "980x560"})
def do(*lines):
    for l in lines:
        app.stdin.write(l + "\n"); app.stdin.flush()
        while not (r := app.stdout.readline()).startswith('{"ok"'): assert r, "the app ended"
        r = json.loads(r); assert r["ok"], (l, r)
    return r
def shot(n):
    do("frame 3")
    if SHOTS: do(f"screenshot {SHOTS}/pal-{n}.png")
def shows(label, yes=True):
    do("frame 3"); assert (do(f'find label:"{label}"')["count"] > 0) == yes, (label, "is missing" if yes else "should not be there")
def write(text): do("key " + " ".join({" ": "space"}.get(c, c) for c in text), "wait 350", "frame 2")
try:
    do("wait 1500", "frame 3")
    t = time.time(); do("key cmd-k", "frame 1"); print(f"open in {(time.time() - t) * 1000:.0f} ms (debug build)")
    shows("Reply all"); shot("open")
    write("jonas"); shows("Write to Jonas Weber"); shot("jonas")
    do("key escape"); shows("Command", False)
    # A conversation found is opened, and the next key acts on it.
    do("key cmd-k"); write("dinner"); do("key down", "key enter", "frame 3"); shows("Command", False); shot("found")
    do("key escape", "frame 2")
    # Two steps in, one step out, and a time as typed.
    do("key cmd-k"); write("snoze"); do("key enter", "frame 2"); shows("In an hour"); do("key escape"); shows("Snooze…")
    do("key enter", "frame 2"); write("fri 3"); shot("snooze"); do("key enter", "frame 3"); shows("Command", False); shot("snoozed"); do("key z", "frame 2")
    # Letters typed here are not commands for the list.
    do("key cmd-k"); write("exe"); do("key escape"); shows("Clear selection", False)
    # Themes are tried on; the mouse chooses.
    do("key cmd-k"); write("theme"); do("key enter", "frame 2", "key down down down down down down down down down down down down down"); shot("theme"); do("key backspace", "key escape", "frame 2"); shot("theme-back")
    do("key cmd-k"); write("larger"); do('click label:"Make everything larger"', "key cmd-=", "key cmd-="); do("key cmd-k"); shot("130"); do("key escape", "key cmd-0")
    # Only unread, by key and by button, and read mail stays while it is on.
    do('click label:"Show only unread"', "frame 2"); shot("unread"); do("key j j"); shot("unread-read")
    do("key tab", "frame 2"); shot("unread-social"); shows("Show all mail"); do('click label:"Show all mail"'); shows("Show all mail", False)
    do("quit"); app.wait(5); print("ok")
finally:
    if app.poll() is None: app.kill()
