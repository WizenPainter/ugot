# May Proton Mail Bridge run on a server?

Read on 25 December 2026. Proton's terms were last modified on 14 December 2026. This is our reading, not legal advice.

| Who runs it | Our reading |
| --- | --- |
| **You, for your own account**, at home or on a server you rent | Nothing we found forbids it. Proton does not offer or support it either |
| **Us, for customers** | **Forbidden without Proton's written consent.** Do not sell it before we have that |

## What Proton says

From the [terms of service](https://proton.me/legal/terms), section 2, the list of unauthorized activities:

- "Sharing your Account or login credentials with any other person or entity, except where such sharing is expressly permitted under your subscription plan or has been otherwise authorized in writing by the Company" (clause 2.6)
- "Reselling, sublicensing, or otherwise making the Services available to any third party, except where expressly permitted under your subscription plan or authorized in writing by the Company" (clause 2.7)
- Automated access is allowed as long as its traffic "remains indistinguishable from the standard client behavior of human users". Proton may block what "deviates significantly from normal usage patterns" (clause 2.10 and the paragraph on it)
- Accounts found doing any of this "will be immediately suspended or restricted accordingly"

About Bridge:

- It needs [a paid plan that includes Proton Mail](https://proton.me/mail/bridge).
- Proton describes it as a desktop application, reachable [only from the same device](https://proton.me/support/why-you-need-bridge), and [not available on mobile devices](https://proton.me/support/imap-smtp-and-pop3-setup).
- It may hold [any number of paid accounts](https://proton.me/support/protonmail-bridge-install).
- Sending has [limits](https://proton.me/support/email-sending-limits): at most 100 recipients a message, and on paid plans a rate that depends on the account's reputation.

About its code:

- [Its licence](https://github.com/ProtonMail/proton-bridge/blob/v3.27.3/COPYING_NOTES.md) is GPL 3 or later. Running, building and passing it on is allowed, also on a server and for money, if the source comes with it. That covers the program, not Proton's service.
- [It can be built without a window](https://github.com/ProtonMail/proton-bridge/blob/v3.27.3/BUILDS.md) and started with `--noninteractive` or `--cli`. `--grpc` starts the interface that its own window uses. That one is in the code but not documented for others, so it can change with any version.
- On Linux it keeps its key in a Secret Service or in `pass`. If neither works, it stores its secrets **unencrypted** and only sends an event. Ugot Server refuses sign-ins then.

## Hosting it yourself

The password goes from you to Proton's own program on your own machine, and nobody else gets the service. We see no conflict with the clauses above.

Not clear:

- A rented server belongs to a hosting company. We read that as your computer, not as sharing, but the terms do not say.
- Proton could see a sign-in from a data centre as unusual, ask for a check, or block it. The terms allow that.
- Giving a relative a device password for your account is sharing your account.

## Us hosting it for others

- The customer would type their Proton password into a page we run. That is sharing credentials with another entity (2.6). That we do not store it changes little.
- A paid service whose content is access to Proton Mail is close to "making the Services available to any third party" (2.7).
- The risk is the customer's: it is their account that would be suspended.
- Many accounts signing in from a few addresses of one data centre is what abuse looks like (2.10).
- Mail would lie decrypted on our servers, which is what people choose Proton to avoid.

So it needs a written yes from Proton. Until then we can offer the software, help with setting it up, and hosting for other providers.

What to ask Proton: may we run one unmodified Bridge per customer, for customers who sign in themselves; under which conditions; and would they rather offer us an API?
