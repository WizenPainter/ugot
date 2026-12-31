//! What the command palette offers, and to whom it applies.

use super::palette::{Entry, Step, Then};
use crate::app::{Ugot, Place, Scope};
use crate::commands::{key_label, Cmd, ABOUT_ONE, COMMANDS, SHEET};
use crate::{format, keys};
use crate::theme;
use crate::views::connect::Purpose;
use crate::views::folders::For;
use crate::views::settings::Tab;
use ugot_core::actions::Action as Act;
use ugot_core::*;
use ugot_core::View;
use ugot_core::lang::{mark, tr};
use gpui_kit::*;
use std::rc::Rc;

/// The person meant by "write to ana", "from ana" or just "ana".
pub(super) fn person(typed: &str) -> &str {
    let mut t = typed.trim();
    while let Some((w, rest)) = t.split_once(' ') {
        if !["write", "email", "mail", "message", "compose", "to", "from"].contains(&w.to_lowercase().as_str()) { break }
        t = rest.trim_start();
    }
    t
}

/// Something done to conversations. New mail may have moved the list since the
/// palette opened, and then it must not hit another one.
fn on(ids: &[i64], section: &SharedString, label: impl Into<SharedString>, run: impl Fn(&mut Ugot, &mut Window, &mut Context<Ugot>) + 'static) -> Entry {
    let ids = ids.to_vec();
    Entry::new(section.clone(), label, move |this, window, cx| if still(this, &ids, cx) { run(this, window, cx) })
}
fn still(this: &mut Ugot, ids: &[i64], cx: &mut Context<Ugot>) -> bool {
    let mut now = this.targets();
    let mut then = ids.to_vec();
    (now.sort(), then.sort());
    if now != then { this.say(t!("The list has just changed. Nothing was done."), None, true, cx) }
    now == then
}

