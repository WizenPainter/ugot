# Ugot scripts

Put a program in this folder and Ugot offers it when you right-click a conversation, and in the
command palette (Ctrl+K unless you changed it). It runs only when you pick it, on the conversations you picked it for.

- It has to be executable: `chmod +x "My script.py"`.
- Its name in the menu is the file name, or this line near the top of the file:

      # @ugot.name: Save to notes

- The first line it prints is shown at the bottom of the window. If it fails, the first line of its
  error output is shown instead.
- It is stopped after 60 seconds.
- Scripts can do anything you can do on this computer. Only add ones you trust.
- Ugot gives scripts no way to send, move or delete mail, and no passwords.

Turn scripts on in Settings › Scripts.

## What a script gets

JSON on standard input, and nothing on the command line:

    {
      "conversations": [
        {
          "id": 12, "subject": "Floor plan", "date": "2026-03-01T09:30:00+00:00",
          "unread": false, "starred": true,
          "account": { "name": "Studio", "email": "you@example.com" },
          "messages": [
            {
              "from": { "name": "Marta", "email": "marta@example.com" },
              "to": [{ "name": "You", "email": "you@example.com" }], "cc": [],
              "date": "2026-03-01T09:30:00+00:00", "subject": "Floor plan",
              "text": "Hi, here is the plan.", "attachments": ["Plan.pdf"]
            }
          ]
        }
      ]
    }

Messages are in order, the oldest first. Two variables are set as well: `UGOT_COUNT` (how many
conversations) and `UGOT_VERSION`.

## Mail is written by strangers

A subject can be `$(rm -rf ~)`. Treat everything in the JSON as text and never as part of a command:

    import json, subprocess, sys
    subject = json.load(sys.stdin)["conversations"][0]["subject"]
    print(subject)                                    # right: as a value

    subprocess.run(["notify-send", "--", subject])    # right: one argument of its own
    subprocess.run(f"notify-send {subject}", shell=True)    # wrong: the mail runs as a command

Do not use a subject or a sender as a file name either. Use the conversation's `id`.
