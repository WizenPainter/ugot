"""Writes the pages of the website that compare Ugot with other apps, the page for Linux, and the map for search engines.
Run it from the top of the repository after changing a fact here. Facts about others come from their own sites, read on CHECKED."""
import html, json, os
CHECKED = "24 December 2026"
SITE = "https://ugotmai.co"
OUT = os.path.join(os.path.dirname(__file__), "..", "site")
CSS = """@font-face{font-family:Grotesk;src:url(/grotesk.woff2) format("woff2");font-weight:300 900;font-display:swap}
*{box-sizing:border-box}body{margin:0;background:#fff;color:#1c1713;font:18px/1.6 Grotesk,system-ui,sans-serif}main{max-width:46em;margin:0 auto;padding:40px 24px 96px}
h1{font-size:clamp(36px,6vw,58px);line-height:1.02;letter-spacing:-.04em;margin:36px 0 16px;text-wrap:balance}h2{font-size:27px;line-height:1.2;letter-spacing:-.02em;margin:48px 0 10px}p{margin:0 0 14px}a{color:inherit;text-underline-offset:4px}
.lead{font-size:21px;line-height:1.45}.wide{overflow-x:auto}table{border-collapse:collapse;width:100%;font-size:17px;line-height:1.4}th,td{text-align:left;vertical-align:top;padding:12px 14px 12px 0;border-bottom:1.5px solid #e6e1dc}thead th{font-size:19px}tbody th{font-weight:600;color:#5d544d;width:26%}
.btn{display:inline-flex;align-items:center;min-height:54px;padding:0 28px;border-radius:14px;background:#1c1713;color:#fff;font-weight:700;text-decoration:none;margin:10px 18px 10px 0}.small{color:#5d544d;font-size:16px}pre{background:#1c1713;color:#fff;border-radius:14px;padding:16px 18px;overflow-x:auto;font:14px/1.7 ui-monospace,Menlo,monospace}:focus-visible{outline:3px solid #ee4b2b;outline-offset:3px}"""
UGOT = {"Price": "Free", "Accounts": "Gmail, Outlook, Hotmail, Microsoft 365 and any provider with IMAP, together in one inbox", "Systems": "Mac. Windows and Linux in beta. No phone app yet",
        "Source code": "Open, under the AGPL-3.0", "Where your mail is": "In an encrypted database on your computer. There is no Ugot server", "AI": "Optional, with your own key or a model on your computer. It prepares changes that you confirm, and cannot send"}