pub(super) fn root(this: &Ugot, cx: &App) -> Step {
    let mut entries = vec![];
    let listed = matches!(this.place, Place::Mail(_) | Place::Folder(_)) || !this.query.is_empty();
    let ids = if listed { this.targets() } else { vec![] };
    let here = this.rows.get(this.at).filter(|_| listed);
    // Only the open conversation can be answered, not another one that is selected.
    let one = here.filter(|t| ids == [t.id]);
    let about: SharedString = match (ids.len(), this.rows.iter().find(|t| ids == [t.id])) {
        (1, Some(t)) => format::shorten(&format!("{} · {}", if t.senders.is_empty() { t.from_email.clone() } else { t.senders.join(", ") }, if t.subject.is_empty() { t!("(no subject)") } else { &t.subject }), 90).into(),
        (n, _) => crate::words::conversations(n).into(),
    };
    let picked: Vec<_> = this.rows.iter().filter(|t| ids.contains(&t.id)).collect();
    let mut on_mail = vec![];
    for c in COMMANDS {
        let group = SHEET.iter().find(|s| s.1.contains(&c.cmd)).map_or("Ugot", |s| s.0);
        let mail = matches!(group, "Handle" | "Write" | "People") && !matches!(c.cmd, Cmd::Compose | Cmd::Undo) || matches!(c.cmd, Cmd::Summarize | Cmd::CopyPeople | Cmd::CopySubject) || ABOUT_ONE.contains(&c.cmd);
        let seen = this.seen_as();
        let label = match c.cmd {
            Cmd::Palette | Cmd::Back | Cmd::ToggleTheme | Cmd::Switch | Cmd::Settings | Cmd::MarkRead | Cmd::MarkUnread | Cmd::Timings => continue,
            // About what is being written, if anything is.
            Cmd::SendLater | Cmd::Remind | Cmd::Snippets if this.composer.is_some() => { let cmd = c.cmd; entries.push(Entry::new(t!("Message"), if cmd == Cmd::Remind { t!("Remind me if nobody replies to this…") } else { tr(c.label) }, move |this, window, cx| this.run(cmd, window, cx)).hint(key_label(cmd)).words(c.words).id(c.label)); continue }
            Cmd::FreeTimes if this.composer.is_some() => { entries.push(Entry::new(t!("Message"), tr(c.label), |this, window, cx| this.run(Cmd::FreeTimes, window, cx)).hint(key_label(c.cmd)).words(c.words).id(c.label)); continue }
            Cmd::SendLater | Cmd::FreeTimes => continue,
            // Those that mean nothing where the user is.
            x if crate::commands::in_calendar(x) && !matches!(x, Cmd::CalCreate | Cmd::CalNew | Cmd::CalFlight | Cmd::CalDate | Cmd::CalAdd) && this.place != Place::Calendar => continue,
            Cmd::CalEdit | Cmd::CalDelete | Cmd::CalCopy | Cmd::CalCut | Cmd::CalDuplicate | Cmd::CalEarlier | Cmd::CalLater | Cmd::CalDayBefore | Cmd::CalDayAfter | Cmd::CalShorter | Cmd::CalLonger if this.chosen_event().is_none() => continue,
            _ if this.place == Place::Calendar && matches!(group, "Move||through the list" | "Select") => continue,
            Cmd::Snippets => { entries.push(Entry::new(t!("Mail"), t!("New message from a snippet…"), |this, window, cx| this.run(Cmd::Snippets, window, cx)).words(c.words).id(c.label)); continue }
            Cmd::Newsletters | Cmd::Zero => {
                let step: fn(&Ugot) -> Step = if c.cmd == Cmd::Zero { super::zero::ages } else { super::zero::newsletters };
                entries.push(Entry::step(t!("Mail"), tr(c.label), move |this, _| step(this)).hint(key_label(c.cmd)).words(c.words).id(c.label));
                continue
            }
            _ if mail && ids.is_empty() => continue,
            Cmd::Remind if one.is_none() || !this.waits() => continue,
            Cmd::CalJoin if this.next_call().is_none() => continue,
            Cmd::InviteYes | Cmd::InviteMaybe | Cmd::InviteNo if !this.may_answer() => continue,
            Cmd::IntroReply if one.is_none() || this.intro().is_none() => continue,
            Cmd::Reply | Cmd::ReplyAll | Cmd::Forward | Cmd::Summarize | Cmd::Person | Cmd::Details | Cmd::CopySender | Cmd::CopyPeople | Cmd::CopySubject | Cmd::BlockTime if one.is_none() => continue,
            x if ABOUT_ONE.contains(&x) && one.is_none() && !(this.far_open() && matches!(x, Cmd::Look | Cmd::Download | Cmd::SaveFiles | Cmd::SaveFilesAs)) => continue,
            Cmd::FindNext | Cmd::FindPrevious if this.daily.find.is_none() => continue,
            Cmd::Look | Cmd::Download | Cmd::SaveFiles | Cmd::SaveFilesAs if !this.has_files() || this.in_spam() => continue,
            Cmd::Reply | Cmd::ReplyAll | Cmd::Forward | Cmd::Archive | Cmd::Snooze | Cmd::MoveTo | Cmd::Label | Cmd::Mute | Cmd::ShowImages | Cmd::Unsubscribe if seen == View::Spam => continue,
            Cmd::Archive | Cmd::Snooze | Cmd::Spam | Cmd::Mute if seen == View::Trash => continue,
            Cmd::Spam if seen == View::Spam => t!("Not spam"),
            Cmd::Trash if seen == View::Trash => t!("Delete forever…"),
            Cmd::Mute => if !picked.is_empty() && picked.iter().all(|t| t.muted) { t!("Unmute conversation") } else { t!("Mute conversation") },
            Cmd::DeleteMessage if !this.open.as_ref().is_some_and(|t| t.messages.len() > 1) => continue,
            Cmd::DeleteMessage => { on_mail.push(Entry::new(about.clone(), tr(c.label), |this, window, cx| this.run(Cmd::DeleteMessage, window, cx)).words(c.words).id(c.label)); continue }
            Cmd::Block => { if let Some(t) = one { let email = t.from_email.clone(); on_mail.push(Entry::step(about.clone(), tr(c.label), move |this, _| super::daily::block(this, email.clone())).words(c.words).id(c.label)) } continue }
            Cmd::ShowImages if one.is_none_or(|t| this.images_shown(t.id)) => continue,
            Cmd::Unsubscribe if one.is_some() && !this.open.as_ref().is_some_and(|t| t.messages.iter().any(|m| m.unsubscribe.is_some())) => continue,
            Cmd::Archive if this.query.is_empty() && this.place == Place::Mail(View::Archive) => continue,
            Cmd::MoveToInbox if this.query.is_empty() && this.place == Place::Mail(View::Inbox) => continue,
            // They have a list of their own.
            Cmd::Everywhere if this.narrow().is_none() => continue,
            Cmd::AskServers if !this.can_ask() => continue,
            Cmd::Snooze => { let ids = ids.clone(); on_mail.push(Entry { hint: key_label(c.cmd).into(), ..Entry::step(about.clone(), t!("Snooze…"), move |_, _| snooze(ids.clone())).words(c.words).id(c.label) }); continue }
            Cmd::Categorize => { if let Some(t) = one { let email = t.from_email.clone(); on_mail.push(Entry::step(about.clone(), t!("Always put this sender in…"), move |_, _| sender(email.clone())).hint(key_label(c.cmd)).words(c.words).id(c.label)) } continue }
            Cmd::MoveTo | Cmd::Label => {
                let what = if c.cmd == Cmd::MoveTo { For::Move } else { For::Label };
                if this.folder_step(what, &ids).is_ok() { let ids = ids.clone(); on_mail.push(Entry::step(about.clone(), tr(c.label), move |this, _| this.folder_step(what, &ids).unwrap_or_default()).hint(key_label(c.cmd)).words(c.words).id(c.label)) }
                continue
            }
            Cmd::GoFolder => { entries.push(Entry::step(t!("Go to"), tr(c.label), |this, _| this.folder_step(For::Go, &[]).unwrap_or_default()).hint(key_label(c.cmd)).words(c.words).id(c.label)); continue }
            Cmd::ToggleRead => if picked.iter().any(|t| t.unread) { t!("Mark as read") } else { t!("Mark as unread") },
            Cmd::ToggleStar => if picked.iter().all(|t| t.starred) { t!("Remove star") } else { t!("Star") },
            Cmd::Unread if this.only_unread.is_some() => t!("Show all mail, also what is read"),
            _ => tr(c.label),
        };
        let cmd = c.cmd;
        if mail { on_mail.push(on(&ids, &about, label, move |this, window, cx| this.run(cmd, window, cx)).hint(key_label(cmd)).words(c.words).id(c.label)); continue }
        let section = match (group, cmd) { (_, Cmd::Compose | Cmd::Undo | Cmd::ReadAll | Cmd::EmptyTrash | Cmd::EmptySpam | Cmd::WithFiles | Cmd::Unread | Cmd::Search | Cmd::Filters | Cmd::Everywhere | Cmd::AskServers | Cmd::Refresh | Cmd::Ask) => t!("Mail"), ("Go to", _) => t!("Go to"), ("Calendar", _) => t!("Calendar"), ("Move||through the list" | "Select", _) => t!("In the list"), _ => "Ugot" };
        entries.push(Entry::new(section, label, move |this, window, cx| this.run(cmd, window, cx)).hint(key_label(cmd)).words(c.words).id(c.label));
    }
    if let Some(t) = one {
        let from = t.from_email.clone();
        if !from.contains('"') { on_mail.push(Entry::new(about.clone(), t!("Show only mail from this sender"), move |this, window, cx| this.search_for(&format!("from:\"{from}\""), window, cx)).hint(t.from_email.clone()).words("filter find search all").id("from-sender")) }
    }
    if !ids.is_empty() {
        for s in crate::scripts::offered(&this.store, cx) {
            let of = ids.clone();
            on_mail.push(on(&ids, &about, s.name.clone(), { let s = s.clone(); move |this, _, cx| this.run_script(s.clone(), &of, cx) }).hint(t!("Script")).words("script action run").id(format!("script {}", s.name)));
        }
    }
    if this.place == Place::Calendar { entries.extend(this.calendar_entries()) }
    entries.extend(scopes(this).entries.into_iter().map(|e| Entry { section: t!("Go to").into(), label: t!("Go to {}", e.label).into(), words: format!("account group inbox switch {}", e.words).into(), ..e }));
    entries.extend(this.folder_step(For::Go, &[]).unwrap_or_default().entries.into_iter().map(|e| Entry { section: t!("Folders").into(), label: t!("Go to {}", e.label).into(), words: format!("folder label {}", e.words).into(), ..e }));
    let ugot = |label: &'static str, words: &'static str, run: fn(&mut Ugot, &mut Window, &mut Context<Ugot>)| Entry::new("Ugot", tr(label), run).words(words).id(label);
    entries.push(Entry::step("Ugot", t!("Change theme…"), |_, cx| themes(cx)).words("color colour palette appearance dark light look").id("theme"));
    entries.push(ugot(mark("Switch between light and dark"), "theme appearance mode", |this, window, cx| this.run(Cmd::ToggleTheme, window, cx)));
    entries.push(ugot(mark("Add account"), "connect new mailbox gmail outlook hotmail imap", |this, window, cx| this.connect_account(Purpose::Add, window, cx)));
    if this.services.engine.is_some() && !this.accounts.is_empty() { entries.push(ugot(mark("Set up your phone"), "iphone mobile qr code scan pair device transfer accounts", |this, window, cx| this.set_up_phone(window, cx))); }
    for (tab, label, words) in [(Tab::Accounts, mark("Settings: Accounts"), "preferences name group signature remove"), (Tab::Ai, mark("Settings: AI provider"), "preferences model key claude chatgpt local"), (Tab::Apps, mark("Settings: AI apps"), "preferences mcp claude codex connect"),
        (Tab::Looks, mark("Settings: Appearance"), "preferences theme color size window"), (Tab::Scripts, mark("Settings: Scripts"), "preferences actions folder"), (Tab::Flights, mark("Settings: Flights"), "preferences airport luggage airline service key"), (Tab::General, mark("Settings: General"), "preferences images inbox tabs updates version"), (Tab::Snippets, mark("Settings: Snippets"), "preferences templates text blocks"), (Tab::Mail, mark("Settings: Mail"), "preferences undo send delay notifications badge dock quiet hours blocked senders density default app"), (Tab::Calendar, mark("Settings: Calendar"), "preferences week numbers first day monday sunday working hours length default declined"), (Tab::Keys, mark("Settings: Shortcuts"), "preferences keyboard keys keybinds hotkeys bindings change customize superhuman gmail")] {
        if crate::STORE && tab == Tab::Scripts { continue }
        entries.push(Entry::new("Ugot", tr(label), move |this, window, cx| this.open_settings(tab, window, cx)).hint(if tab == Tab::Accounts { key_label(Cmd::Settings) } else { String::new() }).words(words).id(label));
    }
    for e in entries.iter_mut().chain(&mut on_mail).filter(|e| !e.id.is_empty()) { let k = keys::label(&e.id); if !k.is_empty() { e.hint = if e.id.starts_with("scope ") && !e.hint.is_empty() { format!("{k}  {}", e.hint) } else { k }.into() } }
    // The English names are found in every language.
    if !ugot_core::lang::is_english() { for e in entries.iter_mut().chain(&mut on_mail).filter(|e| COMMANDS.iter().any(|c| e.id == c.label) || e.id.starts_with("Settings: ")) { e.words = format!("{} {}", e.words, e.id).into() } }
    // By section, each where its first entry was.
    let mut order: Vec<SharedString> = [t!("Message"), if this.place == Place::Calendar { t!("Calendar") } else { t!("Mail") }, t!("Mail"), t!("Go to"), "Ugot", t!("In the list"), t!("Folders")].map(Into::into).into();
    for e in &entries { if !order.contains(&e.section) { order.push(e.section.clone()) } }
    entries.sort_by_key(|e| order.iter().position(|s| *s == e.section));
    on_mail.extend(entries);

    let unread = this.only_unread.is_some();
    Step {
        placeholder: t!("Do something, or find mail and people…").into(), entries: on_mail,
        typed: Some(Rc::new(move |typed| { let q = typed.to_string(); let timings = typed.trim().to_lowercase(); let timings = (timings.len() > 3 && (t!("Show timings").to_lowercase().contains(&timings) || "show timings".contains(&timings))).then(|| Entry::new("Ugot", t!("Show timings"), |this, window, cx| this.run(Cmd::Timings, window, cx))); timings.into_iter().chain([Entry::new(t!("Search"), if unread { t!("Search unread mail for “{}”", format::shorten(typed, 60)) } else { t!("Search mail for “{}”", format::shorten(typed, 60)) }, move |this, window, cx| this.search_for(&q, window, cx)).hint(key_label(Cmd::Search))]).collect() })),
        find: Some((this.store.clone(), this.ids(&this.scope), Rc::new(found))),
        ..Default::default()
    }
}

