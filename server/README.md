# Ugot Server

Proton Mail on your phone and all your computers, in Ugot or any other mail app.

Proton opens its mail to other apps only through [Proton Mail Bridge](https://proton.me/mail/bridge). Bridge runs on one computer, answers only that computer, and stops when it sleeps. Ugot Server runs Bridge on a machine that is always on, and puts a door in front of it: IMAP and SMTP with TLS, and a password for each device.

Needs a paid Proton plan with Proton Mail, and Docker on a machine that stays on. Not made by or connected with Proton. Running it for yourself is fine as we read Proton's terms, running it for others is not: see [PROTON.md](PROTON.md).

**Whoever runs the server can read the mail.** Bridge decrypts it there. Use a machine that is yours.

## Hosting it yourself

1. **Decide how your devices reach it.** Either sign this machine and your devices in to [Tailscale](https://tailscale.com), and switch on MagicDNS and HTTPS certificates in [its settings](https://login.tailscale.com/admin/dns). Or point a domain to this machine and open the ports 443, 993 and 465.

2. **Set it up**, on the machine that stays on:

       git clone https://github.com/WizenPainter/ugot && cd ugot/server
       ./setup.sh                     # over Tailscale
       ./setup.sh mail.example.com    # or with a domain

   It asks nothing. It finds the name, gets a certificate that apps trust and keeps it new, builds everything from source, which takes a while the first time, and prints a link and a QR code. If something else on the machine has one of the ports, it takes the next free one and puts it into the link. Only with a domain it needs port 443 itself, because Let's Encrypt asks there.

   Over Tailscale, the server answers only at the machine's address there. With a domain it answers at every address, so the internet reaches it. Docker opens ports past a firewall such as ufw, so `UGOT_BIND` in `.env` decides this, not the firewall.

3. **Give the link to Ugot**: add an account, choose Proton Mail, then "On a server", and paste it. Sign in to Proton there. Ugot leads through Proton's check for people, the two-factor code and the mailbox password if there are any. You never see a password for the device. Large mailboxes take hours to arrive; mail can be read before that.

4. **More devices**: in Ugot, "Set up your phone" sends the account along with a password of its own. For another computer, open Settings, Accounts, Devices, choose "Add a device", and enter the server's name and the code there.

The link works once and within an hour, and the first link until somebody has used it. `./setup.sh link` prints a new one. Whoever has it can read the mail and manage the server, so treat it like a key.

### Without the script

Write `.env` yourself, then run `docker compose up -d && docker compose logs`. The log has the link and the setup code.

| | `.env` |
| --- | --- |
| Over Tailscale | `UGOT_HOST=` the machine's full name there, `UGOT_BIND=` what `tailscale ip -4` says, `UGOT_TLS_CERT=/certs/tls.crt` and `UGOT_TLS_KEY=/certs/tls.key`. `tailscale cert` makes the two files, in `certs`. User 10001 has to be able to read them |
| With a domain | `UGOT_HOST=mail.example.com`, `UGOT_BIND=0.0.0.0` and `UGOT_ACME=1`. The certificate comes from Let's Encrypt, whose terms this accepts |

Without `UGOT_BIND` nothing starts: whether the internet reaches the server is a choice. With a Tailscale address, Docker may be up before Tailscale after a restart of the machine. It then finds no such address, and does not try again. The script adds a line to your crontab for that, `./setup.sh boot`, which waits for Tailscale and starts the server. To keep it off for good, use `docker compose down`, not `stop`.

Without a certificate, the server makes its own. Ugot accepts that only from a server on the same computer, so it is good for trying it out and no more.

### Another mail app, or an older Ugot

Open `https://` and your host in a browser. Sign in with the admin password, or with a code from Ugot: Settings, Accounts, Devices, "Add a device", with "It may also manage the server". Whoever sets everything up on this page instead of in Ugot enters the setup code and chooses an admin password.

Under "For another mail app", the page makes a password for a device. IMAP is on port 993 and SMTP on port 465, both TLS, and the user name is the Proton address.

### Trying it on your own computer

Nobody else can reach it like this. `.env`:

    UGOT_HOST=localhost
    UGOT_BIND=127.0.0.1
    UGOT_SMALL=1

Then `docker compose up`, open <https://localhost>, and accept the browser's warning about the certificate. When you are done, choose "Delete everything" on the page, then press ctrl-c and run `docker compose down -v`.

## Other settings

All go in `.env`.

| | |
| --- | --- |
| `UGOT_TLS_CERT`, `UGOT_TLS_KEY`, `UGOT_CERTS` | Your own certificate: `UGOT_CERTS` is the folder on the machine, the other two are paths under `/certs`. User 10001 must be able to read them. New files are used within a minute |
| `UGOT_WEB_PLAIN=1`, `UGOT_TRUST_PROXY=1` | The setup page is plain HTTP on port 8443 for a proxy that does TLS and sends `X-Forwarded-For`. Never open that port to the internet then |
| `UGOT_BIND` | The address of this machine where the server answers, or `0.0.0.0` for all of them. Has to be there |
| `UGOT_WEB_PORT`, `UGOT_IMAP_PORT`, `UGOT_SMTP_PORT` | Other ports than 443, 993 and 465. Change them before the first device, because devices keep the ones they know. The page can be at any port: the server tells Ugot by IMAP ID, and Ugot also looks at 443, 8443 to 8450 and 9443 |
| `UGOT_SETUP_URL` | If the page is not at `https://`, the host and `UGOT_WEB_PORT`, as behind a proxy. The server answers to no other name than this one and `UGOT_HOST` |
| `UGOT_ACME_EMAIL` | With `UGOT_ACME`: where Let's Encrypt writes if something is wrong with the certificate |
| `UGOT_MEMORY=1500m` with `UGOT_SMALL=1` | For small machines: Bridge fetches with 2 connections instead of 32 and aims at 800 MB instead of 2 GB. Slower. The script sets both below 3.5 GB of memory |

- **Traefik or Dokploy**: send the domain to port 8443 with the two proxy settings. IMAP and SMTP do not go through the proxy: publish 993 and 465, and give the server the same certificate as files, for example with [traefik-certs-dumper](https://github.com/ldez/traefik-certs-dumper).

## Looking after it

- **Update**: `git pull && ./setup.sh`, or `docker compose up -d --build` without the script. The sign-in to Proton, the devices and the mail stay: they are in the two volumes. The version of Bridge is fixed in the `Dockerfile`. Bridge does not update itself here; the page says when a newer one is out or when Proton refuses this one.
- **Update from a version without `./setup.sh`, or without `UGOT_BIND`**: such a server was open at every address of the machine. After `git pull`, add `UGOT_BIND` to `.env` as above and run `./setup.sh`. It keeps your ports, the sign-in to Proton and the device passwords. Then let one Ugot manage it: `./setup.sh link`, and paste the link in Ugot under Settings, Accounts, Devices.
- **Backup**: none needed. All mail is at Proton. If the server is lost, set up a new one and sign in again. To move it instead, stop it and copy both volumes.
- **No device left that manages it, or a forgotten admin password**: `./setup.sh link` lets a new Ugot in. `docker compose exec ugot ugot-server reset-admin` takes the server away from everybody who managed it, at once, and puts a new setup code into its log. All devices stay and keep getting mail, also one that you do not know, so look through them afterwards.
- **A lost phone**: remove it in Ugot, under Settings, Accounts, Devices, or on the page. Its open connections end at once. If it could manage the server, all open codes end too, and everybody is signed out of the page. It may have let others in before, so look for devices that you do not know.
- **Leaving**: "Delete everything" on the page signs out at Proton and empties both volumes. If the server is gone already, end its session in Proton's settings, under Security and privacy.
- **Trouble**: `docker compose logs`. Bridge's own log is in `/data/share/protonmail/bridge-v3/logs`. It can hold addresses, so look before you share it.

## What it can see, and what protects it

- **Your mail**, decrypted while Bridge and your apps use it. Bridge encrypts the messages it stores and its vault with the keys to your account. It does **not** encrypt its database beside them, in the volume `data`: senders, recipients, subjects, dates and folders can be read there by whoever has the disk.
- **The key to that vault** is in the volume `keys`, in a `pass` store whose GPG key has no passphrase, because nobody is there to type one after a restart. So whoever has `data` sees who writes to you about what, and **whoever has both volumes has your mail**. Use full disk encryption on the machine, and never back up both to one place you do not trust.
- **Your Proton password** goes from Ugot or the page to this server over TLS, and there to Bridge. It is neither stored nor logged by Ugot or Ugot Server. The two-factor code and mailbox password neither. Bridge keeps what it needs to stay signed in.
- **Device and admin passwords** are stored only as argon2 hashes, and keys that manage the server and codes only as SHA-256, which is enough because they are random. A key that was never used is forgotten after a day.
- **A device that manages the server** can sign it out of Proton, add and remove devices, and so read the mail. Its key is not the password for mail: a phone set up from Ugot has only the password.
- **Bridge's own password** never leaves the container.
- **The log** has no passwords, no mail and no mail addresses. It has the network address of who is refused, and of who opens the setup page.

The container runs as an ordinary user without any capability, with a read-only file system. The gateway understands only the few commands before the sign-in, with limits on size, time and connections. After it, it copies bytes.

## Limits

- One Proton account for each server, with all its addresses.
- No security keys (FIDO2) as the only second factor. An authenticator app works.
- After 10 failed sign-ins an address has to wait 15 minutes. The right key or the right password of a device is let in all the same, so one device with an old password does not lock out the others. Codes and the admin password have to wait.
- Memory: about 140 MB once a mailbox is there. Fetching a large mailbox for the first time takes the most. The container may use up to 3 GB.
- Everything Bridge cannot do, this cannot do either.

## For Ugot

`https://HOST/.well-known/ugot-server.json` says where everything is:

    {"ugot_server":1,"imap":{"host":"…","port":993},"smtp":{"host":"…","port":465},"setup":"https://…","api":[1],"owned":true}

`api` lists the versions of the interface under `/api/v1` that Ugot uses instead of the page. `src/api.rs` describes it. A server without `api` is an older one, and Ugot then asks for a device password as before.

`/healthz` answers 200 when Bridge is running.

## Working on it

    cargo +1.100.1 test
    cargo +1.100.1 build --examples --bins && python3 tests/e2e.py    # everything against a made-up Bridge
    python3 tests/setup.py                                            # setup.sh with made-up commands
    python3 tests/image.py                                            # the image with the real Bridge, without signing in

This folder is a crate of its own, so nothing here is built with the app. `src/imap.rs`, `src/smtp.rs`, `src/web.rs` and `src/api.rs` are the part strangers can reach. Bridge is controlled over the gRPC interface of its own window (`proto/bridge.proto`, cut from Bridge's); check it when changing the version of Bridge.

AGPL-3.0, like Ugot. Bridge is GPL-3.0-or-later, built unchanged from [its source](https://github.com/ProtonMail/proton-bridge); its licence is in the image under `/usr/share/doc/proton-bridge`.
