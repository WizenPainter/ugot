//! Everything the user can do from the keyboard, in one place: the key
//! bindings, the command palette, menus and buttons all use this list.

use gpui_kit::*;
use ugot_core::lang::mark;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmd {
    Next, Previous, NextUnread, First, Last, NextTab, PreviousTab, Mark, MarkRange, MarkDown, MarkUp, MarkAll, Back, Open, PageDown, PageUp,
    Archive, Trash, ToggleRead, ToggleStar, Snooze, MoveToInbox, MoveTo, Label, NewFolder, GoFolder, Undo,
    Compose, Reply, ReplyAll, Forward,
    Person, Details, CopySender, CopyPeople, CopySubject, CopyText,
    Search, Unread, Palette, ShowImages, Refresh, Unsubscribe,
    GoInbox, GoStarred, GoSnoozed, GoDrafts, GoSent, GoArchive, GoTrash,
    MarkRead, MarkUnread,
    Spam, Block, Mute, DeleteMessage, EmptyTrash, EmptySpam, ReadAll, GoSpam, WithFiles, Look, SaveFiles,
    Newsletters, Zero, Timings,
    Find, FindNext, FindPrevious, Print, SavePdf, Source, SaveMail,
    Categorize, ToggleTheme, Larger, Smaller, NormalSize, Summarize, Ask, Settings, Status, Update, Shortcuts, Switch, Sidebar, NewGroup,
    /// The n-th line under Accounts: everything, a group or an account.
    Scope(u8),
    SendLater, Remind, Snippets, IntroReply, GoReminders,
}

#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = ugot, no_json)]
pub struct Do(pub Cmd);

actions!(ugot, [Quit, Hide, Minimize, Zoom, FullScreen, CloseWindow]);