fn found(typed: &str, mail: Vec<ThreadSummary>, people: Vec<Address>) -> Vec<Entry> {
    let now = now_ms();
    let mut out = vec![];
    for (i, p) in people.into_iter().enumerate() {
        let name = if p.name.is_empty() { p.email.clone() } else { p.name.clone() };
        let (to, from) = (p.email.clone(), p.email.clone());
        out.push(Entry::new(t!("People"), t!("Write to {name}"), move |this, window, cx| { let d = Draft { account_id: this.account_here(), to: vec![to.clone()], ..Default::default() }; this.compose(d, window, cx) }).hint(p.email.clone()));
        if !from.contains('"') { out.push(Entry::new(t!("People"), t!("Mail from {name}"), move |this, window, cx| this.search_for(&format!("from:\"{from}\""), window, cx)).hint(p.email.clone())) }
        let (card, address) = (p.email.clone(), p.email.clone());
        out.push(Entry::new(t!("People"), t!("About {name}"), move |this, window, cx| this.show_person(&card, None, window, cx)).hint(p.email.clone()));
        // Only for the likeliest one, or the list is all people.
        if i == 0 { out.push(Entry::new(t!("People"), t!("Copy address of {name}"), move |this, _, cx| this.copy_text(address.clone(), t!("{address} copied"), cx)).hint(p.email)) }
    }
    out.extend(mail.into_iter().map(|t| {
        let (q, id) = (typed.to_string(), t.id);
        let label = format!("{} · {}", t.senders.first().unwrap_or(&t.from_email), if t.subject.is_empty() { t!("(no subject)") } else { &t.subject });
        Entry::new(t!("Conversations"), label, move |this, window, cx| {
            // In the list too, so that what the user does next is done to this one.
            if !this.rows.iter().any(|t| t.id == id) { this.only_unread = None; this.search_for(&q, window, cx) }
            match this.rows.iter().position(|t| t.id == id) { Some(i) => this.select(i, window, cx), None => this.say(t!("This conversation is no longer there"), None, true, cx) }
        }).hint(format::short_date(t.date, now))
    }));
    out
}

