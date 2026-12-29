//! The online meeting of the chosen event: one that the calendar's service makes, a room at Jitsi, or a link of the user's own.
//! It is only a wish or a text until the event is saved.

use super::*;
use super::side::Panel;
use crate::theme::px;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::Role;
use ugot_core::calendar::{meetings::{self, by_id, called, of_calendar, Meeting, Way, SERVICES}, Origin};

fn short(url: &str) -> String { url.trim_start_matches("https://").to_string() }
/// "My room zoom.us/my/ana" or only the link.
fn name_and_link(text: &str) -> Option<(String, String)> {
    let link = text.split_whitespace().find(|w| w.contains('.') && meetings::clean(w).is_ok())?;
    Some((text.split_whitespace().filter(|w| *w != link).collect::<Vec<_>>().join(" "), meetings::clean(link).ok()?))
}

impl Ugot {
    pub(super) fn origin_of(&self, calendar: i64) -> Origin { self.cal.calendars.iter().find(|k| k.id == calendar).map_or(Origin::Ugot, |k| k.origin) }
    /// What an event of this calendar can have: a name for it, what the service is called, and more about it.
    fn meeting_choices(&self, calendar: i64) -> Vec<(String, String, String)> {
        let o = self.origin_of(calendar);
        SERVICES.iter().filter(|s| s.fits(o)).map(|s| (s.id.into(), s.name.into(), match s.way { Way::Calendar { .. } => t!("made with the event").into(), Way::Link(_) => t!("a new room, you sign in there").into() }))
            .chain(self.store.own_links().unwrap_or_default().into_iter().map(|l| { let at = short(&l.url); (l.url, l.name, at) })).collect()
    }
    /// The one that a click adds: the user's choice for this calendar, or that of its service.
    fn first_choice(&self, calendar: i64) -> Option<(String, String)> {
        let first = self.store.first_meeting(calendar).ok().flatten().or_else(|| of_calendar(self.origin_of(calendar)).map(|s| s.id.into()))?;
        self.meeting_choices(calendar).into_iter().find(|c| c.0 == first).map(|c| (c.0, c.1))
    }
    /// How it is now, with what was changed in the panel and not kept yet.
    fn meeting_now(&self, p: &Panel) -> Meeting {
        match p.online {
            Some(true) => Meeting::Waiting,
            None => match self.store.meeting(&p.o) { Ok(m @ (Meeting::Waiting | Meeting::Made { .. })) => m, _ => self.store.way_in(&p.draft).map_or(Meeting::None, Meeting::Written) },
            Some(false) => self.store.way_in(&p.draft).map_or(Meeting::None, Meeting::Written),
        }
    }
    fn choose_meeting(&mut self, what: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.cal.panel else { return };
        let made = matches!(self.store.meeting(&p.o), Ok(Meeting::Waiting | Meeting::Made { .. }));
        let url = match by_id(what).map(|s| &s.way) { Some(Way::Calendar { .. }) => None, Some(Way::Link(f)) => { let r = f(); let Some(u) = self.check(r, cx) else { return }; Some(u) } None => Some(what.to_string()) };
        self.drop_meeting(window, cx);
        if let Some(p) = &mut self.cal.panel { match url { Some(u) => meetings::put_in(&mut p.draft, &u), None => p.online = (!made).then_some(true) } }
        self.show_texts(window, cx);
    }
    /// Takes off what is there now.
    fn drop_meeting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(now) = self.cal.panel.as_ref().map(|p| self.meeting_now(p)) else { return };
        let Some(p) = &mut self.cal.panel else { return };
        match now {
            Meeting::Written(url) => meetings::take_out(&mut p.draft, &url),
            Meeting::Waiting if p.online == Some(true) => p.online = None,
            Meeting::Waiting | Meeting::Made { stays: false, .. } => p.online = Some(false),
            Meeting::Made { .. } | Meeting::None => {}
        }
        self.show_texts(window, cx);
    }
    /// The fields show what the draft says.
    fn show_texts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.cal.panel else { return };
        let (place, notes, a, b) = (p.place.clone(), p.notes.clone(), p.draft.place.clone(), p.draft.notes.clone());
        if place.read(cx).value() != a.as_str() { place.update(cx, |s, cx| s.set_value(a, window, cx)) }
        if notes.read(cx).value() != b.as_str() { notes.update(cx, |s, cx| s.set_value(b, window, cx)) }
        cx.notify()
    }

    // ------------------------------------------------------------ choices

    pub(super) fn meeting_step(&self, p: &Panel) -> Step {
        let calendar = p.draft.calendar_id;
        let mut entries: Vec<Entry> = self.meeting_choices(calendar).into_iter().map(|(what, name, more)| Entry::new("", name, move |this, window, cx| this.choose_meeting(&what, window, cx)).hint(more)).collect();
        entries.push(Entry::step("", t!("Another link of your own…"), |_, _| own_link_step()).words("zoom webex slack huddle discord whereby teams meet link"));
        let name = self.cal.calendars.iter().find(|k| k.id == calendar).map_or(String::new(), |k| k.name.clone());
        entries.push(Entry::step(t!("Settings"), t!("What stands first in {name}…"), move |this, _| this.first_meeting_step(calendar)));
        if !self.store.own_links().unwrap_or_default().is_empty() { entries.push(Entry::step(t!("Settings"), t!("Forget one of your links…"), |this, _| this.forget_link_step())) }
        Step { title: t!("Online meeting").into(), placeholder: t!("Where do you meet?").into(), entries, note: t!("Nothing is made before you save the event.").into(), ..Default::default() }
    }
    fn first_meeting_step(&self, calendar: i64) -> Step {
        let now = self.first_choice(calendar).map(|c| c.0);
        let entries = self.meeting_choices(calendar).into_iter().map(|(what, name, more)| {
            let hint = if now.as_ref() == Some(&what) { t!("now||what is chosen").into() } else { more };
            Entry::new("", name, move |this, _, cx| { let r = this.store.set_first_meeting(calendar, Some(&what)); this.check(r, cx); cx.notify() }).hint(hint)
        }).collect();
        Step { title: t!("Online meeting").into(), placeholder: t!("Which one should a click add?").into(), entries, ..Default::default() }
    }
    fn forget_link_step(&self) -> Step {
        let entries = self.store.own_links().unwrap_or_default().into_iter().map(|l| { let url = l.url.clone(); Entry::new("", l.name, move |this, _, cx| { let r = this.store.forget_own_link(&url); this.check(r, cx); cx.notify() }).hint(short(&l.url)) }).collect();
        Step { title: t!("Online meeting").into(), placeholder: t!("Which link should Ugot forget?").into(), entries, note: t!("Events that have it keep it.").into(), ..Default::default() }
    }

    // ------------------------------------------------------------ drawing

    pub(super) fn meeting_row(&self, p: &Panel, cx: &mut Context<Self>) -> Option<AnyElement> {
        // Only the host decides where people meet.
        if !self.cal.writable(&p.o) || p.o.answer.is_some() { return None }
        let c = cx.theme().colors;
        let service = || of_calendar(self.origin_of(p.draft.calendar_id)).map_or(t!("Online meeting"), |s| s.name).to_string();
        let own = |url: &str| self.store.own_links().unwrap_or_default().into_iter().find(|l| l.url == url).map_or_else(|| called(url), |l| l.name);
        let now = self.meeting_now(p);
        let (label, more, off) = match &now {
            Meeting::None => (None, None, false),
            Meeting::Waiting if p.online == Some(true) => (Some(service()), Some(t!("Made when you save. {}", of_calendar(self.origin_of(p.draft.calendar_id)).map_or("", |s| (s.note)())).trim().to_string()), true),
            Meeting::Waiting => (Some(service()), Some(t!("The link comes with the next look at the calendar").into()), true),
            Meeting::Made { link, stays } => (Some(called(link)), stays.then(|| t!("Stays with the event until you delete it").into()), !stays),
            Meeting::Written(u) => (Some(own(u)), by_id("jitsi").filter(|s| Some(s.name) == meetings::service(u)).map(|s| (s.note)().into()), true),
        };
        let line = |id: &'static str, label: String, muted: bool, run: Rc<dyn Fn(&mut Self, &mut Window, &mut Context<Self>)>, cx: &mut Context<Self>| div().id(id).role(Role::Button).aria_label(label.clone()).test_support().min_w_0().px(px(5.)).ml(px(-5.)).min_h(px(24.)).flex().items_center().rounded(px(4.)).when(muted, |d| d.text_color(c.muted_foreground)).child(div().min_w_0().truncate().child(label))
            .cursor_pointer().focusable().tab_index(0).focus_visible(|s| s.bg(c.muted).border_1().border_color(c.ring)).hover(|s| s.bg(c.muted)).on_click(cx.listener(move |this, _, window, cx| run(this, window, cx)));
        let ask: Rc<dyn Fn(&mut Self, &mut Window, &mut Context<Self>)> = Rc::new(|this, window, cx| this.panel_step(Self::meeting_step, window, cx));
        let stays = matches!(now, Meeting::Made { stays: true, .. });
        let body = match label {
            Some(l) => {
                let name = l.clone();
                h_flex().gap_1().map(|x| if stays { x.child(div().id("event-meeting").aria_label(l.clone()).test_support().min_h(px(24.)).flex().items_center().child(l)) } else { x.child(line("event-meeting", l, false, ask, cx)) })
                    .when(off, |x| x.child(Button::new("event-meeting-off").ghost().xsmall().icon(IconName::X).accessibility_label(t!("Take {name} off")).on_click(cx.listener(|this, _, window, cx| this.drop_meeting(window, cx)))))
            }
            None => match self.first_choice(p.draft.calendar_id) {
                Some((what, name)) => h_flex().gap_1().child(line("event-meeting-add", t!("Add {name}||an online meeting"), true, Rc::new(move |this, window, cx| this.choose_meeting(&what, window, cx)), cx))
                    .child(Button::new("event-meeting-more").ghost().xsmall().icon(IconName::ChevronDown).accessibility_label(t!("Choose another online meeting")).on_click(cx.listener(|this, _, window, cx| this.panel_step(Self::meeting_step, window, cx)))),
                None => h_flex().child(line("event-meeting-add", t!("Add an online meeting").into(), true, ask, cx)),
            },
        };
        Some(h_flex().items_start().gap_2().child(div().flex_none().h(px(24.)).flex().items_center().child(Icon::new(IconName::Video).xsmall().text_color(c.muted_foreground)))
            .child(v_flex().flex_1().min_w_0().child(body).children(more.map(|m| div().min_w_0().text_size(px(12.)).text_color(c.muted_foreground).child(m)))).into_any_element())
    }
}
fn own_link_step() -> Step {
    let read = |text: &str| match name_and_link(text) {
        Some((name, url)) => {
            let (given, name) = (name.clone(), if name.is_empty() { called(&url) } else { name });
            vec![Entry::new("", t!("Add {name}||an online meeting"), { let url = url.clone(); move |this: &mut Ugot, window: &mut Window, cx: &mut Context<Ugot>| { let r = this.store.keep_own_link(&given, &url); if let Some(l) = this.check(r, cx) { this.choose_meeting(&l.url, window, cx) } } }).hint(short(&url))]
        }
        None => vec![Entry::text(t!("Paste the link of a room that is always the same"))],
    };
    Step { title: t!("A link of your own").into(), placeholder: t!("My room zoom.us/my/ana").into(), entries: read(""), only_typed: true, note: t!("From Zoom, Webex, Slack, Discord or any other service, with a name if you like. Ugot offers it again next time.").into(), typed: Some(Rc::new(read)), ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn a_name_and_a_link_in_any_order() {
        let of = |t| name_and_link(t).map(|(a, b)| format!("{a}|{b}"));
        assert_eq!(of("My room zoom.us/my/ana").as_deref(), Some("My room|https://zoom.us/my/ana"));
        assert_eq!(of("https://app.slack.com/huddle/T1/C1 Team").as_deref(), Some("Team|https://app.slack.com/huddle/T1/C1"));
        for no in ["", "My room", "http://zoom.us/j/1", "javascript:a.b"] { assert_eq!(of(no), None, "{no}") }
    }
    /// From the panel to the store: chosen, saved, changed and undone.
    #[gpui_kit::test]
    fn a_meeting_is_kept_with_the_event(cx: &mut TestAppContext) {
        cx.update(|cx| { gpui_kit::init(cx); crate::commands::bind(cx) });
        let store = crate::demo::store().unwrap();
        crate::calendar::demo::fill(&store, false).unwrap();
        let (services, _) = crate::services::Services::start(store.clone(), std::sync::Arc::new(ugot_core::secrets::MemorySecrets::default()), true);
        let (_root, cx) = cx.add_window_view(|window, cx| { let v = cx.new(|cx| Ugot::new(services, window, cx)); gpui_kit::component::Root::new(v, window, cx) });
        let v = _root.read_with(cx, |r, _| r.view().clone().downcast::<Ugot>().unwrap());
        let k = |name: &str| store.calendars().unwrap().into_iter().find(|c| c.name == name).unwrap().id;
        let z = Zone::here();
        let t = moment(&z, spot(&z, now_ms()).0 + 1, 21 * 60);
        let now = || store.occurrences(t, t + 1).unwrap().into_iter().find(|o| o.event.title == "Late call").unwrap();
        for (calendar, own) in [(k("Clients"), false), (k("Studio"), true)] {
            v.update_in(cx, |this, window, cx| {
                this.go_calendar(window, cx);
                this.settle_event(Change::Add(EventDraft { title: "Late call".into(), ..blank(calendar, t, t + 3_600_000, false, &z) }), window, cx);
                this.cal.stale = true;
                this.cal.load(&store).unwrap();
                this.fit_panel(window, cx);
                let first = this.first_choice(calendar);
                if own { assert_eq!(first, None); store.keep_own_link("", "zoom.us/my/ana").unwrap(); store.set_first_meeting(calendar, Some("https://zoom.us/my/ana")).unwrap(); } else { assert_eq!(first.unwrap().1, "Google Meet") }
                let what = this.first_choice(calendar).unwrap().0;
                this.choose_meeting(&what, window, cx);
                assert!(this.cal.panel.as_ref().unwrap().changed());
                assert_eq!(store.meeting(&now()).unwrap(), Meeting::None, "nothing before it is saved");
                assert!(this.save_panel(window, cx));
            });
            assert_eq!(store.meeting(&now()).unwrap(), if own { Meeting::Written("https://zoom.us/my/ana".into()) } else { Meeting::Waiting });
            assert_eq!(now().join.is_some(), own);
            v.update_in(cx, |this, window, cx| { this.undo_last(window, cx); });
            assert_eq!((store.meeting(&now()).unwrap(), now().event.place), (Meeting::None, String::new()));
            store.remove_event(now().event_id, now().original_start, Scope::All).unwrap();
        }
    }
}
