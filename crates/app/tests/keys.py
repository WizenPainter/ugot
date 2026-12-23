"""Settings, Shortcuts, in the real window: find, record, clash, replace, reset, sets, files and a restart.
Build first: ./check.sh build --features driver.   Usage: keys.py [SCREENSHOT_DIR]"""
import json, os, shutil, subprocess, sys, tempfile
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
SHOTS = sys.argv[1] if len(sys.argv) > 1 else None
DIR = tempfile.mkdtemp(prefix="ugot-keys-")
FILE = DIR + "/Ugot shortcuts.json"
app = srv = None
def start(*args, size="980x560", **env):
    global app
    app = subprocess.Popen([ROOT + "/target/app/debug/ugot", *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
                           env={**os.environ, "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": size, "UGOT_TEST_SAVE": DIR, **env})
    do("wait 1500", "frame 3")
def do(*lines):
    for l in lines:
        app.stdin.write(l + "\n"); app.stdin.flush()
        while not (r := app.stdout.readline()).startswith('{"ok"'): assert r, "the app ended"
        r = json.loads(r); assert r["ok"], (l, r)
    return r
def stop(): do("quit"); app.wait(5)
def shot(n):
    do("frame 3")
    if SHOTS: do(f"screenshot {SHOTS}/keys-{n}.png")
def shows(label, yes=True):
    do("frame 3"); assert (do(f'find label:"{label}"')["count"] > 0) == yes, (label, "is missing" if yes else "should not be there")
def click(label): do(f'click label:"{label}"', "frame 3")
def look_for(text): do('click label:"Search shortcuts"', "key cmd-a", "key backspace", *(["key " + " ".join({" ": "space"}.get(c, c) for c in text)] if text else []), "wait 100", "frame 3")
def press(*keys): do(*["key " + k for k in keys], "wait 1100", "frame 3")
def tab(): do("key cmd-,", "frame 3"); click("Shortcuts")
try:
    start("--demo")
    # Found without knowing the key, and with either key.
    shot("start"); click("Command palette"); shows("Command"); do("key escape", "frame 2"); do("key cmd-shift-p"); shows("Command"); do("key cmd-shift-p"); shows("Command", False)
    do("key ?", "frame 3"); shows("Change shortcuts…"); shot("sheet"); click("Change shortcuts…"); shows("Search shortcuts"); shot("tab")
    # A key that is taken: said at once, and nothing happens on cancel.
    look_for("archive"); click("Add a key for Archive"); shot("recording"); press("s"); shows("Replace"); shot("clash"); click("Cancel"); shows("Change S for Archive", False)
    click("Add a key for Archive"); press("s"); click("Replace"); shot("replaced"); shows("Change S for Archive"); shows("Reset Archive")
    look_for("star or"); shows("Change S for Star or unstar", False)
    # The beginning of a sequence is a clash as well, and a sequence can be recorded.
    look_for("snooze"); click("Change H for Snooze"); press("g"); shows("Replace"); shot("prefix"); do("key escape", "frame 2"); shows("Replace", False); shows("Search shortcuts")
    click("Change H for Snooze"); do("key w", "key w"); do("wait 1100", "frame 3"); shows("Change W then W for Snooze")
    # Keys that cannot be: copying, and letters while writing.
    click("Add a key for Snooze"); press("cmd-c"); shows("Change ⌘C for Snooze", False); shot("refused"); click("OK")
    look_for("bold"); click("Change ⌘B for Bold"); press("b"); click("OK"); shows("Change B for Bold", False); click("Change ⌘B for Bold"); press("cmd-e"); shows("Change ⌘E for Bold")
    # Who has this key?
    look_for(""); click("Find by key"); press("cmd-k"); shows("Change ⌘K for Command palette"); shows("Add a key for Archive", False); shot("by-key"); click("With ⌘K")
    # A time, a folder and an account can have one.
    look_for("friday 9"); click("Add a key for Snooze: friday 9"); press("shift-w"); shows("Change ⇧W for Snooze: friday 9"); shot("time")
    look_for("go to"); shot("places")
    click("Export…"); saved = json.load(open(FILE)); assert saved["own"]["archive"] == ["e", "s"] and saved["own"]["snooze"] == ["w w"], saved
    # And now use them, without a restart.
    do("key escape", "frame 3"); shows("Search shortcuts", False)
    do("key s", "frame 3"); shot("used"); shows("toast-undo", False); do("key z", "frame 3")
    do("key w", "key w", "frame 3"); shows("In an hour"); do("key escape", "frame 2"); do("key h", "frame 2"); shows("In an hour", False)
    do("key shift-w", "frame 3"); shot("snoozed"); do("key z", "frame 3"); do("key ?", "frame 3"); do("wait 400"); shot("sheet-own"); do("key escape", "wait 500", "frame 3")
    # Back to normal: one, then all.
    tab(); look_for("archive"); click("Reset Archive"); shows("Change S for Archive", False); look_for("star or"); shows("Change S for Star or unstar")
    # Sets show what they change and keep what is the user's own.
    look_for(""); click("Gmail"); shot("set"); click("Use Gmail"); look_for("snooze"); shows("Change W then W for Snooze"); click("Reset Snooze"); shows("Change B for Snooze"); shot("gmail")
    look_for(""); click("Superhuman"); click("Drop my changes too"); look_for("label…"); shows("Change L for Label…"); look_for("bold"); shows("Change ⌘B for Bold")
    # From a file.
    click("Import…"); do("wait 300", "frame 3"); shot("import"); click("Use these"); look_for("archive"); shows("Change S for Archive")
    open(FILE, "w").write("{}"); click("Import…"); do("wait 300"); shows("OK"); shot("bad-file"); click("OK")
    look_for(""); click("Reset all"); shot("reset-all"); click("Reset them"); shows("Reset all", False)
    # The palette's own key gone: the button and Settings are still there.
    look_for("command palette"); click("Remove ⌘K from Command palette"); click("Remove ⇧⌘P from Command palette"); do("key escape", "frame 3"); do("key cmd-k"); shows("Command", False); click("Command palette"); shows("Command"); do("key escape", "frame 2"); shot("no-key")
    tab(); look_for("command palette"); click("Reset Command palette"); do("key escape", "frame 3")
    # Large and dark, light; and only the icons.
    do("key cmd-=", "key cmd-=", "key cmd-="); tab(); shot("130"); do("key escape", "key cmd-\\", "frame 3"); shot("130-rail"); do("key cmd-0", "frame 3"); shot("rail"); click("Command palette"); shows("Command"); do("key escape", "key cmd-\\"); tab(); do("appearance light"); shot("light"); stop()
    # The first start tells where everything is, the second does not. Keys are still there after it.
    box = {"INBOX": {"messages": []}, "": {"separator": "/", "folders": {}}}
    srv = subprocess.Popen(["node", ROOT + "/crates/mail/tests/fixture/server.mjs", json.dumps({"plugins": ["AUTH-PLAIN", "SASL-IR", "IDLE"], "storage": box, "smtp": ""})], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    ports, db = json.loads(srv.stdout.readline()), DIR + "/mail.db"
    start("--test-server", str(ports["imap"]), str(ports["smtp"]), UGOT_TEST_DB=db); shot("hint"); srv.kill()
    tab(); look_for("archive"); click("Change E for Archive"); press("cmd-e"); shows("Change ⌘E for Archive"); stop()
    start("--test-server", UGOT_TEST_DB=db); shot("second-start"); tab(); look_for("archive"); shows("Change ⌘E for Archive"); shows("Change E for Archive", False); stop()
    print("ok")
finally:
    for p in (app, srv):
        if p and p.poll() is None: p.kill()
    shutil.rmtree(DIR, ignore_errors=True)