/// The accounts and groups in the sidebar.
pub(super) fn scopes(this: &Ugot) -> Step {
    let entries = this.scopes().into_iter().enumerate().map(|(i, (s, name))| {
        let mail = if let Scope::Account(id) = s { this.accounts.iter().find(|a| a.id == id).map(|a| a.email.clone()).unwrap_or_default() } else { String::new() };
        let id = format!("scope {s:?}");
        Entry::new("", name, move |this, window, cx| this.go(this.place, s.clone(), window, cx)).hint(key_label(Cmd::Scope(i as u8))).words(mail).id(id)
    }).collect();
    Step { title: t!("Go to").into(), placeholder: t!("An account or group…").into(), entries, ..Default::default() }
}

pub(super) fn snooze(ids: Vec<i64>) -> Step {
    let line = move |label: String, hint: String, t: i64| on(&ids, &"".into(), label, move |this, window, cx| this.act(Act::Snooze(t), &t!("Snoozed until {}", format::future_date(t, now_ms())), window, cx)).hint(hint);
    let now = now_ms();
    let entries = format::later_choices(now).into_iter().map(|(l, t)| line(l.into(), format::future_date(t, now), t)).collect();
    Step { title: t!("Snooze").into(), placeholder: t!("Or type a time: tomorrow 9, fri 14:00, in 3 hours…").into(), entries, typed: Some(Rc::new(move |typed| {
        let now = now_ms();
        crate::when::parse(typed, now).map(|t| line(t!("Until {}", format::future_date(t, now)), format::long_date(t), t)).into_iter().collect()
    })), ..Default::default() }
}

