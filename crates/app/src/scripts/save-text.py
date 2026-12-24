#!/usr/bin/env python3
# @ugot.name: Save text to Downloads
# Saves each conversation as a text file. The file is named after the
# conversation's number, because a subject from a stranger is no safe file name.
import json, pathlib, sys

folder = pathlib.Path.home() / "Downloads"
folder.mkdir(exist_ok=True)
for c in json.load(sys.stdin)["conversations"]:
    text = c["subject"] + "\n"
    for m in c["messages"]:
        text += f"\n{m['from']['email']}, {m['date']}\n\n{m['text']}\n"
    (folder / f"Ugot {c['id']}.txt").write_text(text)
print("Saved in Downloads")
