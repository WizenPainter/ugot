#!/usr/bin/env python3
# @ugot.name: Copy as quote
# Puts the newest message of the conversation on the clipboard, as a quote.
import json, os, subprocess, sys

last = json.load(sys.stdin)["conversations"][0]["messages"][-1]
quote = last["from"]["email"] + " wrote:\n" + "".join(f"> {line}\n" for line in last["text"].splitlines())
tool = ["wl-copy"] if os.environ.get("WAYLAND_DISPLAY") else ["xclip", "-selection", "clipboard"]
try:
    subprocess.run(tool, input=quote.encode(), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
except FileNotFoundError:
    sys.exit("Install wl-clipboard" if tool[0] == "wl-copy" else "Install xclip")
print("Copied as a quote")