pub(super) fn sender(email: String) -> Step {
    let entries = Category::ALL.iter().map(|c| (c.title(), "", Some(*c))).chain([(t!("Automatic"), t!("decide per message"), None)]).map(|(label, hint, c)| {
        let email = email.clone();
        Entry::new("", label, move |this, _, cx| {
            match this.store.set_sender_category(&email, c) {
                Ok(()) => this.say(match c { Some(c) => t!("{email} now goes to {}", c.title()), None => t!("{email} is sorted automatically") }, None, false, cx),
                Err(e) => this.say(e.to_string(), None, true, cx),
            }
            this.reload(cx);
        }).hint(hint)
    }).collect();
    Step { title: t!("Always put in").into(), placeholder: email.into(), entries, ..Default::default() }
}

fn themes(cx: &App) -> Step {
    let (now, dark) = (theme::looks(cx), theme::dark_now(cx));
    let used = now.name(dark);
    let entries: Vec<Entry> = [true, false].into_iter().flat_map(|side| theme::PRESETS.iter().map(move |p| (side, p))).filter_map(|(side, (name, _))| {
        let name = *name;
        // Shown even if macOS is in the other mode now, which only a preview may do.
        let mut look = now.clone();
        look.mode = Some(!side);
        look.choose(name);
        if look.mode != Some(side) { return None }
        Some(Entry { preview: Some(look), ..Entry::new(if side { t!("Dark") } else { t!("Light") }, name, move |this, _, cx| {
            theme::change(cx, |l| l.choose(name));
            if theme::dark_now(cx) != side { this.say(t!("{name} is used when {} is {}", crate::words::system(), if side { t!("dark") } else { t!("light") }), None, false, cx) }
        }).hint(if name == used { t!("now||what is chosen") } else { "" }).words(if side { t!("dark") } else { t!("light") }) })
    }).collect();
    Step { title: t!("Theme").into(), placeholder: t!("Move through them to try them on…").into(), at: entries.iter().position(|e| e.label == used).unwrap_or(0), entries, ..Default::default() }
}

