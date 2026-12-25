# Running it for paying customers

What is still missing if we host Ugot Server as a paid service. It belongs to the plan in the launch kit (`CLOUD.md`): one price, $8 a month or $80 a year, after a waitlist, beginning with sync.

**Not for Proton without its written consent.** Its terms forbid sharing credentials with others and making its services available to third parties, and it is the customer's account that would be suspended. See [PROTON.md](PROTON.md). Everything below assumes that consent, or another provider with the same need.

## It changes the plan's order

`CLOUD.md` starts with sync because that needs no mail passwords on our server. This service is the opposite: the server holds a live sign-in to the whole mailbox and decrypts it. So it should come last, on machines of its own, never on the VPS that also runs clients' sites.

## What has to be built

| Part | What it means here |
| --- | --- |
| One container per customer | Never two people in one. Better a small virtual machine each, since a hole in the kernel reaches all containers of a machine |
| Provisioning | A service that makes a container, its two volumes and its name when somebody pays, and deletes them when they leave. It must not be able to read the volumes |
| Names and certificates | `NAME.example.com` for each customer. IMAP and SMTP on 993 and 465 have to be told apart by the name in the TLS handshake (SNI), so a TCP proxy in front that passes TLS through. The gateway then needs the PROXY protocol, or it counts everybody's failed sign-ins as one address |
| The setup page | Sign-in with the customer's Ugot account instead of a code in the log |
| Keys | The key of the vault must not lie beside the data. Either the customer unlocks after each restart, or a key service hands it out and records each time. The first is safer and means downtime after updates |
| Billing | Stripe Checkout and customer portal. Stop the container some days after a failed payment, delete it after a longer, announced time |
| Updates | Proton can refuse old versions of Bridge at any time. New images within days, tried on a few first, with a way back |
| Watching | Is each Bridge signed in and in sync, without reading mail or addresses |
| Backups | None of mail: it is at Proton. Of who has which container, yes, kept elsewhere and restored once as a test |
| Support | Rules for never asking for or seeing a password, and no way in to a customer's container without their consent |

## On paper

- **Terms and privacy page**: say plainly that mail is decrypted on our server and that this gives up what Proton's encryption promises. Today's page says there is no Ugot server.
- **Data protection**: we would process mail for customers. That needs a processing agreement, a list of companies used, a choice of region, and deleting on request.
- **A plan for a break-in**: who decides, stop all containers, tell customers to end the session in Proton's settings, tell the authority within 72 hours where the GDPR applies, publish what happened. Practise it once.
- **An outside security review** before the first customer.

## What one customer takes

Measured on 25 December 2026 with Bridge 3.27.3 in Docker Desktop on an Apple silicon Mac, **without anybody signed in**:

| | |
| --- | --- |
| Image, shared by all containers of a machine | 164 MB (arm64) |
| Memory of the container | 37 MB |
| Its processes | Bridge 43 MB, gateway 28 MB, gpg-agent 3 MB, with memory they share counted in each |
| Disk of a new server | about 0.2 MB |
| From start to healthy | 6 to 7 seconds |

**Not measured**, because it needs a real account: memory and disk with a mailbox, during the first fetch and after it, processor time, and traffic. From Bridge's code (`internal/services/syncservice/limits.go`): it plans up to 2 GB for the first fetch, or half of the whole machine's memory if that is less, and does not see the container's limit. With `UGOT_SMALL=1` it plans 800 MB. It keeps a copy of all mail on disk, so expect about the size of the mailbox.

So plan with 3 GB of memory for each customer who is fetching a mailbox, and measure with real ones before deciding how many share a machine. The first fetch should be queued, a few at a time.

At $8 about $7.20 is left after Stripe. Whether that pays for a customer's memory, disk, support and a merchant of record cannot be said before those measurements. A higher price than for sync alone is likely.

## Order

1. Ask Proton.
2. Measure with real mailboxes of different sizes, self-hosted, for a month.
3. A private test with people who know the risk, free of charge.
4. Review, terms, plan for a break-in.
5. Sell.
