<div align="center">

<img src="docs/icon.png" width="112" alt="" />

# Ugot

**Every inbox in one fast app.**

Ugot is a free, open source email client for Mac, with Windows and Linux in beta, that puts Gmail, Outlook, iCloud and any IMAP account in one inbox and keeps your mail encrypted on your own computer.

[ugotmai.co](https://ugotmai.co)

<a href="https://ugotmai.co"><img src="docs/screenshot.jpg" width="900" alt="Ugot with several accounts in the sidebar, the inbox in the middle and an open conversation on the right" /></a>

[Watch it in use](https://ugotmai.co)

</div>

- **Fast.** Most keys show their effect in a few milliseconds, also with 100,000 messages.
- **One palette for everything.** `cmd-k` finds every command, all mail and all people. Every key can be changed, with ready sets for Superhuman and Gmail habits.
- **An empty inbox.** Unsubscribe with `cmd-u`, see who sends the most, and archive everything older than a week at once.
- **Send later in their time.** Type "tomorrow morning singapore time". Get a reminder if nobody replies.
- **A calendar next to your mail.** The calendars of your Mac, Outlook and calendar servers (CalDAV), invitations answered from the mail, and flights added from a booking. On the Mac for now.
- **Private.** An encrypted mailbox on your Mac, no account with us, no tracking of who reads your mail.
- **AI if you want it.** Your own key or a model on your Mac. It answers questions, prepares changes you confirm, and writes drafts. It never sends.

**[Download for Mac](https://github.com/WizenPainter/ugot/releases/latest/download/Ugot.dmg)** (macOS 13 or later, Apple silicon and Intel, notarized by Apple), or build it as below. It looks for a new version once a day and installs one when you click "Update". You can switch that off in Settings > General.

## Is it for you?

- **An open source alternative to Superhuman:** the same way of working from the keyboard, with a command palette, snooze, reminders, send later and ready-made Superhuman keys. It costs nothing and also opens accounts outside Gmail and Outlook. It has no phone app and no team features. [Compared in detail](https://ugotmai.co/superhuman-alternative)
- **Gmail, Outlook and your own domain in one inbox:** yes, with groups of accounts if you want them apart. [How each one connects](https://ugotmai.co/multiple-email-accounts-mac)
- **Better served elsewhere:** if you need a phone app, Google Calendar connected directly, or an app with many years behind it. [Nine email apps for Mac, by what you need](https://ugotmai.co/best-email-client-mac)

| | Mac | Windows and Linux |
| --- | --- | --- |
| State | 0.1.9 | Beta, 0.1.3 |
| Gmail | Sign in with Google, or an app password | App password |
| Outlook, Hotmail, Microsoft 365 | Sign in with Microsoft | Sign in with Microsoft |
| iCloud, Yahoo | App password | App password |
| Your own domain | IMAP, POP or JMAP | IMAP, POP or JMAP |
| Calendar and flights | Yes | Not yet |

Google is still checking Ugot, so its sign-in shows a warning first and lets in a limited number of people.

## What is where

- `crates/core`: encrypted local store (SQLCipher), search, actions, undo, drafts, outbox
- `crates/mail`: IMAP and SMTP sync, sign-in with Google and Microsoft
- `crates/ai`: Claude, ChatGPT, Gemini, Grok, DeepSeek, Qwen, llama.cpp, Ollama, LM Studio and others
- `crates/mcp`: lets AI apps read mail, write drafts and, if allowed, organize (`ugot mcp`), off until you turn it on
- `crates/app`: the window (GPUI)
- `crates/page`, `crates/page-linux`: how open mail is drawn on Windows and Linux

No AI can send mail. What the assistant in Ugot prepares is only carried out by your click. Of the AI apps outside, only the MCP tool `organize_threads` can move or delete mail, and only with its own switch on. A test scans both crates for this (`crates/ai/tests/safety.rs`).

## Run

Needs [Rust](https://rustup.rs) and Xcode with its Metal toolchain (`xcodebuild -downloadComponent MetalToolchain`).

    ./make_app.sh && open Ugot.app       # the real app
    ./check.sh run -- --demo             # invented mail, nothing saved

Mail is in `~/Library/Application Support/Ugot`. Its key and all passwords are in the Keychain under "Ugot". Mailboxes from when the app was called Courier stay under that name.
A firewall such as LuLu asks about each new build.

### Windows and Linux

In beta: see the [releases](https://github.com/WizenPainter/ugot/releases). The [Desktop workflow](.github/workflows/desktop.yml) builds both on GitHub and tests them in a real window; its packages are at the bottom of each run. Where this file says `cmd`, press `ctrl` there. Mail that is open is drawn by WebView2 or WebKitGTK out of sight and shown as a picture, under the same rules as on the Mac.

**Linux** (x86_64, Wayland or X11, glibc 2.35 or later). To run it: `webkit2gtk-4.1`, a Vulkan driver, and a keyring such as `gnome-keyring` or KeePassXC. To build it on Arch:

    sudo pacman -S --needed base-devel clang cmake webkit2gtk-4.1 libxkbcommon-x11
    cargo +1.100.1 build --release -p ugot -p ugot-page-linux
    packaging/linux/package.sh target/release out      # a tarball with install.sh, and a PKGBUILD for it

On Debian and Ubuntu the packages are `libwebkit2gtk-4.1-dev libxkbcommon-x11-dev libwayland-dev libx11-xcb-dev libfontconfig-dev clang cmake`. Mail is in `~/.local/share/Ugot`.

**Windows** (10 version 2004 or later, x64). To build it: the Visual Studio build tools with the Windows SDK, [NASM](https://nasm.us) and [Strawberry Perl](https://strawberryperl.com).

    cargo +1.100.1 build --release -p ugot             # target\release\ugot.exe
    ISCC /DVersion=0.1.3 /DBuilt=%CD%\target\release packaging\windows\ugot.iss    # the installer, with Inno Setup

It is not signed, so Windows warns before the first start. Mail is in `%LOCALAPPDATA%\Ugot`, its key and all passwords in Windows Credential Manager.

Try either with `ugot --demo`. The window tests for both are `crates/app/tests/systems.py`, and `crates/app/tests/run.py list.py` runs one of the others.

## Accounts

Type an address and Ugot finds the servers. It knows about 75 providers and says for each what to switch on and which password it wants, among them Gmail, Outlook, iCloud, Yahoo, Fastmail, Zoho, GMX, WEB.DE, T-Online, Orange, Free, La Poste, Libero, Seznam, WP, Yandex, UOL, Terra, QQ, NetEase 163 and 126, Aliyun, Naver, Daum, Kakao and Yahoo! Japan (`crates/mail/src/hosts.rs`). Any other works too if it offers IMAP, POP or JMAP.

- **Proton Mail**: through Proton Mail Bridge, which Proton includes in its paid plans. Ugot finds a running Bridge by itself. That one only serves the computer it runs on. For all your devices, Bridge can run on a server of your own: set up [Ugot Server](server/README.md) with one command, choose "On a server" on the Proton page and paste the link it prints. Ugot leads through the sign-in to Proton there, gets a password of its own from the server and keeps it; you never see one. Settings > Accounts > Devices shows who gets mail there, adds and removes devices, and says when Proton wants a new sign-in. Your Proton password goes straight to your server over TLS, and Ugot neither stores nor logs it. Another server with Bridge works too, with a device password: it needs a valid certificate and answers IMAP on port 993 and SMTP on 465, or names others in `https://NAME/.well-known/ugot-server.json`, see `crates/mail/src/discover.rs`. Whoever runs the server can read the mail, because Bridge decrypts it there.
- **Rules of a provider**, such as app passwords or paid plans, are shown in a frame with a link to the provider's own page (`policy` in `crates/mail/src/hosts.rs`). Add one only when that page says it.
- **Not possible**: Tuta and HEY, which let no other mail app in, and free plans without IMAP, such as those of mail.com and Zoho.

- **Google**: "Sign in with Google", nothing to register. An app password works too. A fork needs a registration of its own (`GOOGLE_CLIENT` in `crates/mail/src/oauth.rs`): Google Cloud console, enable the Gmail API, create an OAuth client of type "Desktop app". While the project's publishing status is "Testing", Google ends each sign-in after 7 days.
- **Microsoft**: "Sign in with Microsoft", nothing to register. A fork should use a registration of its own (`MICROSOFT_CLIENT` in `crates/mail/src/oauth.rs`). Some work accounts need their administrator to allow Ugot first. Mailboxes without SMTP send through Microsoft Graph.

### Set up your phone

Settings > Accounts > "Set up your phone", also in the command palette, takes accounts to Ugot on a phone: choose them, scan the QR code, compare the number on both screens, press Allow. Both have to be in the same Wi-Fi, or both in Tailscale. No server of ours is involved. Both ends and their format are in `crates/mail/src/pair.rs`.

- **What goes over**: address, names, group, signature, servers and password, straight into the phone's Keychain. No mail, no AI keys, no shortcuts. Sign-ins with Google and Microsoft are not copied; the phone asks for its own. On a server with Bridge that this computer manages, Ugot has a password made for the phone and sends that, so a lost phone can be removed alone. If it does not manage it, the phone asks for one, unless you choose to send this computer's. An account whose server is this computer cannot come along.
- **What protects it**: the code holds this computer's addresses in the network, a port and a random key for one use, and nothing about your accounts. The connection is encrypted with that key (Noise `NNpsk0`), so someone in the same network can neither read nor change it, not even with the code afterwards. Someone who photographs the code and is faster than you, or stands in between, shows another number than your phone, and nothing goes out before you press Allow. The port is open only while the code is on the screen, for two minutes at most, for one phone, and closes after five wrong tries.
- **What does not protect it**: pressing Allow without comparing the numbers. Anyone in the same network can also make an attempt fail, but learns nothing by it. The Noise library, `snow`, says of itself that it has had no formal audit.

To try it without a phone: `cargo run -p ugot-mail --example phone -- CODE`, with the link or a screenshot of the code.

### Languages

English, Spanish (Latin America and Spain), Brazilian Portuguese, French, German, Italian, Chinese (simplified and traditional), Japanese and Korean. Ugot follows the system; Settings > General has a choice of its own. Times can be typed in these languages too: "mañana 9", "金曜日 14:00". Corrections and new languages are welcome, see `crates/core/lang/README.md`.

### Names and groups

Each account can have a name, such as "Studio", and be in a group, such as "Work". Groups can be inside each other, up to four deep. A group is one inbox for all accounts in it and in the groups inside it.

In the sidebar, `+` makes a group, a double click renames, and accounts and groups can be dragged into, out of and between each other; the right-click menu does the same without dragging, and `z` undoes it. The small arrow folds a group, `cmd-\` shrinks the sidebar to its icons. Dissolving a group moves what it held one level up and keeps all accounts and mail. Settings > Accounts has the same as a form. For AI apps and in text fields, a group in a group is written `Work/Clients`.

### Folders and labels

The arrow beside an account shows its own folders, or labels with Gmail. Drag mail onto one, or press `v` (move) or `t` (label); a name that does not exist can be made there. `cmd-k` and a folder's name goes to it. Changes are made on the server too. Mail of the last 90 days is downloaded for them. A folder with mail in it cannot be deleted; deleting a label keeps its mail. POP accounts have no folders.

## Shortcuts

`cmd-k` or `cmd-shift-p` opens the command palette, which finds any command; so does the `⌘K` button at the top of the sidebar. `?` shows all shortcuts. The most useful ones, as they are at first:

| Key | Does |
| --- | --- |
| `j` `k`, `n` | next, previous, next unread conversation |
| `enter` or `o`, `space` | open and mark as read, scroll the message |
| `e`, `delete`, `h`, `s`, `u` | archive, delete, snooze, star, read or unread |
| `x`, `shift-j` `shift-k`, `cmd-a` | select |
| `c`, `r`, `a`, `f` | write, reply, reply to all, forward |
| `cmd-enter`, `cmd-shift-enter` | send, send and archive |
| `cmd-b`, `cmd-i`, `cmd-shift-k`, `cmd-shift-7` `8` `9` | while writing: bold, italic, link, numbers, list, quote |
| `p`, `d`, `shift-c` | card of the sender, everybody on the message, copy the sender's address |
| `z` | undo, also a message just sent |
| `cmd-u`, `g n`, `shift-e` | unsubscribe, Newsletters, Get to zero |
| `shift-u` | show only unread mail; what you read stays until you leave or refresh |
| `y`, `cmd-1` to `cmd-9` | go to an account or group |
| `g` then `i` `s` `d` `t` `e` | Inbox, Starred, Drafts, Sent, Archive |

`cmd-k` also finds mail and people, and acts on the selected conversations: type `snooze`, then `tomorrow 9`. It forgives typing mistakes, and offers what you used last first. Its lines come from `COMMANDS` and `views/entries.rs`.

### Your own keys

Settings > Shortcuts lists everything that can have a key: all commands, writing, the palette, scripts, single accounts, groups, folders and labels, and snoozing until a fixed time. Click a key and press another, `+` adds one, `x` removes one. Several keys one after the other work too, such as `g` then `i`. Ugot says at once when a key is taken or cannot be used. "Find by key" shows what a key does.

There are three ready sets: Ugot, Superhuman and Gmail. Before a set is used you see what it changes, and your own changes stay unless you drop them. Export and Import keep it all in a readable file. If the palette is left without a key, its button and the menu bar still open it.

The usual keys are in `crates/app/src/commands.rs`, the sets and the rest in `crates/app/src/keys.rs`. Tests check for each set that no key is used twice, and that the `?` sheet is complete.

## Search

`/` goes to the search field. It looks through all mail on this computer with every letter, also in Trash and Spam: first the mail, then **In Trash (n)**, then one line that says how much more is in Spam. A conversation that is not in the inbox says where it is.

- **Filters** (`cmd-shift-s`): from, to, subject, account, folder, dates, kinds of attachments, size, unread, starred, VIP. A second click leaves something out instead.
- **Or typed**: `from:ana has:pdf after:2025-03 -in:trash "exact words"`. The others are `to:`, `with:`, `subject:`, `in:`, `filename:`, `on:`, `before:`, `older:`, `newer:`, `larger:`, `smaller:`, `is:unread`, `is:starred`, `is:vip` and `account:`. What is typed becomes a chip, and `backspace` at the start of the field takes the last one away.
- Started in a folder, an account, Trash or Spam, it looks there. `cmd-shift-e` looks everywhere.
- **Mail that is not on this computer**: `enter` also asks the mail servers, for older mail and for what was deleted elsewhere. They are never asked while you type. What they find can be read and moved to the inbox; then it is mail like any other.
- Selecting all, archiving or deleting what was found means the mail, never Trash or Spam beside it, and never what is only on a server.

With 100,000 messages the search itself takes about 48 ms for one letter and 36 ms for a word; until the list is drawn it is about 0.2 seconds (`crates/app/tests/bench.sh`).

The last eight searches are offered again. They stay on this computer, and the `x` beside one forgets it. The query language is in `crates/core/src/search.rs`, asking the servers in `crates/mail/src/seek.rs`.

## An empty inbox

- **Unsubscribe** (`cmd-u`): at once for one conversation, after one question for several senders. Lists that support one-click are left without opening anything. For others the sender's page opens in your browser, or a message to them opens for you to send. Not offered in Spam or Trash, where answering only proves that somebody reads.
- **Newsletters** (`g n`): everybody who sends bulk mail, most mail first, with how much of it you read. From there: unsubscribe, archive what is there, or block.
- **Get to zero** (`shift-e`): archives what is older than a day, a week, a month, or everything. Starred mail, unread mail from people, and what nobody answered stay. One undo brings it all back.

A key is meant to show its effect in under 100 ms with 100,000 messages. "Show timings" in the palette shows how long each took.

## Later

- **Send later** (`cmd-shift-l` while writing): type `tomorrow morning singapore time`, `fri 9am PST`, `mon 8:30 madrid`, `9:00 UTC+5:30`. Both clocks and the difference on that day are shown before you press enter. What can mean several places (`CST`, `Mexico`) is a choice, and what is not understood gives nothing. This Mac sends it, so it has to be awake with Ugot open; up to 3 hours late it still goes out, after that you are asked.
- **Remind me if nobody replies** (`cmd-shift-h`, while writing or on a sent conversation): it comes back to the top of the inbox. Automatic answers do not count, and a bounce brings it back at once. `g r` lists what you are waiting for.
- **Their time** is on a person's card and below the recipients. It comes from the Date header of their last mail, until you set their city on the card.
- **Snippets** (Settings › Snippets): type `;` and the name, then Tab. `{first_name}` and the like are filled in; Ugot asks before it sends a message with one left.
- **Undo send** can be off or 5 to 30 seconds, in Settings › Mail.

None of this is open to AI apps: they can write drafts, not send, schedule or remind. The assistant in Ugot can prepare a reminder, which you confirm.

## People

Click a name or picture in a message for the card: address, what you wrote each other, files, a name of your own, a star (`is:vip` finds their mail, `with:ana@x.com` all mail with one person). Right click copies. All of it comes from the mail on this Mac; nothing is looked up, and names you give are never sent.

Bcc is shown for mail you sent. For older mail Ugot asks the server once; where that has no copy of it, the details say so.

While writing, `**bold**`, `_italic_`, `[text](https://…)`, `- `, `1. ` and `> ` are formatting. The mail goes out as HTML with the text, signs included, as the plain part.

## Ask your mail

`cmd-j` opens a chat about your mail that can also get things done: "archive all newsletters older than a week", "file everything from my bank in Money", "answer this: Thursday works". It can prepare archiving, deleting, folders and labels, snoozing, stars, read marks, spam, mute, messages, reminders, rules for a sender, blocking, unsubscribing, and names and groups of accounts.

For whole mailboxes ("organize my mail, delete things like AliExpress, keep what is from Acme in a folder") it looks at who writes to you and prepares one step for each folder and one for what to delete, in all accounts at once. Each account gets its own folder of that name.

Preparing changes nothing. A mail could try to give the model orders, so each step is a card with every conversation it touches. You can leave some out, and it happens only when you press the button (`cmd-enter` for all of them). Everything except unsubscribing can be undone, on the card or with `z`. Messages open as drafts for you to read and send.

"This" and "these" mean what is open or selected, shown above the field; the `x` beside it keeps it out. Questions, answers, prepared messages and the whole chat have a copy button, text can be selected with the mouse, and the up arrow brings back earlier questions. The chat is gone when Ugot quits.

The model can only hand over data (`crates/ai/src/prepare.rs`); `crates/app/src/views/asked.rs` carries it out.

## AI apps

Settings > AI apps has two switches, both off at first:

- **Let AI apps on this Mac use Ugot**: `list_accounts`, `list_threads`, `search_mail`, `read_thread`, `list_drafts`, `create_draft`, `update_draft`
- **Let them organize mail**: `organize_threads` (archive, delete, star, snooze, mark) and `set_account` (name and group)

Wherever a tool takes an account, it takes an address, a name or a group. You also choose which accounts they see. There is no tool that sends.

The "Connect" buttons add Ugot to Claude Code and Codex through their own commands, and to the Claude desktop app by adding an entry to `claude_desktop_config.json` (the old file stays beside it as `claude_desktop_config.before-ugot.json`). "Copy setup for another app" copies the usual `mcpServers` JSON.

## Appearance

Settings › Appearance has Shuffle's palettes and Ugot's own two, one for light and one for dark, following macOS or fixed. Six colors can be changed on top of a palette, and the size of everything set from 80 to 130%. The rest is derived in `crates/app/src/theme.rs`, which moves any text color that could not be read; a test checks every palette. Views take `px` from there, not from the kit, so that they follow the size.

The window opens where and as large as it was (`window.rs`), except with `--demo`.

## Scripts

Off until you turn them on in Settings › Scripts. Programs in `~/Library/Application Support/Ugot/actions` then appear in the right-click menu of a conversation and in the command palette. One runs only when picked, gets the conversations as JSON on standard input, and is stopped after 60 seconds. The first line it prints is shown. The folder's README (`crates/app/src/scripts/README.md`) explains the format and how to handle text written by strangers. `--demo` uses a temporary folder.

## Test

    ./check.sh test
    CARGO_TARGET_DIR=target/mail cargo test -p ugot-mail -p ugot-core     # needs node
    CARGO_TARGET_DIR=target/ai cargo test -p ugot-ai -p ugot-mcp
    ./check.sh build --features driver && python3 crates/app/tests/mailserver.py   # the real window against a local mail server
    python3 crates/app/tests/ask.py                                              # asking and doing, with a made-up model
    crates/app/tests/webview.sh                                                  # a hostile message must make no requests
    python3 crates/app/tests/status.py                                           # what the window says while servers are down
    python3 crates/app/tests/list.py                                             # tabs and selecting
    python3 crates/app/tests/people.py                                           # the card, copying, and writing; gives the clipboard back
    python3 crates/app/tests/sidebar.py                                          # groups, dragging, the narrow sidebar
    python3 crates/app/tests/folders.py                                         # folders and labels
    python3 crates/app/tests/palette.py                                          # the command palette and the unread filter
    python3 crates/app/tests/later.py                                            # send later, reminders, snippets, introductions
    python3 crates/app/tests/keys.py                                             # changing shortcuts, sets, import, and a restart
    python3 crates/app/tests/webkeys.py                                          # real key presses while an open mail has the keyboard; needs an idle Mac
    python3 crates/app/tests/zero.py                                             # unsubscribe, newsletters, an empty inbox
    python3 crates/app/tests/search.py                                           # the search: Trash, filters, keys, many at once, servers that work, are away or hang
    crates/app/tests/bench.sh                                                    # time from key to frame with 100,000 invented messages
    python3 crates/app/tests/window.py                                           # the window size survives a restart
    python3 crates/app/tests/onboarding.py imap                                  # adding an account; also pop, jmap
    python3 crates/app/tests/phone.py                                            # setting up a phone, with a program in its place
    python3 crates/app/tests/server.py                                          # Proton Mail on a server of one's own, with a made-up Bridge; also checks that nothing overflows

## Not there yet

iPhone app, cold outreach, and Outlook's Focused/Other split.

A paid hosted version is planned, for what a sleeping Mac cannot do: sending later, reminders, and the same state on several devices. The app stays free and open source.

## Contributing

Reports, ideas, translations and code are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[AGPL-3.0](LICENSE). Whoever changes Ugot and offers it to others, also as a service, shares the changes. Security: [SECURITY.md](SECURITY.md).

The airports come from [OurAirports](https://ourairports.com/data/), their time zones from [GeoNames](https://www.geonames.org) ([CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), changed), and the airlines from [Wikidata](https://www.wikidata.org).
