"""Groups in the sidebar, in the real window with the demo mail: making, naming, dragging, undo, and the narrow sidebar.
Build first: ./check.sh build --features driver.   Usage: sidebar.py [SCREENSHOT_DIR]"""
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
    do("frame 3")
    if SHOTS: do(f"screenshot {SHOTS}/side-{n}.png")
def shows(label, yes=True):
    do("frame 3"); assert (do(f'find label:"{label}"')["count"] > 0) == yes, (label, "is missing" if yes else "should not be there")
def groups(*paths, gone=()):
    """Settings lists every group with its path."""
    do("key cmd-,", "frame 3")
    for p in paths: shows(f"Edit group {p}")
    for p in gone: shows(f"Edit group {p}", False)
    do('click label:"Close"', "frame 3")
LINE = lambda i: 390 + 30 * i   # middle of line i under Accounts: All, Work, Clients, Hotmail, Studio, Personal, Gmail
def drag(a, b, off=0):
    do(f"drag 80 {LINE(a)} to 80 {LINE(b) + off} duration=400", "frame 3")
try:
    do("wait 1500"); shot("start"); groups("Work", "Work/Clients", "Personal")
    # A group made in place, named by typing.
    do('click label:"Add account or group"', "frame 5"); shot("menu")
    do("key down", "key enter", "frame 5"); shot("naming")
    do("type Family", "key enter"); shot("named"); groups("Family")
    # New groups come after the others: line 7. Into Work, and back.
    drag(7, 1); shot("into"); groups("Work/Family", gone=["Family"])
    do("key z"); groups("Family", gone=["Work/Family"])
    # A group does not go into what it holds.
    drag(1, 2); groups("Work", "Work/Clients")
    # Escape while holding it.
    do(f"down 80 {LINE(7)}", f"move 80 {LINE(6)}", f"move 80 {LINE(1)}", "frame 2"); shot("holding"); do("key escape", f"up 80 {LINE(1)}"); groups("Family")
    # An account between two others; a group before another; both can be taken back.
    drag(6, 4, -9); shot("account"); do("key z"); drag(7, 1, -12); shot("first"); do("key z"); shot("undone")
    # Collapse Work: Personal moves up to line 2. Held over it, it opens.
    do(f"click 28 {LINE(1)}"); shot("collapsed")
    do(f"down 80 {LINE(3)}", f"move 80 {LINE(2)}", f"move 80 {LINE(1)}", "wait 900", f"move 81 {LINE(1)}", "frame 3"); shot("opened"); do("key escape", f"up 80 {LINE(1)}")
    do(f"click 80 {LINE(3)} right", "frame 5"); shot("account-menu"); do("key escape", "frame 3")
    do(f"click 80 {LINE(2)} right", "frame 5"); shot("group-menu"); do("key escape", "frame 3")
    do(f"click 100 {LINE(3)} count=2", "frame 3"); shot("rename"); do("key escape")
    do("key cmd-\\"); shows("Show sidebar"); shot("rail"); do("key cmd-\\"); shows("Shrink sidebar")
    do("quit"); app.wait(5); print("ok")
finally:
    if app.poll() is None: app.kill()
