"""The window comes back at the size it was closed at, over a real quit and relaunch.
Build first: ./check.sh build --features driver"""
import json, os, subprocess, tempfile, time
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
def run(db, *steps):
    env = {**os.environ, "GPUI_KIT_DRIVER": "stdin", "UGOT_TEST_DB": db}; env.pop("GPUI_KIT_DRIVER_SIZE", None)
    app = subprocess.Popen([ROOT + "/target/app/debug/ugot", "--test-server"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, env=env)
    try:
        for s in steps:
            if isinstance(s, float): time.sleep(s); continue
            app.stdin.write(s + "\n"); app.stdin.flush()
            while not (r := app.stdout.readline()).startswith('{"ok"'): assert r, "the app ended"
            assert json.loads(r)["ok"], (s, r)
        app.stdin.write("quit\n"); app.stdin.flush(); app.wait(10)
    finally:
        if app.poll() is None: app.kill()
def size(png):
    out = subprocess.run(["sips", "-g", "pixelWidth", "-g", "pixelHeight", png], capture_output=True, text=True).stdout.split()
    return int(out[-3]), int(out[-1])
with tempfile.TemporaryDirectory() as d:
    a, b, c = (f"{d}/{n}.png" for n in "abc")
    run(d + "/m.db", "frame 3", f"screenshot {a}", "resize 1111 707", "frame 3", 1.0, f"screenshot {b}")
    run(d + "/m.db", "frame 3", f"screenshot {c}")
    first, changed, again = size(a), size(b), size(c)
    assert first != changed and changed == again, (first, changed, again)
    # Quitting right after a change, before the pause that usually precedes saving.
    run(d + "/m.db", "resize 1203 733", "frame 2")
    run(d + "/m.db", "frame 3", f"screenshot {c}")
    assert abs(size(c)[0] / changed[0] - 1203 / 1111) < .002, size(c)
    print("ok", first, changed, again, size(c))
