"""Selecting mail and the inbox tabs, in the real window with the demo mail, at the smallest window size.
Build first: ./check.sh build --features driver.   Usage: list.py [SCREENSHOT_DIR]"""
import json, os, subprocess, sys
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
    if SHOTS: do(f"screenshot {SHOTS}/{n}.png")
def shows(label, yes=True):
    do("frame 3"); assert (do(f'find label:"{label}"')["count"] > 0) == yes, (label, "is missing" if yes else "should not be there")
ROW = lambda i: 88 + 74 * i   # top of row i, at this window size
try:
    do("wait 1500", "frame 3"); shows("Clear selection", False)
    # The far corners of the left edge select; so do shift and cmd on the row.
    do(f"click 214 {ROW(1) + 2}"); shows("Clear selection")
    do(f"click 245 {ROW(1) + 71}"); shows("Clear selection", False)
    do(f"click 230 {ROW(1) + 9}", f"click 230 {ROW(3) + 30} mods=shift", f"click 400 {ROW(5) + 30} mods=cmd"); shot("range")
    do("key escape"); shows("Clear selection", False)
    do("key shift-j shift-j shift-k"); shows("Clear selection"); shot("steps")
    do("key cmd-a"); shows("Select everything in this tab"); shot("all")
    do('click label:"Select everything in this tab"'); shows("Select everything in this tab", False); shows("Clear selection"); shot("everything")
    do("key backspace"); shows("Clear selection", False); shot("deleted"); do("key z"); shot("undone")
    # Hotmail has two tabs, until the user asks for all of them.
    do("scroll 90 400 0 -400", "frame 3", "click 90 328"); shot("hotmail")
    do("key cmd-,", "frame 3", 'click label:"General"', "frame 3", "scroll 800 400 0 -900", "frame 3"); shot("settings")
    do(*(l for t in ("social", "promotions", "updates", "forums") for l in (f"click id:tab-3-{t}", "frame 3"))); shows("Back to the usual tabs"); shot("settings-all"); do('click label:"Close"'); shot("tabs")
    do("key shift-tab"); shot("tabs-last"); do("key tab"); shot("tabs-first")
    do("scroll 400 69 -300 0"); shot("tabs-scrolled")
    do("scroll 400 69 300 0", "frame 3", "click 603 69"); shot("tabs-clicked")
    do("quit"); app.wait(5); print("ok")
finally:
    if app.poll() is None: app.kill()
