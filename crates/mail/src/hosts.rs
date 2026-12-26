//! Companies that run mailboxes: where their servers are and what a mail app needs from the user first.
//! Everyone else is found by `discover`. The servers here answered, with a valid certificate, on 25 December 2026.

use ugot_core::{lang::mark, Endpoint, Protocol, Security, ServerSettings};

/// What to do, the button, and the page it opens. The last two may be empty.
pub type Step = (&'static str, &'static str, &'static str);
/// A rule of the company that costs its customers a step or more: what it says, with the company as {name}, and its own page
/// about it. Only what that page said on 25 December 2026. Both are empty where there is no such rule, or none that was found.
pub type Policy = (&'static str, &'static str);

/// Which name the servers want.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum User { Address, /// What stands before the "@".
    Name, /// The name to receive, the address to send.
    NameToReceive }

/// What goes into the password field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Secret { /// The one for the website.
    Normal, /// One made for mail apps, always.
    App, /// The same under its Chinese name.
    Code, /// One made for mail apps when two-step verification is on.
    Either, /// What Proton Mail Bridge shows.
    Bridge }

pub struct Host {
    pub name: &'static str,
    /// Addresses it gives out. One that ends in a dot is the start of many: "yahoo." is yahoo.es too.
    pub domains: &'static [&'static str],
    /// How the servers that receive mail for its customers' own domains end.
    pub mx: &'static [&'static str],
    pub incoming: (&'static str, u16),
    pub outgoing: (&'static str, u16),
    pub user: User, pub secret: Secret,
    pub steps: &'static [Step],
    pub policy: Policy,
    /// Its own page about mail apps, or empty.
    pub help: &'static str,
    /// Something that often stands in the way, said when a sign-in is refused.
    pub hint: &'static str,
    /// Where most of its users read, as in "zh-Hans pt-BR". It is offered first there.
    pub home: &'static str,
    /// Why no other mail app can open these mailboxes. Then there are no servers.
    pub closed: &'static str,
}

const HOST: Host = Host { name: "", domains: &[], mx: &[], incoming: ("", 993), outgoing: ("", 465), user: User::Address, secret: Secret::Normal, steps: &[], policy: ("", ""), help: "", hint: "", home: "", closed: "" };

const fn imap(url: &'static str) -> Step { (mark("Turn on IMAP in the settings of its webmail"), mark("Open webmail"), url) }
const fn two(url: &'static str) -> Step { (mark("Turn on two-step verification, if it is off"), mark("Open security"), url) }
const fn app(url: &'static str) -> Step { (mark("Create an app password"), mark("Create app password"), url) }
/// Chinese providers call it 授权码.
const fn code(url: &'static str) -> Step { (mark("In the settings of its webmail, turn on IMAP/SMTP and create an authorization code (授权码)"), mark("Open webmail"), url) }
const PASSWORD: &str = mark("{name} does not accept your normal password in other mail apps. You create an app password for Ugot instead.");
const CODED: &str = mark("{name} does not accept your normal password in other mail apps. You create an authorization code (授权码) for Ugot instead.");
const SHUT: &str = mark("{name} keeps other mail apps out until you allow them in its settings.");
const PAID: &str = mark("{name} only lets other mail apps in on its paid plans.");
const NEWCOMERS: &str = mark("{name} does not let other mail apps in with a new free account. Its paid plans do.");
/// Microsoft has a page of its own in the app and is not in the table.
pub const MICROSOFT: Policy = (mark("{name} does not accept passwords from other mail apps. You sign in on its own page in your browser instead."),
    "https://support.microsoft.com/en-us/office/modern-authentication-methods-now-needed-to-continue-syncing-outlook-email-in-non-microsoft-email-apps-c5d65390-9676-4763-b41f-d7986499a90d");
const PASTE: Step = (mark("Paste it below"), "", "");
const PLAN: &str = mark("IMAP is only part of its paid plans.");
const ADMIN: &str = mark("In a company, whoever manages the mail may first have to allow other mail apps.");
const LAPSES: &str = mark("IMAP turns itself off when it was not used for a while.");

pub const HOSTS: &[Host] = &[
    Host { name: "Google", domains: &["gmail.com", "googlemail.com"], incoming: ("imap.gmail.com", 993), outgoing: ("smtp.gmail.com", 465), secret: Secret::App, help: "https://support.google.com/accounts/answer/185833",
        hint: mark("It is 16 letters long, and changing your Google password cancels it."),
        steps: &[(mark("Turn on 2-Step Verification, if it is off"), mark("Open 2-Step Verification"), "https://myaccount.google.com/signinoptions/two-step-verification"),
            (mark("Create an app password named “Ugot”"), mark("Create app password"), "https://myaccount.google.com/apppasswords"), (mark("Paste the 16 letters below"), "", "")], policy: (PASSWORD, "https://support.google.com/mail/answer/7126229"), ..HOST },
    Host { name: "iCloud", domains: &["icloud.com", "me.com", "mac.com"], mx: &[".mail.icloud.com"], incoming: ("imap.mail.me.com", 993), outgoing: ("smtp.mail.me.com", 587), user: User::NameToReceive, secret: Secret::App, help: "https://support.apple.com/102654",
        hint: mark("Changing your Apple password cancels it."),
        steps: &[(mark("Turn on two-factor authentication, if it is off"), mark("How to turn it on"), "https://support.apple.com/102660"),
            (mark("Under Sign-In and Security, choose App-Specific Passwords"), mark("Create app password"), "https://account.apple.com/account/manage"), (mark("Paste it below, with the dashes"), "", "")], policy: (PASSWORD, "https://support.apple.com/102525"), ..HOST },
    Host { name: "Yahoo", domains: &["yahoo.", "ymail.com", "rocketmail.com", "myyahoo.com", "cox.net"], mx: &[".biz.mail.yahoo.com", ".mail.yahoodns.net"], incoming: ("imap.mail.yahoo.com", 993), outgoing: ("smtp.mail.yahoo.com", 465), secret: Secret::App, help: "https://help.yahoo.com/kb/SLN15241.html",
        steps: &[(mark("Turn on two-step verification, if Yahoo asks for it"), mark("Open security"), "https://login.yahoo.com/account/security"),
            (mark("Under External connections, create an app password"), mark("Create app password"), "https://login.yahoo.com/account/security"), PASTE], policy: (PASSWORD, "https://help.yahoo.com/kb/SLN15241.html"), ..HOST },
    Host { name: "Proton Mail", domains: &["proton.me", "protonmail.com", "pm.me", "protonmail.ch"], mx: &[".protonmail.ch"], incoming: ("127.0.0.1", 1143), outgoing: ("127.0.0.1", 1025), secret: Secret::Bridge, help: "https://proton.me/support/protonmail-bridge-install",
        hint: mark("Bridge has a password of its own. Your Proton password does not work here."),
        steps: &[(mark("Install Proton Mail Bridge and sign in to it. Proton includes it in its paid plans"), mark("Get Bridge"), "https://proton.me/mail/bridge"),
            (mark("In Bridge, open your account and copy the password under “Mailbox details”"), "", ""), (mark("Paste it below, and trust the certificate that Bridge made for itself"), "", "")], policy: (mark("{name} only lets other mail apps in through its own app, Proton Mail Bridge, and only on its paid plans. Bridge answers on the computer it runs on and only while that is on and awake, so your phone and other computers cannot use it. For those, choose a server below."), "https://proton.me/support/why-you-need-bridge"), ..HOST },
    Host { name: "Fastmail", domains: &["fastmail.com", "fastmail.fm", "messagingengine.com", "sent.com"], mx: &[".messagingengine.com"], incoming: ("imap.fastmail.com", 993), outgoing: ("smtp.fastmail.com", 465), secret: Secret::App, help: "https://www.fastmail.com/help/articles/360058752854/", hint: mark("The Basic plan does not let other mail apps in."),
        steps: &[(mark("Under Connected apps & API tokens, create an app password with access to Mail"), mark("Create app password"), "https://app.fastmail.com/settings/security"), PASTE], policy: (mark("{name} wants a separate app password for every mail app. Its Basic plan does not let other mail apps in."), "https://www.fastmail.com/help/articles/360058752854/"), ..HOST },
    Host { name: "AOL", domains: &["aol.", "aim.com", "verizon.net"], incoming: ("imap.aol.com", 993), outgoing: ("smtp.aol.com", 465), secret: Secret::App, help: "https://help.aol.com/articles/Create-and-manage-app-password",
        steps: &[(mark("Turn on two-step verification, if AOL asks for it"), mark("Open security"), "https://login.aol.com/account/security"), app("https://login.aol.com/account/security"), PASTE], policy: (PASSWORD, "https://help.aol.com/articles/Create-and-manage-app-password"), ..HOST },
    Host { name: "Zoho Mail", domains: &["zohomail.com", "zoho.com"], incoming: ("imap.zoho.com", 993), outgoing: ("smtp.zoho.com", 465), secret: Secret::Either, help: "https://www.zoho.com/mail/help/imap-access.html", hint: PLAN,
        steps: &[imap("https://mail.zoho.com"), app("https://accounts.zoho.com/home"), PASTE], policy: (NEWCOMERS, "https://www.zoho.com/mail/help/imap-access.html"), ..HOST },
    Host { name: "GMX", domains: &["gmx.net", "gmx.de", "gmx.at", "gmx.ch"], incoming: ("imap.gmx.net", 993), outgoing: ("mail.gmx.net", 465), secret: Secret::Either, help: "https://hilfe.gmx.net/pop-imap/einschalten.html", hint: LAPSES, home: "de", steps: &[imap("https://www.gmx.net")], policy: (SHUT, "https://hilfe.gmx.net/pop-imap/einschalten.html"), ..HOST },
    Host { name: "GMX.com", domains: &["gmx."], incoming: ("imap.gmx.com", 993), outgoing: ("mail.gmx.com", 465), secret: Secret::Either, help: "https://support.gmx.com/pop-imap/toggle.html", steps: &[imap("https://www.gmx.com")], policy: (SHUT, "https://support.gmx.com/pop-imap/toggle.html"), ..HOST },
    Host { name: "mail.com", domains: &["mail.com", "email.com", "usa.com", "post.com", "europe.com", "consultant.com", "engineer.com", "myself.com", "iname.com", "writeme.com"], incoming: ("imap.mail.com", 993), outgoing: ("smtp.mail.com", 465), help: "https://support.mail.com/pop-imap/toggle.html", hint: PLAN, steps: &[imap("https://www.mail.com")], policy: (PAID, "https://support.mail.com/pop-imap/toggle.html"), ..HOST },

    // China
    Host { name: "QQ 邮箱", domains: &["qq.com", "foxmail.com", "vip.qq.com"], incoming: ("imap.qq.com", 993), outgoing: ("smtp.qq.com", 465), secret: Secret::Code, help: "https://help.mail.qq.com/detail/108/1090", hint: mark("Changing your QQ password cancels every code."), home: "zh-Hans", steps: &[code("https://mail.qq.com"), PASTE], policy: (CODED, "https://help.mail.qq.com/detail/108/1090"), ..HOST },
    Host { name: "网易 163", domains: &["163.com"], incoming: ("imap.163.com", 993), outgoing: ("smtp.163.com", 465), secret: Secret::Code, help: "https://help.mail.163.com", home: "zh-Hans", steps: &[code("https://mail.163.com"), PASTE], policy: (CODED, "https://help.mail.163.com/faqDetail.do?code=d7a5dc8471cd0c0e8b4b8f4f8e49998b374173cfe9171305fa1ce630d7f67ac2a5feb28b66796d3b"), ..HOST },
    Host { name: "网易 126", domains: &["126.com"], incoming: ("imap.126.com", 993), outgoing: ("smtp.126.com", 465), secret: Secret::Code, help: "https://help.mail.163.com", home: "zh-Hans", steps: &[code("https://mail.126.com"), PASTE], policy: (CODED, "https://help.mail.163.com/faqDetail.do?code=d7a5dc8471cd0c0e8b4b8f4f8e49998b374173cfe9171305fa1ce630d7f67ac2a5feb28b66796d3b"), ..HOST },
    Host { name: "yeah.net", domains: &["yeah.net"], incoming: ("imap.yeah.net", 993), outgoing: ("smtp.yeah.net", 465), secret: Secret::Code, help: "https://help.mail.163.com", home: "zh-Hans", steps: &[code("https://mail.yeah.net"), PASTE], policy: (CODED, "https://help.mail.163.com/faqDetail.do?code=d7a5dc8471cd0c0e8b4b8f4f8e49998b374173cfe9171305fa1ce630d7f67ac2a5feb28b66796d3b"), ..HOST },
    Host { name: "网易 VIP", domains: &["vip.163.com"], incoming: ("imap.vip.163.com", 993), outgoing: ("smtp.vip.163.com", 465), secret: Secret::Code, help: "https://help.mail.163.com", steps: &[code("https://vip.163.com"), PASTE], ..HOST },
    Host { name: "188.com", domains: &["188.com"], incoming: ("imap.188.com", 993), outgoing: ("smtp.188.com", 465), secret: Secret::Code, help: "https://help.mail.163.com", steps: &[code("https://www.188.com"), PASTE], ..HOST },
    Host { name: "网易企业邮箱", mx: &[".qiye.163.com", "mxmail.netease.com"], incoming: ("imap.qiye.163.com", 993), outgoing: ("smtp.qiye.163.com", 465), secret: Secret::Code, hint: ADMIN, steps: &[code("https://qiye.163.com"), PASTE], policy: (CODED, "https://office.163.com/helpCenter/mail/d/2057123645218729986.html"), ..HOST },
    Host { name: "新浪邮箱", domains: &["sina.com"], incoming: ("imap.sina.com", 993), outgoing: ("smtp.sina.com", 465), secret: Secret::Code, home: "zh-Hans", steps: &[code("https://mail.sina.com.cn"), PASTE], policy: (CODED, "https://help.sina.com.cn/comquestiondetail/view/1566/"), ..HOST },
    Host { name: "sina.cn", domains: &["sina.cn"], incoming: ("imap.sina.cn", 993), outgoing: ("smtp.sina.cn", 465), secret: Secret::Code, steps: &[code("https://mail.sina.com.cn"), PASTE], policy: (CODED, "https://help.sina.com.cn/comquestiondetail/view/1566/"), ..HOST },
    Host { name: "新浪 VIP", domains: &["vip.sina.com"], incoming: ("imap.vip.sina.com", 993), outgoing: ("smtp.vip.sina.com", 465), secret: Secret::Code, steps: &[code("https://mail.sina.com.cn"), PASTE], policy: (CODED, "https://help.sina.com.cn/comquestiondetail/view/1567/"), ..HOST },
    Host { name: "阿里云邮箱", domains: &["aliyun.com"], incoming: ("imap.aliyun.com", 993), outgoing: ("smtp.aliyun.com", 465), secret: Secret::Either, home: "zh-Hans", steps: &[imap("https://mail.aliyun.com")], ..HOST },
    Host { name: "阿里企业邮箱", mx: &[".mxhichina.com", ".qiye.aliyun.com"], incoming: ("imap.qiye.aliyun.com", 993), outgoing: ("smtp.qiye.aliyun.com", 465), secret: Secret::Either, hint: ADMIN, steps: &[imap("https://qiye.aliyun.com")], ..HOST },
    Host { name: "腾讯企业邮箱", mx: &["mxbiz1.qq.com", "mxbiz2.qq.com"], incoming: ("imap.exmail.qq.com", 993), outgoing: ("smtp.exmail.qq.com", 465), secret: Secret::Either, hint: ADMIN, steps: &[imap("https://exmail.qq.com")], policy: (SHUT, "https://open.work.weixin.qq.com/help2/pc/19886"), ..HOST },
    Host { name: "139 邮箱", domains: &["139.com"], incoming: ("imap.139.com", 993), outgoing: ("smtp.139.com", 465), secret: Secret::Code, home: "zh-Hans", steps: &[code("https://mail.139.com"), PASTE], ..HOST },
    Host { name: "189 邮箱", domains: &["189.cn"], incoming: ("imap.189.cn", 993), outgoing: ("smtp.189.cn", 465), secret: Secret::Either, steps: &[imap("https://mail.189.cn")], ..HOST },
    Host { name: "搜狐邮箱", domains: &["sohu.com"], incoming: ("imap.sohu.com", 993), outgoing: ("smtp.sohu.com", 465), secret: Secret::Either, steps: &[imap("https://mail.sohu.com")], ..HOST },

    // Korea and Japan
    Host { name: "네이버 메일", domains: &["naver.com"], incoming: ("imap.naver.com", 993), outgoing: ("smtp.naver.com", 465), secret: Secret::Either, help: "https://help.naver.com/service/30029/contents/21344", hint: LAPSES, home: "ko", steps: &[imap("https://mail.naver.com"), app("https://nid.naver.com"), PASTE], policy: (SHUT, "https://help.naver.com/service/30029/contents/21344"), ..HOST },
    Host { name: "Daum 메일", domains: &["daum.net", "hanmail.net"], incoming: ("imap.daum.net", 993), outgoing: ("smtp.daum.net", 465), secret: Secret::App, help: "https://cs.daum.net/faq/service/43/category/9234/detail/24081", home: "ko", steps: &[imap("https://mail.daum.net"), app("https://mail.daum.net"), PASTE], policy: (PASSWORD, "https://cs.daum.net/faq/service/43/category/9234/detail/35948"), ..HOST },
    Host { name: "카카오메일", domains: &["kakao.com"], incoming: ("imap.kakao.com", 993), outgoing: ("smtp.kakao.com", 465), secret: Secret::App, help: "https://cs.kakao.com", home: "ko", steps: &[imap("https://mail.kakao.com/setting/POP3IMAP"), two("https://accounts.kakao.com"), app("https://accounts.kakao.com"), PASTE], policy: (PASSWORD, "https://cs.kakao.com/helps_html/1073209983"), ..HOST },
    Host { name: "네이버웍스 / LINE WORKS", mx: &[".worksmobile.com"], incoming: ("imap.worksmobile.com", 993), outgoing: ("smtp.worksmobile.com", 465), secret: Secret::Either, hint: ADMIN, ..HOST },
    Host { name: "Yahoo! JAPAN", domains: &["yahoo.co.jp", "ymail.ne.jp"], incoming: ("imap.mail.yahoo.co.jp", 993), outgoing: ("smtp.mail.yahoo.co.jp", 465), user: User::Name, help: "https://support.yahoo-net.jp/PccMail/s/article/H000014282", home: "ja",
        steps: &[(mark("In the settings of its webmail, allow other mail apps, for IMAP and for SMTP"), mark("Open webmail"), "https://mail.yahoo.co.jp")], policy: (SHUT, "https://support.yahoo-net.jp/SccMail/s/article/H000014864"), ..HOST },

    // Brazil
    Host { name: "UOL Mail", domains: &["uol.com.br"], incoming: ("imap.uol.com.br", 993), outgoing: ("smtps.uol.com.br", 465), home: "pt-BR", ..HOST },
    Host { name: "BOL Mail", domains: &["bol.com.br"], incoming: ("imap.bol.com.br", 993), outgoing: ("smtps.bol.com.br", 465), home: "pt-BR", ..HOST },
    Host { name: "Terra Mail", domains: &["terra.com.br"], incoming: ("imap.terra.com.br", 993), outgoing: ("smtp.terra.com.br", 465), home: "pt-BR", ..HOST },
    Host { name: "Locaweb", mx: &[".locaweb.com.br", ".email-ssl.com.br"], incoming: ("email-ssl.com.br", 993), outgoing: ("email-ssl.com.br", 465), ..HOST },

    // Europe
    Host { name: "WEB.DE", domains: &["web.de"], incoming: ("imap.web.de", 993), outgoing: ("smtp.web.de", 465), secret: Secret::Either, help: "https://hilfe.web.de/pop-imap/einschalten.html", hint: LAPSES, home: "de", steps: &[imap("https://web.de")], policy: (SHUT, "https://hilfe.web.de/pop-imap/einschalten.html"), ..HOST },
    Host { name: "T-Online", domains: &["t-online.de", "magenta.de"], incoming: ("secureimap.t-online.de", 993), outgoing: ("securesmtp.t-online.de", 465), secret: Secret::App, home: "de",
        steps: &[(mark("Create the separate password for email programs in the Telekom login settings"), mark("Create app password"), "https://email.t-online.de"), PASTE], policy: (PASSWORD, "https://www.telekom.de/hilfe/apps-dienste/e-mail/programme/passwort-verwalten"), ..HOST },
    Host { name: "Posteo", domains: &["posteo.de", "posteo.net", "posteo.eu", "posteo.org", "posteo."], incoming: ("posteo.de", 993), outgoing: ("posteo.de", 465), secret: Secret::Either, help: "https://posteo.de/en/help/how-do-i-set-up-posteo-in-an-email-client-pop3-imap-and-smtp", ..HOST },
    Host { name: "mailbox.org", domains: &["mailbox.org"], mx: &[".mailbox.org"], incoming: ("imap.mailbox.org", 993), outgoing: ("smtp.mailbox.org", 465), secret: Secret::Either, help: "https://kb.mailbox.org/en/private/e-mail/e-mail-configuration/", ..HOST },
    Host { name: "Orange", domains: &["orange.fr", "wanadoo.fr"], incoming: ("imap.orange.fr", 993), outgoing: ("smtp.orange.fr", 465), home: "fr", ..HOST },
    Host { name: "Free", domains: &["free.fr"], incoming: ("imap.free.fr", 993), outgoing: ("smtp.free.fr", 465), home: "fr", ..HOST },
    Host { name: "La Poste", domains: &["laposte.net"], incoming: ("imap.laposte.net", 993), outgoing: ("smtp.laposte.net", 465), home: "fr", ..HOST },
    Host { name: "Libero Mail", domains: &["libero.it", "inwind.it", "iol.it", "blu.it"], incoming: ("imapmail.libero.it", 993), outgoing: ("smtp.libero.it", 465), secret: Secret::Either, home: "it", ..HOST },
    Host { name: "Virgilio Mail", domains: &["virgilio.it"], incoming: ("in.virgilio.it", 993), outgoing: ("out.virgilio.it", 465), secret: Secret::Either, home: "it", ..HOST },
    Host { name: "Aruba", mx: &[".aruba.it"], incoming: ("imaps.aruba.it", 993), outgoing: ("smtps.aruba.it", 465), ..HOST },
    Host { name: "Seznam", domains: &["seznam.cz", "email.cz", "post.cz", "spoluzaci.cz"], mx: &[".seznam.cz"], incoming: ("imap.seznam.cz", 993), outgoing: ("smtp.seznam.cz", 465), secret: Secret::Either, ..HOST },
    Host { name: "WP Poczta", domains: &["wp.pl"], incoming: ("imap.wp.pl", 993), outgoing: ("smtp.wp.pl", 465), secret: Secret::Either, help: "https://pomoc.wp.pl/jak-skonfigurowac-program-pocztowy", hint: LAPSES, steps: &[imap("https://poczta.wp.pl")], policy: (SHUT, "https://pomoc.wp.pl/jak-skonfigurowac-program-pocztowy"), ..HOST },
    Host { name: "Onet Poczta", domains: &["onet.pl", "onet.eu", "op.pl", "vp.pl", "poczta.onet.pl"], incoming: ("imap.poczta.onet.pl", 993), outgoing: ("smtp.poczta.onet.pl", 465), secret: Secret::Either, steps: &[imap("https://poczta.onet.pl")], ..HOST },
    Host { name: "Interia", domains: &["interia.pl", "interia.eu", "poczta.fm"], incoming: ("imap.interia.pl", 993), outgoing: ("smtp.interia.pl", 465), ..HOST },
    Host { name: "StartMail", domains: &["startmail.com"], incoming: ("imap.startmail.com", 993), outgoing: ("smtp.startmail.com", 465), secret: Secret::App, steps: &[(mark("In its settings, turn on IMAP and create a password for this device"), mark("Create app password"), "https://mail.startmail.com"), PASTE], policy: (PASSWORD, "https://support.startmail.com/hc/en-us/categories/360001112237-Email-Clients"), ..HOST },
    Host { name: "Yandex", domains: &["yandex.", "ya.ru"], mx: &[".yandex.ru", ".yandex.net"], incoming: ("imap.yandex.com", 993), outgoing: ("smtp.yandex.com", 465), secret: Secret::App, help: "https://yandex.com/support/yandex-360/customers/mail/en/mail-clients/others", steps: &[imap("https://mail.yandex.com"), app("https://id.yandex.com/security/app-passwords"), PASTE], policy: (PASSWORD, "https://yandex.com/support/yandex-360/customers/mail/en/mail-clients/others"), ..HOST },
    Host { name: "Mail.ru", domains: &["mail.ru", "bk.ru", "inbox.ru", "list.ru", "internet.ru"], mx: &[".mail.ru"], incoming: ("imap.mail.ru", 993), outgoing: ("smtp.mail.ru", 465), secret: Secret::App, help: "https://help.mail.ru/mail/login/mailer/", steps: &[app("https://account.mail.ru/user/2-step-auth/passwords"), PASTE], policy: (PASSWORD, "https://help.mail.ru/mail/login/mailer/"), ..HOST },
    Host { name: "Rambler", domains: &["rambler.ru", "lenta.ru", "autorambler.ru", "myrambler.ru", "ro.ru"], incoming: ("imap.rambler.ru", 993), outgoing: ("smtp.rambler.ru", 465), steps: &[imap("https://mail.rambler.ru")], ..HOST },
    Host { name: "ukr.net", domains: &["ukr.net"], incoming: ("imap.ukr.net", 993), outgoing: ("smtp.ukr.net", 465), secret: Secret::App, steps: &[(mark("In the settings of its webmail, turn on IMAP and create a password for mail apps"), mark("Create app password"), "https://mail.ukr.net"), PASTE], policy: (PASSWORD, "https://wiki.ukr.net/ManageIMAPAccess"), ..HOST },

    // Everywhere
    Host { name: "Xfinity", domains: &["comcast.net", "xfinity.com"], incoming: ("imap.comcast.net", 993), outgoing: ("smtp.comcast.net", 465), help: "https://www.xfinity.com/support/articles/email-client-programs-with-xfinity-email",
        steps: &[(mark("In the settings of its webmail, under Security, allow other mail apps"), mark("Open webmail"), "https://connect.xfinity.com")], policy: (SHUT, "https://www.xfinity.com/support/articles/email-client-programs-with-xfinity-email"), ..HOST },
    Host { name: "AT&T", domains: &["att.net", "sbcglobal.net", "bellsouth.net", "ameritech.net", "pacbell.net", "swbell.net"], incoming: ("imap.mail.att.net", 993), outgoing: ("smtp.mail.att.net", 465), secret: Secret::App, hint: mark("AT&T calls it a secure mail key."),
        steps: &[(mark("In your AT&T profile, under Sign-in info, create a secure mail key"), mark("Create app password"), "https://www.att.com/acctmgmt/profile/overview"), PASTE], policy: (mark("{name} does not accept your normal password in apps like this one. You create a secure mail key for Ugot instead."), "https://www.att.com/support/article/email-support/KM1240462/"), ..HOST },
    Host { name: "Rediffmail Pro", mx: &[".rediffmailpro.com"], incoming: ("imap.rediffmailpro.com", 993), outgoing: ("smtp.rediffmailpro.com", 465), hint: ADMIN, ..HOST },
    Host { name: "Hushmail", domains: &["hushmail.com", "hush.com", "hush.ai", "mac.hush.com"], incoming: ("imap.hushmail.com", 993), outgoing: ("smtp.hushmail.com", 465), help: "https://help.hushmail.com/article/684-pop-imap-and-smtp-server-hostnames-and-ports", ..HOST },
    Host { name: "Runbox", domains: &["runbox.com", "runbox.no"], mx: &[".runbox.com"], incoming: ("mail.runbox.com", 993), outgoing: ("mail.runbox.com", 465), secret: Secret::Either, help: "https://help.runbox.com/email-program-settings/", ..HOST },
    Host { name: "Thundermail", domains: &["thundermail.com", "tb.pro"], mx: &[".thundermail.com"], incoming: ("mail.thundermail.com", 993), outgoing: ("mail.thundermail.com", 465), secret: Secret::App, steps: &[app("https://accounts.tb.pro"), PASTE], ..HOST },
    Host { name: "Migadu", mx: &[".migadu.com"], incoming: ("imap.migadu.com", 993), outgoing: ("smtp.migadu.com", 465), ..HOST },
    Host { name: "Purelymail", domains: &["purelymail.com"], mx: &["mailserver.purelymail.com"], incoming: ("imap.purelymail.com", 993), outgoing: ("smtp.purelymail.com", 465), secret: Secret::Either, ..HOST },
    Host { name: "Titan", domains: &["titan.email"], mx: &[".titan.email"], incoming: ("imap.titan.email", 993), outgoing: ("smtp.titan.email", 465), hint: ADMIN, ..HOST },
    Host { name: "Hostinger", mx: &[".hostinger.com"], incoming: ("imap.hostinger.com", 993), outgoing: ("smtp.hostinger.com", 465), ..HOST },
    Host { name: "GoDaddy", mx: &[".secureserver.net"], incoming: ("imap.secureserver.net", 993), outgoing: ("smtpout.secureserver.net", 465), ..HOST },
    Host { name: "Namecheap", mx: &[".privateemail.com"], incoming: ("mail.privateemail.com", 993), outgoing: ("mail.privateemail.com", 465), secret: Secret::App,
        steps: &[(mark("In the settings of its webmail, allow third-party apps and create an app password"), mark("Create app password"), "https://privateemail.com"), PASTE], ..HOST },
    Host { name: "IONOS", mx: &[".ionos.com", ".ionos.de", ".ionos.es", ".ionos.fr", ".ionos.it", ".ionos.co.uk", ".kundenserver.de"], incoming: ("imap.ionos.com", 993), outgoing: ("smtp.ionos.com", 465), ..HOST },
    Host { name: "OVHcloud", mx: &[".mail.ovh.net"], incoming: ("imap.mail.ovh.net", 993), outgoing: ("smtp.mail.ovh.net", 465), ..HOST },
    Host { name: "OVHcloud Canada", mx: &[".mail.ovh.ca"], incoming: ("imap.mail.ovh.ca", 993), outgoing: ("smtp.mail.ovh.ca", 465), ..HOST },
    Host { name: "Gandi", mx: &[".mail.gandi.net"], incoming: ("mail.gandi.net", 993), outgoing: ("mail.gandi.net", 465), ..HOST },
    Host { name: "Rackspace", mx: &[".emailsrvr.com"], incoming: ("secure.emailsrvr.com", 993), outgoing: ("secure.emailsrvr.com", 465), ..HOST },

    // A domain of one's own at Zoho has other servers than an address of Zoho's, in every part of the world.
    Host { name: "Zoho Mail (US)", mx: &[".zoho.com"], incoming: ("imappro.zoho.com", 993), outgoing: ("smtppro.zoho.com", 465), secret: Secret::Either, help: "https://www.zoho.com/mail/help/imap-access.html", hint: PLAN, steps: &[imap("https://mail.zoho.com")], policy: (NEWCOMERS, "https://www.zoho.com/mail/help/imap-access.html"), ..HOST },
    Host { name: "Zoho Mail (EU)", domains: &["zohomail.eu"], mx: &[".zoho.eu"], incoming: ("imappro.zoho.eu", 993), outgoing: ("smtppro.zoho.eu", 465), secret: Secret::Either, help: "https://www.zoho.com/mail/help/imap-access.html", hint: PLAN, steps: &[imap("https://mail.zoho.eu")], policy: (NEWCOMERS, "https://www.zoho.com/mail/help/imap-access.html"), ..HOST },
    Host { name: "Zoho Mail (India)", domains: &["zohomail.in"], mx: &[".zoho.in"], incoming: ("imappro.zoho.in", 993), outgoing: ("smtppro.zoho.in", 465), secret: Secret::Either, help: "https://www.zoho.com/mail/help/imap-access.html", hint: PLAN, steps: &[imap("https://mail.zoho.in")], policy: (NEWCOMERS, "https://www.zoho.com/mail/help/imap-access.html"), ..HOST },
    Host { name: "Zoho Mail (Japan)", domains: &["zohomail.jp"], mx: &[".zoho.jp"], incoming: ("imappro.zoho.jp", 993), outgoing: ("smtppro.zoho.jp", 465), secret: Secret::Either, help: "https://www.zoho.com/mail/help/imap-access.html", hint: PLAN, steps: &[imap("https://mail.zoho.jp")], policy: (NEWCOMERS, "https://www.zoho.com/mail/help/imap-access.html"), ..HOST },
    Host { name: "Zoho Mail (Australia)", domains: &["zohomail.com.au"], mx: &[".zoho.com.au"], incoming: ("imappro.zoho.com.au", 993), outgoing: ("smtppro.zoho.com.au", 465), secret: Secret::Either, help: "https://www.zoho.com/mail/help/imap-access.html", hint: PLAN, steps: &[imap("https://mail.zoho.com.au")], policy: (NEWCOMERS, "https://www.zoho.com/mail/help/imap-access.html"), ..HOST },
    Host { name: "Zoho Mail (Canada)", domains: &["zohomailcloud.ca"], mx: &[".zohocloud.ca"], incoming: ("imappro.zohocloud.ca", 993), outgoing: ("smtppro.zohocloud.ca", 465), secret: Secret::Either, help: "https://www.zoho.com/mail/help/imap-access.html", hint: PLAN, steps: &[imap("https://mail.zohocloud.ca")], policy: (NEWCOMERS, "https://www.zoho.com/mail/help/imap-access.html"), ..HOST },

    Host { name: "Tuta", domains: &["tuta.com", "tutanota.com", "tutanota.de", "tutamail.com", "tuta.io", "keemail.me"], mx: &[".tutanota.de", ".tuta.com"], help: "https://tuta.com/security",
        closed: mark("Tuta keeps mail encrypted in its own apps and offers no IMAP, POP or SMTP, so no other mail app can open it. If Tuta ever opens a way in, Ugot will use it."), ..HOST },
    Host { name: "HEY", domains: &["hey.com"], mx: &[".app.hey.com"], help: "https://www.hey.com/faqs/",
        closed: mark("HEY only works in its own apps and offers no IMAP, POP or SMTP. If HEY ever opens a way in, Ugot will use it."), ..HOST },
];

fn under(host: &str, end: &str) -> bool { host.strip_suffix(end).is_some_and(|h| end.starts_with('.') || h.is_empty() || h.ends_with('.')) }
impl PartialEq for Host { fn eq(&self, o: &Self) -> bool { self.name == o.name } }
impl Host {
    pub fn is_closed(&self) -> bool { !self.closed.is_empty() }
    pub fn is_bridge(&self) -> bool { self.secret == Secret::Bridge }
    fn gives(&self, domain: &str) -> bool { self.domains.contains(&domain) }
    /// Its servers, with the names they know this person by. Without an address the names stay empty.
    pub fn settings(&self, email: &str) -> ServerSettings {
        let end = |(host, port): (&str, u16)| Endpoint::new(host, port, if matches!(port, 465 | 993) { Security::Tls } else { Security::StartTls });
        let (name, domain) = email.rsplit_once('@').unwrap_or_default();
        // An address at a domain of one's own is always written in full.
        let user = if self.at(domain) { self.user } else { User::Address };
        ServerSettings { outgoing_username: (user == User::NameToReceive && !email.is_empty()).then(|| email.into()), bridge: self.is_bridge(), ..ServerSettings::imap(end(self.incoming), end(self.outgoing), if user == User::Address { email } else { name }) }
    }
    fn at(&self, domain: &str) -> bool { self.gives(domain) || self.domains.iter().any(|d| d.ends_with('.') && domain.starts_with(d)) }
}
/// Who gives out addresses at this domain. What is written in full comes before the start of many, so that yahoo.co.jp is not Yahoo.
pub fn by_domain(domain: &str) -> Option<&'static Host> { HOSTS.iter().find(|h| h.gives(domain)).or_else(|| HOSTS.iter().find(|h| h.at(domain))) }
/// Who receives mail for a domain, by its best mail server.
pub fn by_mx(mx: &[String]) -> Option<&'static Host> { let first = mx.first()?; HOSTS.iter().find(|h| h.mx.iter().any(|m| under(first, m))) }
/// Whose server this is.
pub fn by_server(server: &str) -> Option<&'static Host> { let s = server.to_lowercase(); HOSTS.iter().find(|h| !h.is_closed() && (h.incoming.0 == s || h.outgoing.0 == s)) }
/// Who runs the mail of an account. Bridge tells what it is only once there is a connection (see `Imap::gluon`), so before that it is known by its mark, and on this computer by the address or by where it usually listens.
pub fn of(email: &str, s: &ServerSettings) -> Option<&'static Host> {
    if s.protocol == Protocol::Jmap { return None }
    let theirs = || by_domain(email.rsplit('@').next().unwrap_or_default()).is_some_and(Host::is_bridge) || (1143..1148).contains(&s.incoming.port);
    if s.bridge || is_here(&s.incoming.host) && theirs() { return HOSTS.iter().find(|h| h.is_bridge()) }
    by_server(&s.incoming.host).filter(|h| !h.is_bridge())
}
/// A server elsewhere that runs Bridge has to prove itself, whatever the settings say: encrypted from the start, and no certificate on trust.
pub(crate) fn prove_bridge(s: &mut ServerSettings) {
    if s.bridge { for e in [&mut s.incoming, &mut s.outgoing] { if !is_here(&e.host) { (e.security, e.trusted) = (Security::Tls, None) } } }
}
/// Whether that is this computer.
pub fn is_here(host: &str) -> bool { host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::IpAddr>().is_ok_and(|a| a.is_loopback()) }

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_entry_is_whole() {
        let (mut names, mut domains, mut servers) = (HashSet::new(), HashSet::new(), HashSet::new());
        for h in HOSTS {
            assert!(names.insert(h.name) && (!h.domains.is_empty() || !h.mx.is_empty()), "{}", h.name);
            for d in h.domains { assert!(domains.insert(d) && *d == d.to_lowercase() && by_domain(d).is_some_and(|x| x.name == h.name), "{d}") }
            for url in h.steps.iter().map(|s| s.2).chain([h.help]).filter(|u| !u.is_empty()) { assert!(url.starts_with("https://"), "{url}") }
            for s in h.steps { assert!(!s.0.is_empty() && s.1.is_empty() == s.2.is_empty(), "{}", h.name) }
            // A rule is only stated with the company's own page about it, and only by name.
            assert!(h.policy.0.is_empty() == h.policy.1.is_empty() && (h.policy.0.is_empty() || h.policy.0.contains("{name}") && h.policy.1.starts_with("https://")), "{}", h.name);
            if h.is_closed() { assert!(h.incoming.0.is_empty() && !h.help.is_empty()); continue }
            assert!(servers.insert(h.incoming.0) && by_server(h.incoming.0).is_some_and(|x| x.name == h.name), "{}", h.name);
            // Whoever refuses the usual password has to be told where the right one comes from.
            if matches!(h.secret, Secret::App | Secret::Code | Secret::Bridge) { assert!(h.steps.len() > 1 && h.steps.iter().any(|s| !s.2.is_empty()), "{}", h.name) }
        }
    }
    #[test]
    fn the_right_one_for_the_domain() {
        let who = |d: &str| by_domain(d).map(|h| h.name);
        for (d, name) in [("yahoo.co.jp", "Yahoo! JAPAN"), ("yahoo.com.mx", "Yahoo"), ("gmx.de", "GMX"), ("gmx.es", "GMX.com"), ("vip.163.com", "网易 VIP"), ("hanmail.net", "Daum 메일"), ("yandex.kz", "Yandex"), ("tuta.io", "Tuta"), ("aol.co.uk", "AOL")] { assert_eq!(who(d), Some(name), "{d}") }
        for d in ["", "notyahoo.com", "myqq.com", "example.com", "yahoo", "x.yahoo.com"] { assert_eq!(who(d), None, "{d}") }
        let by = |m: &str| by_mx(&[m.to_string()]).map(|h| h.name);
        for (m, name) in [("mxbiz1.qq.com", "腾讯企业邮箱"), ("mail.protonmail.ch", "Proton Mail"), ("in1-smtp.messagingengine.com", "Fastmail"), ("mx.zoho.com", "Zoho Mail (US)"), ("mx01.mail.icloud.com", "iCloud"), ("work-mx.app.hey.com", "HEY"), ("mail.tutanota.de", "Tuta")] { assert_eq!(by(m), Some(name), "{m}") }
        for m in ["mx3.qq.com", "evilmxbiz1.qq.com", "mx.evilzoho.com", "protonmail.ch.evil.com"] { assert_eq!(by(m), None, "{m}") }
        assert!(by_server("Imap.Naver.com").is_some() && by_server("").is_none());
    }
    #[test]
    fn rules_are_told_where_people_meet_them() {
        for name in ["Google", "iCloud", "Yahoo", "AOL", "Proton Mail", "Fastmail", "Zoho Mail", "mail.com", "QQ 邮箱", "网易 163", "GMX", "WEB.DE"] { assert!(!HOSTS.iter().find(|h| h.name == name).unwrap().policy.0.is_empty(), "{name}") }
        for name in ["Free", "Migadu", "Gandi"] { assert!(HOSTS.iter().find(|h| h.name == name).unwrap().policy.0.is_empty(), "{name}") }
        // Who asks for a code is not said to ask for an app password, and the other way round.
        for h in HOSTS { assert!((h.policy.0 != PASSWORD || h.secret != Secret::Code) && (h.policy.0 != CODED || h.secret == Secret::Code), "{}", h.name) }
    }
    #[test]
    fn bridge_is_recognised_wherever_it_runs() {
        let at = |host: &str, port| ServerSettings::imap(Endpoint::new(host, port, Security::Tls), Endpoint::new(host, 465, Security::Tls), "x");
        let who = |email: &str, s: &ServerSettings| of(email, s).map(|h| h.name);
        let there = ServerSettings { bridge: true, ..at("bridge.example.com", 993) };
        assert_eq!((who("ana@example.com", &there), who("ana@example.com", &at("bridge.example.com", 993))), (Some("Proton Mail"), None));
        // From before the mark.
        assert_eq!((who("ana@proton.me", &at("127.0.0.1", 2000)), who("ana@example.com", &at("127.0.0.1", 1144)), who("ana@example.com", &at("127.0.0.1", 2000))), (Some("Proton Mail"), Some("Proton Mail"), None));
        assert_eq!((who("ana@gmail.com", &at("imap.gmail.com", 993)), who("ana@example.com", &at("bridge.example.com", 1143))), (Some("Google"), None));
        // Trust and a plain line are for this computer only.
        let loose = |host: &str, bridge| { let e = Endpoint { trusted: Some("00".into()), ..Endpoint::new(host, 143, Security::None) }; let mut s = ServerSettings { bridge, ..ServerSettings::imap(e.clone(), e, "x") }; prove_bridge(&mut s); [s.incoming, s.outgoing].map(|e| (e.security == Security::Tls, e.trusted.is_none())) };
        assert_eq!((loose("bridge.example.com", true), loose("127.0.0.1", true), loose("mail.example.com", false)), ([(true, true); 2], [(false, false); 2], [(false, false); 2]));
        let kept: ServerSettings = serde_json::from_str(&serde_json::to_string(&there).unwrap()).unwrap();
        assert!(kept.bridge && !serde_json::to_string(&at("x.com", 993)).unwrap().contains("bridge"));
        assert!(by_domain("pm.me").unwrap().settings("ana@pm.me").bridge && !by_domain("me.com").unwrap().settings("").bridge);
    }
    #[test]
    fn servers_get_the_name_they_want() {
        let names = |e: &str| { let s = by_domain(e.rsplit('@').next().unwrap()).unwrap().settings(e); (s.username, s.outgoing_username) };
        assert_eq!(names("ana@qq.com"), ("ana@qq.com".into(), None));
        assert_eq!(names("ana@yahoo.co.jp"), ("ana".into(), None));
        assert_eq!(names("ana@me.com"), ("ana".into(), Some("ana@me.com".into())));
        // iCloud with a domain of one's own.
        assert_eq!(by_mx(&["mx01.mail.icloud.com".into()]).unwrap().settings("ana@b.com").username, "ana@b.com");
        assert_eq!(by_domain("me.com").unwrap().settings("").username, "");
    }
}