PAGES = {
 "superhuman-alternative": dict(name="Superhuman", title="A free, open source Superhuman alternative", desc="Ugot is a free, open source, keyboard-driven email app for Mac, with Windows and Linux in beta. How it compares with Superhuman Mail, including what it lacks.",
  lead="Ugot is a free, open source email app that you drive from the keyboard, as you would Superhuman. It has a ready set of Superhuman's shortcuts, works with any IMAP account, and keeps your mail on your own computer.",
  them={"Price": "From $25 a month per person, billed yearly. Business is $33", "Accounts": "“Built for teams that use Gmail or Outlook”", "Source code": "We found none published", "AI": "Built in. Auto Drafts and Ask AI come with Business"},
  src="https://superhuman.com/plans/mail", why=["You want the speed and the keys without a subscription.", "You have mail at your own domain or another provider with IMAP, beside Gmail and Outlook.", "You want to read the code, or pick the AI company yourself, or use none."],
  why_not=["You need a phone app today. Ugot has none yet.", "You want an app built for teams. Ugot is for one person.", "You need mail sent later while your computer is off. In Ugot your computer sends it, so it must be awake."]),
 "spark-alternative": dict(name="Spark", title="An open source Spark alternative for the desktop", desc="Ugot is a free, open source email app for Mac, with Windows and Linux in beta. How it compares with Spark Mail by Readdle, and when Spark is the better choice.",
  lead="Ugot is a free, open source email app for the desktop. Like Spark it puts all your accounts in one inbox. Unlike Spark its code is public, it runs on Linux, and AI works with your own key instead of a paid plan.",
  them={"Price": "Free. Plus is $10 a month or $99 a year, Pro $20 or $199", "Accounts": "Unlimited accounts, also in the free plan", "Systems": "Mac, Windows, iPhone, iPad and Android", "Source code": "We found none published", "AI": "Spark +AI in the paid plans, off until you turn it on"},
  src="https://sparkmailapp.com/pricing", why=["You want an app whose code anybody can check.", "You use Linux.", "You already pay for an AI service, or run a model yourself, and want to use that."],
  why_not=["You need the same app on a phone. Spark has one, Ugot does not yet.", "You want an app that has been around for years. Ugot is new."]),
 "mimestream-alternative": dict(name="Mimestream", title="A Mimestream alternative for more than Gmail", desc="Ugot is a free, open source native email app for Mac that works with Gmail, Outlook and any IMAP account. How it compares with Mimestream.",
  lead="Ugot is a native Mac email app like Mimestream, but for every account and not only Gmail. It is free and open source.",
  them={"Price": "$4.99 a month or $49.99 a year, after 14 days free", "Accounts": "Gmail, through Gmail's own interface", "Systems": "Mac, macOS 12 or later. A beta for iPhone and iPad", "Source code": "We found none published", "Where your mail is": "On your device, with a direct connection to Gmail", "AI": "None mentioned on its home and price pages"},
  src="https://mimestream.com/pricing", why=["You have Outlook, Hotmail or your own domain beside Gmail.", "You want to do everything from the keyboard, with a command palette.", "You want open source, or an app for Windows or Linux too."],
  why_not=["You only use Gmail and want it to work through Gmail's own interface. Ugot connects over IMAP with an app password.", "You prefer an app that looks exactly like Apple's own."]),
}
LINUX = ("linux-email-client", "A fast, native email client for Linux and Omarchy", "Ugot is an open source email app for Linux, written in Rust, with a pacman package for Arch and Omarchy. In beta.", """<p class="lead">Ugot is a free, open source email app for Linux, written in Rust and drawn on the graphics card. You drive it from the keyboard, and it runs natively on Wayland and X11. It is in beta.</p>
<p><a class="btn" href="https://github.com/WizenPainter/ugot/releases/tag/desktop-VERSION">Get the beta</a><a href="https://github.com/WizenPainter/ugot">Read the source</a></p>
<h2>Install it on Arch or Omarchy</h2><p>Download the package, then:</p><pre tabindex="0">sudo pacman -U ugot-bin-VERSION-1-x86_64.pkg.tar.zst</pre>
<h2>Install it on other systems</h2><p>For 64-bit x86 with glibc 2.35 or later, such as Ubuntu 22.04. Unpack the download and run <b>./install.sh</b> in it. Ugot needs WebKitGTK 4.1 to show messages and a keyring such as gnome-keyring for your passwords. It tells you if one is missing.</p>
<h2>What works</h2><p>Gmail, Outlook, Hotmail, Microsoft 365 and any provider with IMAP, in one inbox. A command palette, shortcuts you can change, snooze, reminders, send later, folders and labels, search, themes, and AI with your own key or a local model if you want it.</p>
<h2>What to expect from the beta</h2><p>We test it automatically on Arch and Ubuntu 24.04. It has not been tried on many real computers yet, and it does not update itself. Please <a href="https://github.com/WizenPainter/ugot/issues">tell us</a> what does not work.</p>
<h2>Try it without an account</h2><pre tabindex="0">ugot --demo</pre>""")
def page(slug, title, desc, body, data=None):
    e = html.escape
    ld = f'<script type="application/ld+json">{json.dumps(data, ensure_ascii=False).replace("<", chr(92) + "u003c")}</script>\n' if data else ""
    open(f"{OUT}/{slug}.html", "w").write(f"""<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>{e(title)} – Ugot</title><meta name="description" content="{e(desc)}"><link rel="canonical" href="{SITE}/{slug}">
<link rel="icon" href="/favicon.svg" type="image/svg+xml"><meta property="og:title" content="{e(title)}"><meta property="og:description" content="{e(desc)}"><meta property="og:image" content="{SITE}/og.jpg"><meta property="og:url" content="{SITE}/{slug}"><meta property="og:type" content="article"><meta name="twitter:card" content="summary_large_image">
{ld}<style>{CSS}</style></head><body><main><p><a href="/">Ugot</a></p><h1>{e(title)}</h1>
{body}
</main></body></html>
""")
version = next(l.split('"')[1] for l in open(f"{OUT}/../Cargo.toml") if l.startswith("version"))
for slug, p in PAGES.items():
    e, n = html.escape, p["name"]
    rows = "".join(f"<tr><th scope=row>{k}</th><td>{e(v)}</td><td>{e(p['them'][k])}</td></tr>" for k, v in UGOT.items() if k in p['them'])
    li = lambda a: "<ul>" + "".join(f"<li>{e(x)}</li>" for x in a) + "</ul>"
    others = " · ".join(f'<a href="/{s}">{q["name"]}</a>' for s, q in PAGES.items() if s != slug)
    page(slug, p["title"], p["desc"], f"""<p class="lead">{e(p['lead'])}</p>
<p><a class="btn" href="/#plans">Download Ugot</a><a href="https://github.com/WizenPainter/ugot">Read the source</a></p>
<h2>Ugot and {n} side by side</h2><div class="wide" tabindex="0" role="region" aria-label="Comparison"><table><thead><tr><td></td><th scope=col>Ugot</th><th scope=col>{n}</th></tr></thead><tbody>{rows}</tbody></table></div>
<p class="small">What we say about {n} is from <a href="{p['src']}">its own site</a>, read on {CHECKED}. Prices are in US dollars. Something out of date? <a href="https://github.com/WizenPainter/ugot/issues">Tell us</a>.</p>
<h2>Choose Ugot if</h2>{li(p['why'])}<h2>Choose {n} if</h2>{li(p['why_not'])}
<p class="small">Compare Ugot with {others}. {n} is a trademark of its owner, who has nothing to do with Ugot.</p>""")
s, t, d, b = LINUX
page(s, t, d, b.replace("VERSION", version))
urls = ["", *PAGES, s, "privacy", "support"]
open(f"{OUT}/sitemap.xml", "w").write('<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n' + "".join(f"<url><loc>{SITE}/{u}</loc></url>\n" for u in urls) + "</urlset>\n")
open(f"{OUT}/robots.txt", "w").write(f"User-agent: *\nAllow: /\nDisallow: /api/\n\nSitemap: {SITE}/sitemap.xml\n")
open(f"{OUT}/404.html", "w").write(f'<!DOCTYPE html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width"><meta name="robots" content="noindex"><title>Not found – Ugot</title><style>{CSS}</style><main><p><a href="/">Ugot</a></p><h1>No mail here.</h1><p>This page does not exist. <a href="/">Go to the front page</a>.</p></main></html>\n')
open(f"{OUT}/llms.txt", "w").write(f"""# Ugot

> Ugot is a free, open source email client for macOS, with Windows and Linux in beta. It is a native app written in Rust, driven from the keyboard, that puts Gmail, Outlook, Hotmail, Microsoft 365 and any IMAP account in one inbox. Mail is stored encrypted on the user's computer; there is no Ugot account or server.

- Newest version: {version}. License: AGPL-3.0. Price: free.
- Systems: macOS 13 or later (Apple silicon and Intel); Windows 10 or later, 64-bit (beta); Linux x86_64 with glibc 2.35 or later, with a package for Arch and Omarchy (beta). No phone app yet.
- AI is optional and uses the user's own key (Claude, ChatGPT, Gemini and others) or a local model. "Ask your mail" answers questions and prepares changes such as archiving, deleting, filing and drafting. The user confirms every change. It cannot send mail.
- Has an MCP server, off by default, for apps such as Claude and Codex.
- Limits: Gmail needs an app password. Send later and reminders need the computer to be awake with Ugot open. Proton Mail is untested.
- Ugot Cloud, a paid hosted service for sending later and syncing devices, is planned and does not exist yet.

## Pages

- [Home and downloads]({SITE}/): features, speed measurements, questions
""" + "".join(f"- [{p['title']}]({SITE}/{k}): {p['desc']}\n" for k, p in PAGES.items()) + f"""- [{t}]({SITE}/{s}): {d}
- [Privacy]({SITE}/privacy): what leaves the computer and who receives it
- [Source code](https://github.com/WizenPainter/ugot): README with full documentation
""")