pub struct Command { pub cmd: Cmd, pub label: &'static str, pub keys: &'static [&'static str], pub words: &'static str }

const fn c(cmd: Cmd, label: &'static str, keys: &'static [&'static str], words: &'static str) -> Command { Command { cmd, label, keys, words } }

// Ctrl with Alt types signs on many keyboards, so other systems have other keys here.
const SEARCH: &[&str] = if cfg!(target_os = "macos") { &["/", "cmd-alt-f"] } else { &["/", "cmd-e"] };
const SOURCE: &[&str] = if cfg!(target_os = "macos") { &["cmd-alt-u"] } else { &["cmd-shift-o"] };

pub const COMMANDS: &[Command] = &[
    c(Cmd::Compose, "New message", &["c", "cmd-n"], "write compose email"),
    c(Cmd::Reply, "Reply", &["r", "cmd-r"], "answer"),
    c(Cmd::ReplyAll, "Reply all", &["a", "cmd-shift-r"], "answer everyone"),
    c(Cmd::Forward, "Forward", &["f", "cmd-shift-f"], "send on"),
    c(Cmd::IntroReply, "Reply to an introduction", &[], "intro thank bcc move introducer"),
    c(Cmd::SendLater, "Send later…", &["cmd-shift-l"], "schedule time zone tomorrow plan"),
    c(Cmd::Remind, "Remind me if nobody replies…", &["cmd-shift-h"], "follow up no reply answer nudge waiting"),
    c(Cmd::Snippets, "Insert a snippet…", &[], "template text block canned phrase"),
    c(Cmd::Archive, "Archive", &["e"], "done file"),
    c(Cmd::Trash, "Delete", &["backspace", "delete", "#", "cmd-backspace"], "trash remove bin"),
    c(Cmd::Snooze, "Snooze", &["h"], "later remind"),
    c(Cmd::ToggleStar, "Star or unstar", &["s"], "flag important"),
    c(Cmd::ToggleRead, "Mark read or unread", &["u"], "seen"),
    c(Cmd::MarkRead, "Mark as read", &[], "seen"),
    c(Cmd::MarkUnread, "Mark as unread", &[], "unseen new"),
    c(Cmd::Mark, "Select conversation", &["x"], "mark multiple"),
    c(Cmd::MoveToInbox, "Move to inbox", &["shift-i"], "unarchive restore unsnooze"),
    c(Cmd::MoveTo, "Move to folder…", &["v"], "file label archive"),
    c(Cmd::Label, "Label…", &["t"], "add remove tag gmail folder"),
    c(Cmd::NewFolder, "New folder or label…", &[], "create add"),
    c(Cmd::Categorize, "Always put this sender in…", &["l"], "category tab social promotions updates primary"),
    c(Cmd::Spam, "Report spam", &["!"], "junk phishing scam"),
    c(Cmd::Block, "Block sender…", &[], "ban stop unblock"),
    c(Cmd::Mute, "Mute or unmute conversation", &["shift-m"], "silence ignore quiet"),
    c(Cmd::DeleteMessage, "Delete one message…", &[], "single trash"),
    c(Cmd::ReadAll, "Mark everything here as read", &[], "all seen"),
    c(Cmd::EmptyTrash, "Empty Trash…", &[], "erase forever purge"),
    c(Cmd::EmptySpam, "Empty Spam…", &[], "erase forever purge junk"),
    c(Cmd::Unsubscribe, "Unsubscribe", &["cmd-u"], "newsletter list stop"),
    c(Cmd::Newsletters, "Newsletters…", &["g n"], "unsubscribe bulk senders lists mailing clean up"),
    c(Cmd::Zero, "Get to zero…", &["shift-e"], "inbox empty archive old everything clean up bankruptcy"),
    c(Cmd::ShowImages, "Show images in this conversation", &["i"], "pictures remote load"),
    c(Cmd::Person, "Show the sender’s card", &["p"], "who person contact info vip rename"),
    c(Cmd::Details, "Show who it went to", &["d"], "details to cc bcc header recipients date"),
    c(Cmd::CopySender, "Copy sender address", &["shift-c"], "clipboard email from"),
    c(Cmd::CopyPeople, "Copy all addresses", &[], "clipboard email everyone recipients cc"),
    c(Cmd::CopySubject, "Copy subject", &[], "clipboard title"),
    c(Cmd::Undo, "Undo", &["z", "cmd-z"], "revert back"),
    c(Cmd::Search, "Search mail", SEARCH, "find"),
    c(Cmd::Unread, "Show only unread", &["shift-u"], "filter new unseen"),
    c(Cmd::WithFiles, "Show mail with attachments", &[], "filter files paperclip"),
    c(Cmd::Find, "Find in this conversation", &["cmd-f"], "words message page"),
    c(Cmd::FindNext, "Find next", &["cmd-g"], "again"),
    c(Cmd::FindPrevious, "Find previous", &["cmd-shift-g"], "again"),
    c(Cmd::Look, if cfg!(target_os = "macos") { mark("Quick Look at the attachment") } else { mark("Open the attachment") }, &["cmd-y"], "preview file"),
    c(Cmd::SaveFiles, "Save all attachments…", &[], "download files"),
    c(Cmd::CopyText, "Copy message text", &[], "clipboard body"),
    c(Cmd::Print, "Print…", &["cmd-p"], "paper printer"),
    c(Cmd::SavePdf, "Save as PDF…", &[], "export print file"),
    c(Cmd::Source, "Show original message", SOURCE, "source headers raw"),
    c(Cmd::SaveMail, "Save original as .eml…", &[], "export source file"),
    c(Cmd::Palette, "Command palette", &["cmd-k", "cmd-shift-p"], "actions everything do anything"),
    c(Cmd::Refresh, "Sync now", &["shift-r", "cmd-shift-n"], "check for new mail refresh fetch reload update get"),
    c(Cmd::Next, "Next conversation", &["j", "down"], ""),
    c(Cmd::Previous, "Previous conversation", &["k", "up"], ""),
    c(Cmd::NextUnread, "Next unread conversation", &["n"], "jump"),
    c(Cmd::Open, "Open and mark as read", &["enter", "o"], "read"),
    c(Cmd::PageDown, "Scroll the message down", &["space"], "page"),
    c(Cmd::PageUp, "Scroll the message up", &["shift-space"], "page"),
    c(Cmd::First, "Go to the first conversation", &["g g", "home"], "top newest"),
    c(Cmd::Last, "Go to the last conversation", &["shift-g", "end"], "bottom oldest"),
    c(Cmd::MarkRange, "Select up to here", &["shift-x"], "range multiple extend"),
    c(Cmd::MarkDown, "Select down", &["shift-j", "shift-down"], "range multiple extend"),
    c(Cmd::MarkUp, "Select up", &["shift-k", "shift-up"], "range multiple extend"),
    c(Cmd::MarkAll, "Select all", &["cmd-a"], "everything multiple"),
    c(Cmd::Switch, "Switch account or group", &["y"], "inbox go to"),
    c(Cmd::NextTab, "Next category", &["tab"], ""),
    c(Cmd::PreviousTab, "Previous category", &["shift-tab"], ""),
    c(Cmd::Back, "Clear selection or search", &["escape"], "close"),
    c(Cmd::GoInbox, "Go to Inbox", &["g i"], ""),
    c(Cmd::GoStarred, "Go to Starred", &["g s"], ""),
    c(Cmd::GoSnoozed, "Go to Snoozed", &["g h"], ""),
    c(Cmd::GoReminders, "Go to Waiting for a reply", &["g r"], "reminders follow up nobody answered"),
    c(Cmd::GoDrafts, "Go to Drafts", &["g d"], ""),
    c(Cmd::GoSent, "Go to Sent", &["g t"], ""),
    c(Cmd::GoArchive, "Go to Archive", &["g e"], ""),
    c(Cmd::GoSpam, "Go to Spam", &["g j"], "junk"),
    c(Cmd::GoTrash, "Go to Trash", &["g b"], "bin deleted"),
    c(Cmd::GoFolder, "Go to folder or label…", &["g l"], "open label"),
    c(Cmd::Summarize, "Summarize conversation", &["m"], "ai tldr summary"),
    c(Cmd::Ask, "Ask your mail", &["cmd-j"], "ai question chat assistant do organize clean up"),
    c(Cmd::Settings, "Settings", &["cmd-,"], "preferences accounts ai mcp signature"),
    c(Cmd::Status, "Sync status", &[], "outage offline online connection server health problem outbox"),
    #[cfg(not(feature = "store"))]
    c(Cmd::Update, "Check for updates", &[], "new version upgrade release install"),
    c(Cmd::Shortcuts, "Keyboard shortcuts", &["?"], "keys help cheat sheet hotkeys"),
    c(Cmd::Timings, "Show timings", &[], "speed performance slow milliseconds latency"),
    c(Cmd::Sidebar, "Shrink or show the sidebar", &["cmd-\\"], "collapse hide icons"),
    c(Cmd::NewGroup, "New group of accounts", &[], "folder create inbox"),
    c(Cmd::ToggleTheme, "Switch between light and dark", &[], "theme appearance"),
    c(Cmd::Larger, "Make everything larger", &["cmd-=", "cmd-+"], "zoom size text bigger"),
    c(Cmd::Smaller, "Make everything smaller", &["cmd--"], "zoom size text"),
    c(Cmd::NormalSize, "Normal size", &["cmd-0"], "zoom reset text"),
];

/// About the one open conversation, so only offered while there is one.
pub const ABOUT_ONE: &[Cmd] = &[Cmd::Block, Cmd::DeleteMessage, Cmd::Find, Cmd::Look, Cmd::SaveFiles, Cmd::CopyText, Cmd::Print, Cmd::SavePdf, Cmd::Source, Cmd::SaveMail];

/// Work from anywhere, including while typing.
pub const EVERYWHERE: &[Cmd] = &[Cmd::Palette, Cmd::Compose, Cmd::Search, Cmd::Find, Cmd::FindNext, Cmd::FindPrevious, Cmd::Refresh, Cmd::Ask, Cmd::Settings, Cmd::Sidebar, Cmd::Larger, Cmd::Smaller, Cmd::NormalSize, Cmd::SendLater, Cmd::Remind];

pub fn bind(cx: &mut App) {
    let mut keys = vec![];
    for c in COMMANDS {
        for k in c.keys {
            let global = k.contains("cmd-") && EVERYWHERE.contains(&c.cmd);
            keys.push(KeyBinding::new(k, Do(c.cmd), Some(if global { "Ugot" } else { "Mail" })));
        }
    }
    for n in 1..=9u8 { let k: &'static str = ["cmd-1", "cmd-2", "cmd-3", "cmd-4", "cmd-5", "cmd-6", "cmd-7", "cmd-8", "cmd-9"][n as usize - 1]; keys.push(KeyBinding::new(k, Do(Cmd::Scope(n - 1)), Some("Ugot"))); }
    keys.push(KeyBinding::new("cmd-q", Quit, None));
    if cfg!(target_os = "macos") {
        keys.push(KeyBinding::new("cmd-h", Hide, None));
        keys.push(KeyBinding::new("cmd-m", Minimize, None));
    }
    keys.push(KeyBinding::new("cmd-w", CloseWindow, None));
    cx.bind_keys(keys);
}

/// The first of its keys now, or nothing.
pub fn key_label(cmd: Cmd) -> String { crate::keys::label(&crate::keys::id(cmd)) }

/// The sheet behind "?".
pub const SHEET: &[(&str, &[Cmd])] = &[
    (mark("Move||through the list"), &[Cmd::Next, Cmd::Previous, Cmd::NextUnread, Cmd::First, Cmd::Last, Cmd::Open, Cmd::PageDown, Cmd::PageUp, Cmd::NextTab, Cmd::PreviousTab, Cmd::Unread, Cmd::Back]),
    (mark("Go to"), &[Cmd::Switch, Cmd::GoInbox, Cmd::GoStarred, Cmd::GoSnoozed, Cmd::GoReminders, Cmd::GoDrafts, Cmd::GoSent, Cmd::GoArchive, Cmd::GoSpam, Cmd::GoTrash, Cmd::GoFolder, Cmd::Newsletters]),
    (mark("Handle"), &[Cmd::Archive, Cmd::Trash, Cmd::Snooze, Cmd::ToggleStar, Cmd::ToggleRead, Cmd::MoveToInbox, Cmd::MoveTo, Cmd::Label, Cmd::Categorize, Cmd::Spam, Cmd::Mute, Cmd::Unsubscribe, Cmd::Zero, Cmd::ShowImages, Cmd::Undo]),
    (mark("People"), &[Cmd::Person, Cmd::Details, Cmd::CopySender]),
    (mark("Select"), &[Cmd::Mark, Cmd::MarkRange, Cmd::MarkDown, Cmd::MarkUp, Cmd::MarkAll]),
    (mark("Write"), &[Cmd::Compose, Cmd::Reply, Cmd::ReplyAll, Cmd::Forward, Cmd::IntroReply, Cmd::SendLater, Cmd::Remind, Cmd::Snippets]),
    ("Ugot", &[Cmd::Palette, Cmd::Search, Cmd::Refresh, Cmd::Summarize, Cmd::Ask, Cmd::Settings, Cmd::Shortcuts, Cmd::Sidebar, Cmd::Larger, Cmd::Smaller, Cmd::NormalSize]),
    (mark("Read"), &[Cmd::Find, Cmd::FindNext, Cmd::FindPrevious, Cmd::Look, Cmd::Print, Cmd::Source]),
];

#[cfg(test)]
mod tests {
    use super::{COMMANDS, SHEET};
    #[test]
    fn the_sheet_shows_every_command_with_a_key_once() {
        let shown: Vec<_> = SHEET.iter().flat_map(|s| s.1).collect();
        for c in COMMANDS.iter().filter(|c| !c.keys.is_empty()) { assert_eq!(shown.iter().filter(|s| ***s == c.cmd).count(), 1, "{}", c.label) }
    }
    #[test]
    fn no_key_does_two_things() {
        let mut seen = std::collections::HashMap::new();
        for c in COMMANDS { for k in c.keys { if let Some(o) = seen.insert(*k, c.label) { panic!("{k}: {o} and {}", c.label) } } }
    }
}
