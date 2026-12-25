# Ugot Server

Proton Mail on your phone and all your computers, in Ugot or any other mail app.

Proton opens its mail to other apps only through [Proton Mail Bridge](https://proton.me/mail/bridge). Bridge runs on one computer, answers only that computer, and stops when it sleeps. Ugot Server runs Bridge on a machine that is always on, and puts a door in front of it: IMAP and SMTP with TLS, and a password for each device.

Needs a paid Proton plan with Proton Mail, and Docker on a machine that stays on. Not made by or connected with Proton. Running it for yourself is fine as we read Proton's terms, running it for others is not: see [PROTON.md](PROTON.md).

**Whoever runs the server can read the mail.** Bridge decrypts it there. Use a machine that is yours.

## Hosting it yourself

1. **Get it**, on the machine that stays on:

       git clone https://github.com/WizenPainter/ugot && cd ugot/server

2. **Say how devices reach it**, in a file named `.env`. Pick one:

   | | `.env` |
   | --- | --- |
   | At home over [Tailscale](https://tailscale.com) (nothing open to the internet) | `UGOT_HOST=` the machine's full name there, such as `box.tail1234.ts.net`, and the certificate settings below |
   | On a server with a domain | `UGOT_HOST=mail.example.com` and `UGOT_ACME_EMAIL=you@example.com` |

   For the first, Tailscale makes a certificate that apps trust. Run this in this folder, and again every two months:

       mkdir -p certs && tailscale cert --cert-file certs/tls.crt --key-file certs/tls.key box.tail1234.ts.net

   The server runs as user 10001, who has to be able to read them: `sudo chown 10001 certs/*`. Then add `UGOT_TLS_CERT=/certs/tls.crt` and `UGOT_TLS_KEY=/certs/tls.key` to `.env`. With the second, the server gets a certificate from Let's Encrypt and renews it. Port 443 has to be reachable for that, and 993 and 465 for the apps.

   Without either, the server makes its own certificate. Ugot accepts that only from a server on the same computer, so it is good for trying it out and no more.

3. **Start it.** The first time builds everything from source, which takes a while:

       docker compose up -d && docker compose logs

4. **Open `https://` and your host.** Enter the setup code from the log, choose an admin password, and sign in to Proton. Large mailboxes take hours to arrive; apps can be connected before that.

5. **Make a password for each device** on that page. In Ugot, choose Proton Mail, then "On a server", and type the host, your Proton address and that password. By hand: IMAP on port 993 and SMTP on port 465, both TLS, user name is the address.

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
| `UGOT_BIND`, `UGOT_WEB_PORT`, `UGOT_IMAP_PORT`, `UGOT_SMTP_PORT`, `UGOT_SETUP_URL` | Another address or other ports. Set `UGOT_SETUP_URL` too if the page is not at `https://` and the host |
| `UGOT_MEMORY=1500m` with `UGOT_SMALL=1` | For small machines: Bridge fetches with 2 connections instead of 32 and aims at 800 MB instead of 2 GB. Slower |

- **Traefik or Dokploy**: send the domain to port 8443 with the two proxy settings. IMAP and SMTP do not go through the proxy: publish 993 and 465, and give the server the same certificate as files, for example with [traefik-certs-dumper](https://github.com/ldez/traefik-certs-dumper).

## Looking after it

- **Update**: `git pull && docker compose up -d --build`. The version of Bridge is fixed in the `Dockerfile`. Bridge does not update itself here; the page says when a newer one is out or when Proton refuses this one.
- **Backup**: none needed. All mail is at Proton. If the server is lost, set up a new one and sign in again. To move it instead, stop it and copy both volumes.
- **Forgotten admin password**: `docker compose exec ugot ugot-server reset-admin && docker compose restart`, then use the new setup code.
- **A lost phone**: remove the device on the page. Its open connections end at once.
- **Leaving**: "Delete everything" on the page signs out at Proton and empties both volumes. If the server is gone already, end its session in Proton's settings, under Security and privacy.
- **Trouble**: `docker compose logs`. Bridge's own log is in `/data/share/protonmail/bridge-v3/logs`. It can hold addresses, so look before you share it.

## What it can see, and what protects it

- **Your mail**, decrypted while Bridge and your apps use it. Bridge encrypts the messages it stores and its vault with the keys to your account. It does **not** encrypt its database beside them, in the volume `data`: senders, recipients, subjects, dates and folders can be read there by whoever has the disk.
- **The key to that vault** is in the volume `keys`, in a `pass` store whose GPG key has no passphrase, because nobody is there to type one after a restart. So whoever has `data` sees who writes to you about what, and **whoever has both volumes has your mail**. Use full disk encryption on the machine, and never back up both to one place you do not trust.
- **Your Proton password** goes to Bridge and is neither stored nor logged by Ugot Server. The two-factor code and mailbox password neither. Bridge keeps what it needs to stay signed in.
- **Device and admin passwords** are stored only as argon2 hashes.
- **Bridge's own password** never leaves the container.
- **The log** has no passwords, no mail and no mail addresses. It has the network address of who is refused, and of who opens the setup page.

The container runs as an ordinary user without any capability, with a read-only file system. The gateway understands only the few commands before the sign-in, with limits on size, time and connections. After it, it copies bytes.

## Limits

- One Proton account for each server, with all its addresses.
- No security keys (FIDO2) as the only second factor. An authenticator app works.
- After 10 failed sign-ins an address has to wait 15 minutes. With Docker Desktop, all devices seem to have the same address, so one device with an old password can lock out the others for that time. Connections that are open stay.
- Memory: see the measured numbers in [HOSTED.md](HOSTED.md). Fetching a large mailbox for the first time takes the most. The container may use up to 3 GB.
- Everything Bridge cannot do, this cannot do either.

## For Ugot

`https://HOST/.well-known/ugot-server.json` says where everything is:

    {"ugot_server":1,"imap":{"host":"…","port":993},"smtp":{"host":"…","port":465},"setup":"https://…"}

`/healthz` answers 200 when Bridge is running.

## Working on it

    cargo +1.100.1 test
    cargo +1.100.1 build --examples --bins && python3 tests/e2e.py    # everything against a made-up Bridge
    python3 tests/image.py                                            # the image with the real Bridge, without signing in

This folder is a crate of its own, so nothing here is built with the app. `src/imap.rs` and `src/smtp.rs` are the part strangers can reach. Bridge is controlled over the gRPC interface of its own window (`proto/bridge.proto`, cut from Bridge's); check it when changing the version of Bridge.

AGPL-3.0, like Ugot. Bridge is GPL-3.0-or-later, built unchanged from [its source](https://github.com/ProtonMail/proton-bridge); its licence is in the image under `/usr/share/doc/proton-bridge`.
