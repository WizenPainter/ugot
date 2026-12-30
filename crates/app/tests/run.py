"""Runs one of the window tests beside this file on Windows or Linux as it is: Ctrl for ⌘, and where the program is.
run.py TEST.py [ITS ARGUMENTS]. UGOT_APP names the program, else the one in target/app/debug."""
import os, re, runpy, subprocess, sys, tempfile
HERE = os.path.dirname(os.path.abspath(__file__))
real = subprocess.Popen
def grim(path):
    """GPUI cannot take a picture of its window on Linux, so the compositor does."""
    import json
    def windows(n): return ([n] if n.get("app_id") == "ugot" else []) + [w for c in n.get("nodes", []) + n.get("floating_nodes", []) for w in windows(c)]
    all = windows(json.loads(subprocess.run(["swaymsg", "-t", "get_tree"], capture_output=True).stdout))
    r = (next((w for w in all if w["focused"]), None) or all[-1])["rect"]
    subprocess.run(["grim", "-g", f"{r['x']},{r['y']} {r['width']}x{r['height']}", path], check=True)
class Popen(real):
    def __init__(self, args, *a, **k):
        ours = isinstance(args, list) and str(args[0]).replace("\\", "/").endswith("target/app/debug/ugot")
        if ours: args = [os.environ.get("UGOT_APP") or args[0] + (".exe" if os.name == "nt" else ""), *args[1:]]
        if k.get("text"): k.setdefault("encoding", "utf-8")
        # Windows takes 32767 letters for a whole command. The server also reads what it is to have from a file.
        if os.name == "nt" and isinstance(args, list) and args[0] == "node" and len(args[-1]) > 30000:
            with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False, encoding="utf-8") as f: f.write(args[-1])
            args = [*args[:-1], "@" + f.name]
        super().__init__(args, *a, **k)
        if ours and self.stdin:
            write = self.stdin.write
            def send(s):
                # Ctrl+E is taken by the search here, so what the tests give ⌘E gets Ctrl+L.
                if s.startswith("key "): s = "key ctrl-l\n" if s == "key cmd-e\n" else s.replace("cmd-", "ctrl-")
                elif "label:" in s: s = re.sub("[⌃⌥⇧⌘]+", lambda m: "".join(n for c, n in {"⌘": "Ctrl+", "⌥": "Alt+", "⇧": "Shift+"}.items() if c in m[0]), s.replace("⌘E", "Ctrl+L"))
                elif s.startswith("screenshot ") and sys.platform == "linux": grim(s[11:].strip()); s = "frame 1\n"
                return write(s)
            self.stdin.write = send
if __name__ == "__main__":
    subprocess.Popen = Popen
    # A window that is not shown has no size on Windows, and then nothing in it is found.
    os.environ["UGOT_TEST_SEE"] = "1"; os.environ.pop("UGOT_TEST_HIDDEN", None)
    sys.argv = sys.argv[1:]
    sys.path.insert(0, HERE)
    runpy.run_path(os.path.join(HERE, sys.argv[0]), run_name="__main__")
