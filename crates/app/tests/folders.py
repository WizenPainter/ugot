"""Folders and labels in the real window with the demo mail: dragging mail onto one, V, and going there from cmd-k.
Build first: ./check.sh build --features driver.   Usage: folders.py [SCREENSHOT_DIR]"""
import json, os, subprocess, sys
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
SHOTS = sys.argv[1] if len(sys.argv) > 1 else None
app = subprocess.Popen([ROOT + "/target/app/debug/ugot", "--demo"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
                       env={**os.environ, "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": "1320x840"})
def do(*lines):
    for l in lines:
        app.stdin.write(l + "\n"); app.stdin.flush()
        while not (r := app.stdout.readline()).startswith('{"ok"'): assert r, "the app ended"
        r = json.loads(r); assert r["ok"], (l, r)
    return r
def shot(n):
    do("frame 4")
    if SHOTS: do(f"screenshot {SHOTS}/{n}.png")
def shows(label, yes=True):
    do("frame 4"); assert (do(f'find label:"{label}"')["count"] > 0) == yes, (label, "is missing" if yes else "should not be there")
def undo():
    """The button on the message only answers while there is something to take back."""
    do("click 724 749", "frame 4")
try:
    do("frame 3", "click 166 570")                       # Gmail's labels, the last account
    do("drag 400 200 90 618"); shot("fold-dragged"); undo()
    shot("fold-undone")
    do("key v", "frame 3", 'type "Tax 2026"', "frame 5"); shot("fold-create"); do("key enter"); shot("fold-created"); undo()
    do("key cmd-k", "frame 3", 'type "lisbon"', "frame 6", "key enter"); shot("fold-there")
    do("key shift-u"); shot("fold-unread")
    do("quit"); app.wait(5); print("ok")
finally:
    if app.poll() is None: app.kill()
