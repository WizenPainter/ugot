"""Runs one of the window tests beside this file on Windows or Linux as it is: Ctrl for ⌘, and where the program is.
run.py TEST.py [ITS ARGUMENTS]. UGOT_APP names the program, else the one in target/app/debug."""
import os, runpy, subprocess, sys
HERE = os.path.dirname(os.path.abspath(__file__))
real = subprocess.Popen
class Popen(real):
    def __init__(self, args, *a, **k):
        ours = isinstance(args, list) and str(args[0]).replace("\\", "/").endswith("target/app/debug/ugot")
        if ours: args = [os.environ.get("UGOT_APP") or args[0] + (".exe" if os.name == "nt" else ""), *args[1:]]
        if k.get("text"): k.setdefault("encoding", "utf-8")
        super().__init__(args, *a, **k)
        if ours and self.stdin:
            write = self.stdin.write
            self.stdin.write = lambda s: write(s.replace("cmd-", "ctrl-") if s.startswith("key ") else s)
subprocess.Popen = Popen
sys.argv = sys.argv[1:]
sys.path.insert(0, HERE)
runpy.run_path(os.path.join(HERE, sys.argv[0]), run_name="__main__")
