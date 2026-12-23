# Ugot scripts

Put a program in this folder and Ugot offers it when you right-click a conversation, and in the
command palette (⌘K unless you changed it). It runs only when you pick it, on the conversations you picked it for.

- It has to be executable: `chmod +x "My script.sh"`.
- Its name in the menu is the file name, or this line near the top of the file:

      # @ugot.name: Save to notes

- The first line it prints is shown at the bottom of the window. If it fails, the first line of its
  error output is shown instead.
- It is stopped after 60 seconds.
- Scripts can do anything you can do on this Mac. Only add ones you trust.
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

    mail=$(cat)
    get() { /usr/bin/plutil -extract "$1" raw -o - - <<<"$mail"; }

    subject=$(get conversations.0.subject)
    printf '%s\n' "$subject"              # right: in quotes, as a value

    eval "echo $subject"                  # wrong: the mail runs as a command
    osascript -e "display alert \"$subject\""   # wrong: the same, in AppleScript
    osascript -e 'on run a' -e 'display alert (item 1 of a)' -e 'end run' -- "$subject"   # right

Do not use a subject or a sender as a file name either. Use the conversation's `id`.