/// Everything here that can have a key and is not a command: it may need mail to be selected, or a folder that is gone by then.
pub fn with_keys(store: &Store, cx: &App) -> Vec<keys::Row> {
    let (accounts, groups) = (store.accounts().unwrap_or_default(), store.groups().unwrap_or_default());
    let mut out = vec![];
    for l in groups::tree(&groups, &accounts) { out.push(match l.item {
        Item::Group(id) => keys::Row::entry(format!("scope {:?}", Scope::Group(id)), t!("Accounts and groups"), t!("Go to {}", groups::path(&groups, Some(id)))),
        Item::Account(id) => keys::Row::entry(format!("scope {:?}", Scope::Account(id)), t!("Accounts and groups"), t!("Go to {}", accounts.iter().find(|a| a.id == id).map_or("", |a| a.title()))),
    }) }
    if accounts.len() > 1 { out.insert(0, keys::Row::entry("scope All", t!("Accounts and groups"), t!("Go to all accounts"))) }
    for f in store.user_folders().unwrap_or_default() { let of = accounts.iter().find(|a| a.id == f.account_id).filter(|_| accounts.len() > 1).map_or(String::new(), |a| format!(" · {}", a.title())); out.push(keys::Row::entry(format!("folder {}", f.id), t!("Folders and labels"), t!("Go to {}{of}", f.name))) }
    for t in TIMES { out.push(snooze_row(t)) }
    out.extend(crate::scripts::offered(store, cx).into_iter().map(|s| keys::Row::entry(format!("script {}", s.name), t!("Your scripts"), s.name)));
    for (id, label) in [("from-sender", t!("Show only mail from this sender")), ("theme", t!("Change theme…")), ("Add account", ""), ("Settings: AI provider", ""), ("Settings: AI apps", ""), ("Settings: Appearance", ""), ("Settings: Scripts", ""), ("Settings: Snippets", ""), ("Settings: General", ""), ("Settings: Mail", ""), ("Settings: Shortcuts", "")] { if crate::STORE && id == "Settings: Scripts" { continue } out.push(keys::Row::entry(id, t!("More commands"), if label.is_empty() { tr(id) } else { label })) }
    out
}
/// Offered for a key of their own. In English in the saved shortcuts, whatever the language.
const TIMES: [&str; 9] = [mark("in 1 hour"), mark("in 3 hours"), mark("tonight"), mark("tomorrow"), mark("tomorrow 14:00"), mark("weekend"), mark("monday"), mark("next week"), mark("in 1 month")];
pub fn snooze_row(when: &str) -> keys::Row { keys::Row::entry(format!("snooze {when}"), t!("Snooze at once"), t!("Snooze: {when}", when = ugot_core::lang::any(when))) }

/// Done by a key of its own.
pub fn run(this: &mut Ugot, id: &str, window: &mut Window, cx: &mut Context<Ugot>) {
    if let Some(when) = id.strip_prefix("snooze ") {
        let now = now_ms();
        return match crate::when::parse(when, now) { Some(t) => this.act(Act::Snooze(t), &t!("Snoozed until {}", format::future_date(t, now)), window, cx), None => this.say(t!("“{when}” is no time to snooze to"), None, true, cx) }
    }
    match root(this, cx).entries.into_iter().find(|e| e.id == id).map(|e| e.then) {
        Some(Then::Run(f)) => f(this, window, cx),
        Some(Then::Step(f)) => { let s = f(this, cx); super::palette::show(this, s, window, cx) }
        Some(Then::Nothing) | None => this.say(t!("That is not possible here"), None, false, cx),
    }
}
