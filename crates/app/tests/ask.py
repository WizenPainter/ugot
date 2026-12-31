"""Asking the mailbox and having it do things, in the real window with the demo mail and a made-up model on this computer.
Build first: ./check.sh build --features driver.   Usage: ask.py [SCREENSHOT_DIR]
It copies for real, so on a Mac it keeps everything on the clipboard and puts it back."""
import json, os, subprocess, sys, tempfile, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../.."))
SHOTS = sys.argv[1] if len(sys.argv) > 1 else None
MAC = sys.platform == "darwin"
if MAC:
    from clip import clip
    kept = tempfile.mkdtemp() + "/clip"; assert clip("save", kept) == "true"
seen, answers = [], []
class Model(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_POST(self):
        seen.append(json.loads(self.rfile.read(int(self.headers["content-length"]))))
        a = answers.pop(0) if answers else "Nothing more."
        if callable(a): a = a(seen[-1])
        if isinstance(a, str): delta, why = {"content": a}, "stop"
        else: delta, why = {"tool_calls": [{"index": i, "id": f"c{i}", "function": {"name": n, "arguments": json.dumps(k)}} for i, (n, k) in enumerate(a)]}, "tool_calls"
        body = f"data: {json.dumps({'choices': [{'delta': delta, 'finish_reason': why}]})}\n\ndata: [DONE]\n\n".encode()
        self.send_response(200); self.send_header("content-type", "text/event-stream"); self.send_header("content-length", str(len(body))); self.end_headers(); self.wfile.write(body)
srv = ThreadingHTTPServer(("127.0.0.1", 0), Model)
threading.Thread(target=srv.serve_forever, daemon=True).start()
app = subprocess.Popen([ROOT + "/target/app/debug/ugot", "--demo"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
                       env={**os.environ, "GPUI_KIT_DRIVER": "stdin", "GPUI_KIT_DRIVER_SIZE": "1320x860", "UGOT_TEST_AI": f"http://127.0.0.1:{srv.server_port}/v1"})
def do(*lines):
    for l in lines:
        app.stdin.write(l + "\n"); app.stdin.flush()
        while not (r := app.stdout.readline()).startswith('{"ok"'): assert r, "the app ended"
        r = json.loads(r); assert r["ok"], (l, r)
        time.sleep(0.1)
    return r
def shot(n):
    do("frame 3")
    if SHOTS: do(f"screenshot {SHOTS}/{n}.png")
failed = 0
def check(what, f, wait=8):
    global failed
    end = time.time() + wait
    while not (ok := f()) and time.time() < end: do("frame 2"); time.sleep(0.15)
    failed += not ok
    print("ok  " if ok else "FAIL", what, flush=True)
count = lambda label: do(f'find label:"{label}"')["count"]
has = lambda label: count(label) > 0
click = lambda label: do(f'click label:"{label}"', "frame 3")
def ask(text, *a):
    answers[:] = a
    do('click label:"Question"', "type " + text, "key enter", "frame 4")
last = lambda n=-1: seen[n]["messages"][-1]["content"]
try:
    time.sleep(3); do("frame 3")
    do("key cmd-j", "frame 4"); shot("empty")
    check("it says what it can do", lambda: has("Archive all newsletters older than a week"))

    ask("What is new?", "Marta wrote about the windows.\nTwo lines, and **no** formatting.")
    check("an answer comes", lambda: has("Copy the answer"))
    check("what is open goes along, fenced", lambda: "What I have open right now" in last() and "<untrusted-" in last())
    click("Copy the answer"); check("copying the answer says so", lambda: has("Copied"), 2)
    # What was copied is pasted into the field, which shows that it is on the clipboard.
    click("Copy the question"); do('click label:"Question"', "key cmd-v", "frame 3", "key enter", "frame 4")
    check("a copied question can be asked again", lambda: len(seen) == 2 and last().endswith("What is new?"))
    do("key up", "frame 3", "key enter", "frame 4")
    check("the up arrow brings back the last question", lambda: len(seen) == 3 and last().endswith("What is new?"))

    # Part of an answer, with the mouse.
    word = "Selectable" * 7
    do("click label:\"New chat\"")
    ask("One word", word)
    check("the word is there", lambda: has("Copy the answer"))
    at = do('find label:"Copy the answer"')["elements"][0]["bounds"]  # right below the text
    do(f"click {at['x'] + 60} {at['y'] - 20} count=2", "frame 2", "key cmd-c", "frame 2", 'click label:"Question"', "key cmd-v", "frame 2", "key enter", "frame 4")
    check("a word selected in an answer can be copied", lambda: last().endswith(word) and len(seen) == 5)

    ask("Archive all updates", [("change_mail", {"change": "archive", "inbox": True, "category": "updates"})], "I prepared archiving your updates.")
    check("a card shows what would happen", lambda: has("Archive") and has("No thanks"))
    shot("card")
    n = int(last().split("archive for ")[1].split()[0])
    check("nothing has happened yet", lambda: "Prepared, not done" in last())
    do("click label:Archive role:button nth=0" if count("Archive") == 1 else "key cmd-enter", "frame 4")
    check("the button does it", lambda: has("Undo"))
    shot("done")
    ask("How many updates now?", [("list_inbox", {"category": "updates"})], "None.")
    check("they have left the inbox", lambda: "0 found" in last())
    check("the model hears what became of it", lambda: any("(done by the user)" in m["content"] for m in seen[-1]["messages"] if isinstance(m["content"], str)))
    click("Undo")
    ask("And now?", [("list_inbox", {"category": "updates"})], "They are back.")
    check("undo brings them back", lambda: f"{min(n, 30)} found" in last())

    ask("Tidy up", [("change_mail", {"change": "star", "inbox": True, "category": "promotions"}), ("change_mail", {"change": "move_to_folder", "inbox": True, "category": "other", "folder": "Quiet"}), ("write_mail", {"kind": "new", "to": ["bo@people.dev"], "subject": "Lunch", "body": "Thursday at one?"})], "Three things to decide on.")
    check("several steps have one button", lambda: has("Do all 2"))
    shot("several")
    do('click label:"Question"', "key cmd-enter", "frame 4")
    check("its key does them, and leaves the message to the user", lambda: count("Undo") >= 2 and has("Open to review"))
    shot("all-done")
    click("Open to review"); check("the message opens to be read, not sent", lambda: has("Subject") and has("Message"))
    shot("letter")
    do("key escape", "frame 4")
    check("and the chat is still there", lambda: has("Copy chat"))
    click("Copy chat"); check("the whole chat can be copied", lambda: has("Copied"), 2)
    ask("Organize all my mailboxes, delete things like Northline and keep Marta's in Building", [("list_senders", {}), ("list_folders", {})],
        [("change_mail", {"change": "trash", "from": ["northline"]}), ("change_mail", {"change": "move_to_folder", "from": ["Marta Lind"], "folder": "Building"})], "Two things to decide on.")
    check("whole mailboxes can be organized by sender", lambda: has("Do all 2"))
    check("the model saw who writes", lambda: any("in the inbox," in str(m["content"]) and "Northline" in str(m["content"]) for m in seen[-1]["messages"]))
    shot("organize")
    do('click label:"Question"', "key cmd-enter", "frame 4"); check("and it is done", lambda: count("Undo") >= 2)
    ask("Go away", [("change_mail", {"change": "trash", "inbox": True, "category": "primary"})], "Prepared.")
    check("deleting asks too", lambda: has("Delete") and has("No thanks")); shot("delete")
    click("No thanks"); check("and can be turned down", lambda: has("Bring back"))
finally:
    if MAC: clip("load", kept); os.remove(kept)
    app.kill(); srv.shutdown()
print("all good" if not failed else f"{failed} failed"); sys.exit(failed > 0)
