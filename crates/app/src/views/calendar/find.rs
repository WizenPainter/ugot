//! Finding an event by a few letters of what is known about it.

use super::*;

/// So far back and ahead, in days.
const REACH: i64 = 400;
const MOST_FOUND: usize = 40;

/// Every word has to be in it somewhere. Of one that repeats the next is shown, or the last if it is over.
fn find<'a>(all: &'a [(String, Occurrence)], text: &str, now: i64) -> Vec<&'a Occurrence> {
    let text = zones::plain(text);
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() { return vec![] }
    let mut best: Vec<&Occurrence> = vec![];
    let far = |o: &Occurrence| (o.event.end <= now, (o.event.start - now).abs());
    for (_, o) in all.iter().filter(|(t, _)| words.iter().all(|w| t.contains(w))) {
        match best.iter_mut().find(|b| b.event_id == o.event_id) { Some(b) => if far(o) < far(b) { *b = o }, None => best.push(o) }
    }
    best.sort_by_key(|o| far(o));
    best.truncate(MOST_FOUND);
    best
}

impl Ugot {
    pub(super) fn find_event_step(&mut self, cx: &mut Context<Self>) -> Step {
        let now = now_ms();
        let mut all = self.check(self.store.occurrences(now - REACH * MS, now + REACH * MS), cx).unwrap_or_default();
        if !habits::now().declined { all.retain(|o| o.answer != Some(ugot_core::calendar::Answer::No)) }
        let all: Vec<(String, Occurrence)> = all.into_iter().filter(|o| !o.cancelled).map(|o| {
            let e = &o.event;
            let known = [e.title.as_str(), &e.place, &e.notes].into_iter().chain(e.guests.iter().flat_map(|g| [g.name.as_str(), &g.email])).collect::<Vec<_>>().join(" ");
            (zones::plain(&known), o)
        }).collect();
        let z = self.cal.zone().clone();
        let mail = || Entry::new(t!("Mail"), t!("Search all mail"), |this: &mut Ugot, window: &mut Window, cx: &mut Context<Ugot>| { this.go(Place::Mail(ugot_core::View::Inbox), this.scope.clone(), window, cx); this.run(Cmd::Search, window, cx) });
        Step { title: t!("Find an event").into(), placeholder: t!("Title, place or guest").into(), only_typed: true, entries: vec![mail()], typed: Some(Rc::new(move |text| {
            let mut out: Vec<Entry> = find(&all, text, now).into_iter().map(|o| {
                let e = &o.event;
                let one = o.clone();
                let day = if e.all_day { whole_day(e.start) } else { spot(&z, e.start).0 };
                let year = date(day).year() != date(spot(&z, now).0).year();
                let time = if e.all_day { span_of_days(e.start, e.end) } else { span(&z, e.start, e.end) };
                Entry::new(if e.end > now { t!("Coming") } else { t!("Over||of an event") }, named(&e.title), move |this, window, cx| this.show_occurrence(&one, window, cx)).hint(if year { format!("{time} · {}", date(day).year()) } else { time })
            }).collect();
            if out.is_empty() { out.push(Entry::text(t!("No event like that within a year"))) }
            out.push(mail());
            out
        })), ..Default::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn the_next_of_each() {
        let o = |id: i64, title: &str, start: i64| (zones::plain(title), Occurrence { event_id: id, original_start: start, event: EventDraft { title: title.into(), ..blank(1, start, start + 10, false, &Zone::here()) }, answer: None, cancelled: false, join: None, pending: false });
        let all = [o(1, "Café plan", 100), o(1, "Café plan", 200), o(1, "Café plan", 300), o(2, "Plan of the café", 50), o(3, "Lunch", 210)];
        assert_eq!(find(&all, "cafe pl", 150).iter().map(|o| (o.event_id, o.event.start)).collect::<Vec<_>>(), [(1, 200), (2, 50)]);
        assert_eq!(find(&all, "CAFÉ", 900).iter().map(|o| (o.event_id, o.event.start)).collect::<Vec<_>>(), [(1, 300), (2, 50)]);
        assert!(find(&all, " ", 0).is_empty() && find(&all, "cafe lunch", 0).is_empty());
    }
}
