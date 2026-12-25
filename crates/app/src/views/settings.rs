use super::tint;
use crate::ai_apps::{self, AiApp};
use crate::services::Services;
use crate::views::connect::Purpose;
use ugot_ai::{presets, ProviderConfig};
use ugot_core::*;
use gpui_kit::Role;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Icon, Selectable, Sizable};
use gpui_kit::prelude::FluentBuilder;
use crate::theme::px;
use gpui_kit::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab { Accounts, Ai, Apps, Looks, Scripts, General, Mail, Snippets, Keys }

pub enum SettingsEvent { Close, Say(String), Connect(Purpose), Status }

struct Fields {
    base_url: Entity<InputState>, key: Entity<InputState>, model: Entity<InputState>,
    title: Entity<InputState>, group: Entity<InputState>, group_name: Entity<InputState>,
    profile_name: Entity<InputState>, signature: Entity<TextareaState>,
}

actions!(settings, [Leave]);
pub fn bind(cx: &mut App) { cx.bind_keys([KeyBinding::new("escape", Leave, Some("Settings"))]) }

/// A group being made or changed: its name until now, and the ticked accounts.
struct Grouping { was: Option<i64>, members: Vec<i64> }

pub struct Settings {
    pub(super) services: Services,
    pub tab: Tab,
    accounts: Vec<Account>,
    groups: Vec<Group>,
    f: Fields,
    editing: Option<i64>,
    removing: Option<i64>,
    grouping: Option<Grouping>,
    /// Holds the keyboard whenever a field that had it goes away, or no shortcut would work.
    focus: FocusHandle,
    connecting: Option<AiApp>,
    preset: String,
    models: Vec<String>,
    note: Option<(SharedString, bool)>,
    work: Option<Task<()>>,
    pub(super) pickers: Option<super::looks::Pickers>,
    snippets: Option<Entity<super::snippets::Editor>>,
    pub(super) keying: Option<super::keystab::Keying>,
}
impl EventEmitter<SettingsEvent> for Settings {}

/// Gives a group, or a new one, this name and exactly these accounts. The groups inside it stay.
fn regroup(store: &Store, was: Option<i64>, name: &str, members: &[i64]) -> ugot_core::Result<()> {
    let id = match was { Some(id) => { store.rename_group(id, name)?; id } None => store.add_group(name, None)? };
    let outer = store.groups()?.into_iter().find(|g| g.id == id).and_then(|g| g.parent);
    for a in store.accounts()? {
        match (a.group_id == Some(id), members.contains(&a.id)) {
            (true, false) => store.move_item(Item::Account(a.id), Spot::Into(outer))?,
            (false, true) => store.move_item(Item::Account(a.id), Spot::Into(Some(id)))?,
            _ => {}
        }
    }
    Ok(())
}

impl Settings {
    pub fn new(services: Services, tab: Tab, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut field = |hint: &'static str, secret: bool, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx).placeholder(hint).masked(secret));
        let f = Fields {
            base_url: field("http://127.0.0.1:8000/v1", false, cx), key: field(t!("API key"), true, cx), model: field(t!("Model"), false, cx),
            profile_name: field(t!("As others see it"), false, cx),
            title: field(t!("Its address"), false, cx), group: field(t!("None"), false, cx), group_name: field(t!("Work"), false, cx),
            signature: cx.new(|cx| TextareaState::new(window, cx).placeholder(t!("Signature")).auto_grow(2, 8)),
        };
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let config = services.assistant.as_ref().and_then(|a| a.config().ok().flatten());
        let accounts = services.store.accounts().unwrap_or_default();
        let mut this = Self { groups: services.store.groups().unwrap_or_default(), services, tab, accounts, f, editing: None, removing: None, grouping: None, focus, connecting: None,
            preset: String::new(), models: vec![], note: None, work: None, pickers: None, snippets: None, keying: None };
        if let Some(c) = config { this.choose_preset(&c.preset, Some(&c), window, cx) }
        this
    }
    fn load(&mut self) {
        self.accounts = self.services.store.accounts().unwrap_or_default();
        self.groups = self.services.store.groups().unwrap_or_default();
    }
    /// Every group in the order of the sidebar: its id, path and depth.
    fn tree(&self) -> Vec<(i64, String, usize)> {
        groups::tree(&self.groups, &[]).into_iter().filter_map(|l| if let Item::Group(id) = l.item { Some((id, groups::path(&self.groups, Some(id)), l.depth)) } else { None }).collect()
    }
    pub fn refresh(&mut self, services: Services, cx: &mut Context<Self>) {
        self.services = services;
        self.load();
        cx.notify();
    }
    fn text(&self, f: &Entity<InputState>, cx: &App) -> String { f.read(cx).value().trim().to_string() }
    pub(super) fn fail(&mut self, e: impl ToString, cx: &mut Context<Self>) { self.note = Some((e.to_string().into(), true)); cx.notify() }

    // ---------------------------------------------------------- accounts

    fn remove(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(engine) = self.services.engine.clone() else { return self.fail(t!("Not available in the demo mailbox"), cx) };
        self.removing = None;
        cx.spawn(async move |this, cx| {
            let r = engine.remove_account(id).await;
            let _ = this.update(cx, |this, cx| {
                this.load();
                match r { Ok(()) => cx.emit(SettingsEvent::Say(t!("Account removed from {here}", here = crate::words::here()).into())), Err(e) => this.fail(e, cx) }
                cx.notify();
            });
        }).detach();
    }

    /// Escape closes an open form first, then Settings.
    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab == Tab::Snippets && self.snippets.clone().is_some_and(|s| s.update(cx, |s, cx| s.leave(window, cx))) { return }
        if self.stop_asking(cx) { return }
        if self.editing.is_none() && self.grouping.is_none() { return cx.emit(SettingsEvent::Close) }
        (self.editing, self.grouping, self.note) = (None, None, None);
        self.focus.focus(window, cx);
        cx.notify()
    }
    fn edit_account(&mut self, id: Option<i64>, window: &mut Window, cx: &mut Context<Self>) {
        (self.editing, self.grouping, self.note) = (id, None, None);
        self.focus.focus(window, cx);
        if let Some(a) = self.accounts.iter().find(|a| Some(a.id) == id).cloned() {
            for (f, v) in [(&self.f.title, a.label), (&self.f.group, a.group), (&self.f.profile_name, a.name)] { f.update(cx, |s, cx| s.set_value(v, window, cx)) }
            self.f.signature.update(cx, |s, cx| s.set_value(a.signature, window, cx));
        }
        cx.notify()
    }
    fn save_account(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let (title, group, name) = (self.text(&self.f.title, cx), self.text(&self.f.group, cx), self.text(&self.f.profile_name, cx));
        let sig = self.f.signature.read(cx).value().to_string();
        let s = &self.services.store;
        if let Err(e) = s.set_account_place(id, &title, &group).and_then(|()| s.set_account_profile(id, &name, sig.trim_end())) { return self.fail(e, cx) }
        self.editing = None;
        self.load();
        self.focus.focus(window, cx);
        cx.notify()
    }
    fn edit_group(&mut self, g: Option<Grouping>, window: &mut Window, cx: &mut Context<Self>) {
        let name = g.as_ref().and_then(|g| self.groups.iter().find(|x| Some(x.id) == g.was)).map(|g| g.name.clone()).unwrap_or_default();
        self.f.group_name.update(cx, |s, cx| { s.set_value(name, window, cx); if g.is_some() { s.focus(window, cx) } });
        if g.is_none() { self.focus.focus(window, cx) }
        (self.grouping, self.editing, self.note) = (g, None, None);
        cx.notify()
    }
    fn save_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.text(&self.f.group_name, cx);
        let Some(g) = &self.grouping else { return };
        if name.is_empty() { return self.fail(t!("Give the group a name"), cx) }
        if let Err(e) = regroup(&self.services.store, g.was, &name, &g.members) { return self.fail(e, cx) }
        (self.grouping, self.note) = (None, None);
        self.focus.focus(window, cx);
        self.load();
        cx.notify()
    }

    // ----------------------------------------------------------- AI apps

    fn connect_app(&mut self, app: AiApp, cx: &mut Context<Self>) {
        if crate::STORE { return }
        let Ok(exe) = crate::system::program() else { return self.fail(t!("Could not find out where Ugot is"), cx) };
        let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        (self.connecting, self.note) = (Some(app), None);
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { ai_apps::connect(app, &exe, &home) }).await;
            let _ = this.update(cx, |this, cx| {
                this.connecting = None;
                match r { Ok(t) => this.note = Some((t.into(), false)), Err(e) => this.fail(e, cx) }
                cx.notify()
            });
        }).detach();
        cx.notify()
    }

    // ---------------------------------------------------------------- AI

    fn choose_preset(&mut self, id: &str, saved: Option<&ProviderConfig>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = presets().iter().find(|p| p.id == id) else { return };
        self.preset = id.into();
        (self.models, self.note) = (vec![], None);
        let base = saved.map_or(p.base_url.to_string(), |c| c.base_url.clone());
        let model = saved.map_or(p.default_model.to_string(), |c| c.model.clone());
        for (f, v) in [(&self.f.base_url, base), (&self.f.model, model), (&self.f.key, String::new())] { f.update(cx, |s, cx| s.set_value(v, window, cx)) }
        cx.notify();
    }
    fn ai_config(&self, cx: &App) -> (ProviderConfig, Option<String>) {
        (ProviderConfig { preset: self.preset.clone(), base_url: self.text(&self.f.base_url, cx), model: self.text(&self.f.model, cx) },
         Some(self.text(&self.f.key, cx)).filter(|k| !k.is_empty()))
    }
    fn load_models(&mut self, cx: &mut Context<Self>) {
        let Some(ai) = self.services.assistant.clone() else { return };
        let (config, key) = self.ai_config(cx);
        self.note = Some((t!("Connecting…").into(), false));
        self.work = Some(cx.spawn(async move |this, cx| {
            let r = ai.models(config, key).await;
            let _ = this.update(cx, |this, cx| { match r {
                Ok(m) => { this.note = Some((t!("Connected. {} models available.", m.len()).into(), false)); this.models = m }
                Err(e) => this.fail(e, cx),
            } cx.notify() });
        }));
        cx.notify();
    }
    fn save_ai(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ai) = self.services.assistant.clone() else { return };
        let (config, key) = self.ai_config(cx);
        match ai.configure(config, key) {
            Ok(()) => { self.f.key.update(cx, |s, cx| s.set_value("", window, cx)); self.note = Some((t!("Saved").into(), false)); cx.notify() }
            Err(e) => self.fail(e, cx),
        }
    }

    // ----------------------------------------------------------- drawing

    fn accounts_tab(&mut self, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let list = self.accounts.clone();
        v_flex().gap_4()
            .children(list.into_iter().map(|a| {
                let (id, editing, removing) = (a.id, self.editing == Some(a.id), self.removing == Some(a.id));
                let (h, now) = (self.services.store.health(id), now_ms());
                let known = crate::status::Known { health: [(id, h.clone())].into(), ..Default::default() };
                let state = known.problem(&a, now).map_or_else(|| crate::status::lane(&h.receiving, &h, false, now).1, |p| p.1);
                let bad = a.error.is_some() || matches!(a.status, AccountStatus::SignIn | AccountStatus::Error);
                v_flex().gap_2().pb_4().border_b_1().border_color(c.border)
                    .child(h_flex().gap_2()
                        .child(v_flex().flex_1().min_w_0()
                            .child(h_flex().gap_2().child(div().flex_none().size(px(9.)).rounded_full().bg(tint(id))).child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(a.title().to_string()))
                                .when(!a.group.is_empty(), |d| d.child(div().flex_none().text_xs().px(px(6.)).rounded_sm().bg(c.muted).child(a.group.clone()))))
                            .when(!a.label.is_empty(), |d| d.child(div().truncate().child(a.email.clone())))
                            // The names of its servers do not say whose mail this is.
                            .children(ugot_mail::hosts::of(&a.email, &a.settings).filter(|h| h.is_bridge()).map(|h| div().truncate().text_xs().text_color(c.muted_foreground).child(format!("{}  ·  {}", h.name, if ugot_mail::hosts::is_here(&a.settings.incoming.host) { t!("On this computer") } else { &a.settings.incoming.host }))))
                            .child(div().text_xs().text_color(if bad { c.danger } else { c.muted_foreground }).child(state)))
                        .when(bad, |d| { let a = a.clone(); d.child(Button::new(("again", id as usize)).small().primary().label(t!("Sign in")).on_click(cx.listener(move |_, _, _, cx| cx.emit(SettingsEvent::Connect(Purpose::SignIn(a.clone())))))) })
                        .when(a.auth == AuthKind::Password, |d| { let a = a.clone(); d.child(Button::new(("servers", id as usize)).small().ghost().label(t!("Servers")).on_click(cx.listener(move |_, _, _, cx| cx.emit(SettingsEvent::Connect(Purpose::Servers(a.clone())))))) })
                        .child(Button::new(("edit", id as usize)).small().ghost().label(if editing { t!("Cancel") } else { t!("Edit") }).accessibility_label(format!("{} {}", if editing { t!("Cancel") } else { t!("Edit") }, a.title()))
                            .on_click(cx.listener(move |this, _, window, cx| this.edit_account((!editing).then_some(id), window, cx))))
                        .child(Button::new(("remove", id as usize)).small().map(|b| if removing { b.danger().label(t!("Remove from {here}", here = crate::words::here())) } else { b.ghost().label(t!("Remove")) }).on_click(cx.listener(move |this, _, _, cx| {
                            if removing { this.remove(id, cx) } else { this.removing = Some(id); cx.notify() }
                        }))))
                    .when(removing, |d| d.child(div().text_xs().text_color(c.muted_foreground).child(t!("Mail on the server is kept. Changes that have not reached the server yet are lost."))))
                    .when(editing, |d| {
                        let row = |label: &'static str, f: &Entity<InputState>| v_flex().flex_1().gap_1().child(div().text_xs().text_color(c.muted_foreground).child(label)).child(Input::new(f).small().aria_label(label));
                        let now = self.text(&self.f.group, cx).to_lowercase();
                        let choices = std::iter::once(String::new()).chain(self.tree().into_iter().map(|g| g.1));
                        d.child(h_flex().gap_3().items_start().child(row(t!("Name in Ugot"), &self.f.title)).child(row(t!("Group"), &self.f.group)))
                            .child(h_flex().gap_2().flex_wrap().children(choices.map(|g| {
                                let on = g.to_lowercase() == now;
                                let label = if g.is_empty() { t!("No group").to_string() } else { g.clone() };
                                Button::new(SharedString::from(format!("group-{g}"))).xsmall().map(|b| if on { b.primary() } else { b.outline() }).selected(on).label(label)
                                    .on_click(cx.listener(move |this, _, window, cx| { this.f.group.update(cx, |s, cx| s.set_value(g.clone(), window, cx)); cx.notify() }))
                            })))
                            .child(row(t!("Your name, as others see it"), &self.f.profile_name))
                            .child(v_flex().gap_1().child(div().text_xs().text_color(c.muted_foreground).child(t!("Signature"))).child(Textarea::new(&self.f.signature)))
                            .child(h_flex().child(Button::new("save-profile").small().primary().label(t!("Save")).on_click(cx.listener(move |this, _, window, cx| this.save_account(id, window, cx)))))
                    })
            }))
            .child(h_flex().gap_2().child(Button::new("new-account").small().primary().icon(IconName::Mail).label(t!("Add account")).on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Connect(Purpose::Add)))))
                .when(!self.accounts.is_empty(), |d| d.child(Button::new("open-status").small().ghost().label(t!("Sync status")).on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Status))))))
            .when(!self.accounts.is_empty(), |d| d.child(self.groups_section(cx)))
    }

    fn groups_section(&mut self, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let title = |id: &i64| self.accounts.iter().find(|a| a.id == *id).map(|a| a.title().to_string()).unwrap_or_default();
        let fresh = self.grouping.as_ref().is_some_and(|g| g.was.is_none());
        v_flex().gap_3().pt_2()
            .child(h_flex().gap_3().child(v_flex().flex_1().min_w_0().child(div().font_weight(FontWeight::SEMIBOLD).child(t!("Groups"))).child(div().text_xs().text_color(c.muted_foreground).child(t!("One inbox for accounts that belong together, such as work. Drag them in the sidebar to rearrange."))))
                .when(!fresh, |d| d.child(Button::new("new-group").flex_none().small().icon(IconName::Plus).label(t!("New group")).on_click(cx.listener(|this, _, window, cx| this.edit_group(Some(Grouping { was: None, members: vec![] }), window, cx))))))
            .when(fresh, |d| d.child(self.group_form(cx)))
            .children(self.tree().into_iter().map(|(id, name, depth)| {
                if self.grouping.as_ref().is_some_and(|g| g.was == Some(id)) { return self.group_form(cx).into_any_element() }
                let ids: Vec<i64> = self.accounts.iter().filter(|a| a.group_id == Some(id)).map(|a| a.id).collect();
                let members = if ids.is_empty() { t!("No accounts of its own").into() } else { ids.iter().map(title).collect::<Vec<_>>().join(", ") };
                let short = name.rsplit('/').next().unwrap_or(&name).to_string();
                h_flex().gap_2().pl(px(18. * depth as f32)).child(Icon::new(IconName::Folder).small())
                    .child(v_flex().flex_1().min_w_0().child(div().truncate().font_weight(FontWeight::MEDIUM).child(short)).child(div().truncate().text_xs().text_color(c.muted_foreground).child(members)))
                    .child(Button::new(("edit-group", id as usize)).small().ghost().label(t!("Edit")).accessibility_label(t!("Edit group {name}"))
                        .on_click(cx.listener(move |this, _, window, cx| this.edit_group(Some(Grouping { was: Some(id), members: ids.clone() }), window, cx))))
                    .child(Button::new(("drop-group", id as usize)).small().ghost().label(t!("Dissolve")).accessibility_label(t!("Dissolve group {name}"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Err(e) = this.services.store.dissolve_group(id) { return this.fail(e, cx) }
                            this.load();
                            cx.emit(SettingsEvent::Say(t!("{name} is dissolved. Its accounts and mail stay.")));
                            cx.notify()
                        })))
                    .into_any_element()
            }).collect::<Vec<_>>())
    }

    fn group_form(&self, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let Some(g) = &self.grouping else { return div() };
        v_flex().gap_3().p_4().rounded_lg().border_1().border_color(c.border)
            .child(v_flex().gap_1().child(div().text_xs().text_color(c.muted_foreground).child(t!("Group name"))).child(Input::new(&self.f.group_name).small().aria_label(t!("Group name"))))
            .child(v_flex().gap_2().children(self.accounts.iter().map(|a| {
                let id = a.id;
                // An account is in one group at most, so ticking it here takes it out of the other.
                let elsewhere = a.group_id.is_some() && g.was != a.group_id;
                let label = match (a.label.is_empty(), elsewhere) {
                    (true, false) => a.email.clone(), (false, false) => format!("{}  ·  {}", a.label, a.email),
                    (_, true) => t!("{}  (now in {})", a.title(), a.group),
                };
                Checkbox::new(("member", id as usize)).small().checked(g.members.contains(&id)).label(label).accessibility_label(a.title().to_string()).on_click(cx.listener(move |this, on: &bool, _, cx| {
                    if let Some(g) = &mut this.grouping { g.members.retain(|m| *m != id); if *on { g.members.push(id) } }
                    cx.notify()
                }))
            })))
            .child(h_flex().gap_2().child(Button::new("save-group").small().primary().label(t!("Save group")).on_click(cx.listener(|this, _, window, cx| this.save_group(window, cx))))
                .child(Button::new("cancel-group").small().ghost().label(t!("Cancel")).on_click(cx.listener(|this, _, window, cx| this.edit_group(None, window, cx)))))
    }

    fn ai_tab(&mut self, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let chosen = presets().iter().find(|p| p.id == self.preset);
        let hint = |s: String| div().text_color(c.muted_foreground).child(s);
        v_flex().gap_4()
            .child(hint(t!("Used only when you ask for a summary, a draft or an answer. It never sends mail by itself.").into()))
            .child(h_flex().gap_2().flex_wrap().children(presets().iter().map(|p| Button::new(p.id).small().label(p.name).selected(self.preset == p.id)
                .on_click(cx.listener(move |this, _, window, cx| {
                    let saved = this.services.assistant.as_ref().and_then(|a| a.config().ok().flatten()).filter(|s| s.preset == p.id);
                    this.choose_preset(p.id, saved.as_ref(), window, cx)
                })))))
            .when_some(chosen, |d, p| {
                let model = self.f.model.clone();
                d.when(p.local || p.id == "custom", |d| d.child(v_flex().gap_1().child(hint(t!("Server address").into())).child(Input::new(&self.f.base_url).small())))
                    .when(!p.local, |d| d.child(v_flex().gap_1().child(h_flex().child(div().flex_1().child(hint(t!("API key, kept in {keyring}. Leave empty to keep the one saved.", keyring = crate::words::your_keyring()).into())))
                            .children(p.key_url.map(|u| Button::new("get-key").link().xsmall().label(t!("Get a key")).on_click(move |_, _, cx| cx.open_url(u)))))
                        .child(Input::new(&self.f.key).small())))
                    .child(v_flex().gap_1().child(hint(t!("Model").into())).child(h_flex().gap_2().child(div().flex_1().child(Input::new(&self.f.model).small()))
                        .child(Button::new("models").small().label(t!("Connect and list models")).on_click(cx.listener(|this, _, _, cx| this.load_models(cx))))))
                    .when(!self.models.is_empty(), |d| d.child(v_flex().id("model-list").max_h(px(190.)).overflow_y_scroll().border_1().border_color(c.border).rounded_md().p_1()
                        .children(self.models.iter().enumerate().map(|(i, m)| {
                            let (name, model) = (m.clone(), model.clone());
                            div().id(("model", i)).px_2().py_1().rounded_sm().cursor_pointer().hover(|s| s.bg(c.accent)).child(m.clone())
                                .on_click(move |_, window, cx| model.update(cx, |s, cx| s.set_value(name.clone(), window, cx)))
                        }))))
                    // Sending mail to another company needs a plain yes.
                    .when(!p.local, |d| d.child(hint(t!("When you ask for something, the mail it is about is sent to {}, under their terms. Nothing is sent until you ask.", if p.id == "custom" { t!("the server above") } else { p.name }))))
                    .child(h_flex().child(Button::new("save-ai").small().primary().label(if p.local { t!("Save") } else { t!("Allow and save") }).on_click(cx.listener(|this, _, window, cx| this.save_ai(window, cx)))))
            })
    }

    fn apps_tab(&mut self, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let s = &self.services.store;
        let on = s.setting::<bool>(ugot_mcp::ENABLED).ok().flatten().unwrap_or(false);
        let allowed = s.setting::<Vec<i64>>(ugot_mcp::ACCOUNTS).ok().flatten();
        let organize = s.setting::<bool>(ugot_mcp::ORGANIZE).ok().flatten().unwrap_or(false);
        v_flex().gap_4()
            .child(Switch::new("mcp").checked(on).label(t!("Let AI apps on {here} use Ugot (MCP)", here = crate::words::here())).on_click(cx.listener(|this, v: &bool, _, cx| {
                if let Err(e) = this.services.store.set_setting(ugot_mcp::ENABLED, v) { this.fail(e, cx) }
                cx.notify()
            })))
            .child(div().text_color(c.muted_foreground).child(t!("Apps such as Claude can then search and read your mail and write drafts. They can never send: you do that here. What they read may go to the company behind that app.")))
            .when(on, |d| d
                .child(v_flex().gap_2()
                    .child(Switch::new("mcp-organize").checked(organize).label(t!("Let them organize mail")).on_click(cx.listener(|this, v: &bool, _, cx| {
                        if let Err(e) = this.services.store.set_setting(ugot_mcp::ORGANIZE, v) { this.fail(e, cx) }
                        cx.notify()
                    })))
                    .child(div().text_color(c.muted_foreground).child(t!("They can then archive, delete, star, snooze and mark mail, and name or group your accounts. Deleted mail goes to the Trash. An email can contain text meant to trick an AI into doing such things, so keep this off if you do not need it."))))
                .child(v_flex().gap_2().child(div().font_weight(FontWeight::MEDIUM).child(t!("Accounts they can use"))).children(self.accounts.iter().map(|a| {
                    let (id, all) = (a.id, self.accounts.iter().map(|a| a.id).collect::<Vec<_>>());
                    let now = allowed.clone().unwrap_or_else(|| all.clone());
                    Switch::new(("allow", id as usize)).small().checked(now.contains(&id)).label(if a.label.is_empty() { a.email.clone() } else { format!("{}  ·  {}", a.label, a.email) }).on_click(cx.listener(move |this, v: &bool, _, cx| {
                        let mut list = now.clone();
                        list.retain(|x| *x != id);
                        if *v { list.push(id) }
                        if let Err(e) = this.services.store.set_setting(ugot_mcp::ACCOUNTS, &list) { this.fail(e, cx) }
                        cx.notify()
                    }))
                })))
                .child(v_flex().gap_2().child(div().font_weight(FontWeight::MEDIUM).child(t!("Connect")))
                    .child(div().text_color(c.muted_foreground).child(if crate::STORE { t!("Copy the setup and paste it into the app’s MCP settings.") } else { t!("Adds Ugot to the app’s own settings.") }))
                    .child(h_flex().gap_2().flex_wrap().children(AiApp::ALL.into_iter().filter(|_| !crate::STORE).map(|app| Button::new(app.name()).small().outline().label(app.name()).accessibility_label(t!("Connect {}", app.name()))
                        .loading(self.connecting == Some(app)).disabled(self.connecting.is_some()).on_click(cx.listener(move |this, _, _, cx| this.connect_app(app, cx)))))
                        .child(Button::new("copy-setup").small().ghost().label(if crate::STORE { t!("Copy setup") } else { t!("Copy setup for another app") }).on_click(cx.listener(|this, _, _, cx| match crate::system::program() {
                            Ok(exe) => { cx.write_to_clipboard(ClipboardItem::new_string(ai_apps::setup(&exe))); cx.emit(SettingsEvent::Say(t!("Copied. Paste it into the app’s MCP settings.").into())) }
                            Err(e) => this.fail(e, cx),
                        }))))))
    }

    fn general_tab(&mut self, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let images = self.services.store.setting::<bool>("always_images").ok().flatten().unwrap_or(false);
        let chosen: String = self.services.store.setting(crate::LANGUAGE).ok().flatten().unwrap_or_default();
        let languages = std::iter::once(("", t!("Same as {system}", system = crate::words::system()))).chain(ugot_core::lang::ALL.iter().map(|l| (l.code, l.name.to_string())));
        v_flex().gap_4()
            .child(div().font_weight(FontWeight::MEDIUM).child(t!("Language")))
            .child(h_flex().flex_wrap().gap_2().children(languages.map(|(code, name)| Button::new(SharedString::from(format!("language-{code}"))).small().outline().label(name).selected(chosen == code)
                .on_click(cx.listener(move |this, _, _, cx| crate::change_language(&this.services.store, code, cx))))))
            .child(div().text_color(muted).pb_4().border_b_1().border_color(cx.theme().border).child(t!("Your mail stays in the language it was written in.")))
            .child(Switch::new("images").checked(images).label(t!("Always show remote images")).on_click(cx.listener(|this, v: &bool, _, cx| { let _ = this.services.store.set_setting("always_images", v); cx.notify() })))
            .child(div().text_color(muted).child(t!("Senders can use images to see when and where you open a message.")))
            .child(self.trouble_switch(cx))
            .when(!crate::STORE, |d| d.child(self.update_switch(cx)))
            .child(h_flex().gap_2().pt_4().border_t_1().border_color(cx.theme().border)
                .child(Button::new("privacy").small().outline().label(t!("Privacy policy")).on_click(|_, _, cx| cx.open_url("https://ugotmai.co/privacy")))
                .child(Button::new("write-us").small().ghost().label("hello@ugotmai.co").accessibility_label(t!("Copy the address for questions")).on_click(cx.listener(|_, _, _, cx| { cx.write_to_clipboard(ClipboardItem::new_string("hello@ugotmai.co".into())); cx.emit(SettingsEvent::Say(t!("Address copied").into())) }))))
            .child(self.inbox_tabs(cx))
    }

    fn update_switch(&self, cx: &mut Context<Self>) -> Div {
        let (c, key) = (cx.theme().colors, crate::updates::KEY);
        v_flex().gap_4().pt_4().border_t_1().border_color(c.border)
            .child(Switch::new("updates").checked(self.services.store.setting::<bool>(key).ok().flatten().unwrap_or(true)).label(t!("Look for a new version once a day")).on_click(cx.listener(move |this, v: &bool, _, cx| { let _ = this.services.store.set_setting(key, v); cx.notify() })))
            .child(div().text_color(c.muted_foreground).child(t!("This is Ugot {}. It asks GitHub for the newest version number and sends nothing about you. {}", env!("CARGO_PKG_VERSION"), if cfg!(target_os = "macos") { t!("Nothing is installed until you click Update.") } else { t!("It installs nothing by itself.") })))
    }

    fn trouble_switch(&self, cx: &mut Context<Self>) -> Div {
        let (c, key) = (cx.theme().colors, ugot_mail::health::NOTIFY);
        v_flex().gap_4().pt_4().border_t_1().border_color(c.border)
            .child(Switch::new("notify-trouble").checked(self.services.store.setting::<bool>(key).ok().flatten().unwrap_or(true)).label(t!("Tell me when mail stops coming in or going out")).on_click(cx.listener(move |this, v: &bool, _, cx| { let _ = this.services.store.set_setting(key, v); cx.notify() })))
            .child(div().text_color(c.muted_foreground).child(t!("One notification when an account gets no mail for 15 minutes while {here} is online, one when it works again, and one for a message that could not be sent.", here = crate::words::here())))
    }

    fn inbox_tabs(&self, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        v_flex().gap_4().pt_4().border_t_1().border_color(c.border)
            .child(v_flex().gap_1().child(div().font_weight(FontWeight::MEDIUM).child(t!("Inbox tabs")))
                .child(div().text_color(c.muted_foreground).child(t!("Mail without a tab of its own is in Other, or in the first tab if Other is off. Nothing is hidden."))))
            .children(self.accounts.iter().map(|a| {
                let (id, microsoft, usual) = (a.id, a.provider == Provider::Microsoft, a.tabs == a.provider.tabs());
                v_flex().gap_2()
                    .child(h_flex().h(px(24.)).gap_2().child(div().min_w_0().truncate().child(a.title().to_string())).child(div().flex_1())
                        .when(!usual, |d| d.child(Button::new(("tabs-usual", id as usize)).ghost().xsmall().label(t!("Back to the usual tabs")).on_click(cx.listener(move |this, _, _, cx| this.set_tabs(id, None, cx))))))
                    .child(h_flex().flex_wrap().gap_x_4().gap_y_2().children(Category::ALL.iter().filter(|t| **t != Category::Primary).map(|t| {
                        let (t, tabs) = (*t, a.tabs.clone());
                        Switch::new(SharedString::from(format!("tab-{id}-{}", t.as_str()))).small().checked(tabs.contains(&t)).label(t.title()).on_click(cx.listener(move |this, v: &bool, _, cx| {
                            let mut tabs = tabs.clone();
                            tabs.retain(|x| *x != t);
                            if *v { tabs.push(t) }
                            this.set_tabs(id, Some(tabs), cx)
                        }))
                    })))
                    .when(microsoft, |d| d.child(div().text_xs().text_color(c.muted_foreground).child(t!("Outlook does not share its Focused and Other lists over IMAP, so Ugot sorts by its own rules and may differ. To move a sender, use “Always put this sender in…” on a message."))))
            }))
    }
    fn set_tabs(&mut self, id: i64, tabs: Option<Vec<Category>>, cx: &mut Context<Self>) {
        // The usual ones are stored as such, and so follow the provider.
        let usual = self.accounts.iter().find(|a| a.id == id).map(|a| a.provider.tabs());
        let tabs = tabs.filter(|t| usual.is_none_or(|u| u.len() != t.len() + usize::from(!t.contains(&Category::Primary)) || !t.iter().all(|x| u.contains(x))));
        if let Err(e) = self.services.store.set_account_tabs(id, tabs.as_deref()) { return self.fail(e, cx) }
        self.load();
        cx.notify()
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.theme().colors;
        let body = match self.tab { Tab::Accounts => self.accounts_tab(cx), Tab::Ai => self.ai_tab(cx), Tab::Apps => self.apps_tab(cx), Tab::Looks => self.looks_tab(window, cx), Tab::Scripts => self.scripts_tab(cx), Tab::General => self.general_tab(cx), Tab::Mail => self.mail_tab(cx), Tab::Snippets => { let (store, back) = (self.services.store.clone(), self.focus.clone()); div().child(self.snippets.get_or_insert_with(|| cx.new(|cx| super::snippets::Editor::new(store, back, window, cx))).clone()) }, Tab::Keys => self.keys_tab(window, cx) };
        v_flex().size_full().key_context("Settings").track_focus(&self.focus).on_action(cx.listener(|this, _: &Leave, window, cx| this.leave(window, cx)))
            .child(h_flex().h(px(52.)).flex_none().px_6().map(crate::window::strip)
                .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(t!("Settings")))
                .child(Button::new("close-settings").ghost().small().icon(IconName::X).tooltip(t!("Close")).on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Close)))))
            .child(h_flex().flex_none().flex_wrap().px_6().gap_x_5().border_b_1().border_color(c.border).children([(Tab::Accounts, t!("Accounts")), (Tab::Ai, t!("AI provider")), (Tab::Apps, t!("AI apps")), (Tab::Looks, t!("Appearance")), (Tab::Keys, t!("Shortcuts")), (Tab::Scripts, t!("Scripts")), (Tab::General, t!("General")), (Tab::Mail, t!("Mail")), (Tab::Snippets, t!("Snippets"))].into_iter().filter(|t| !(crate::STORE && t.0 == Tab::Scripts)).map(|(t, label)| {
                let on = self.tab == t;
                div().id(label).flex_none().whitespace_nowrap().role(Role::Tab).aria_label(label).aria_selected(on).py_2().cursor_pointer().border_b_2().border_color(if on { c.primary } else { transparent_black() }).text_color(if on { c.foreground } else { c.muted_foreground }).child(label)
                    .on_click(cx.listener(move |this, _, window, cx| { this.tab = t; this.note = None; this.keying = None; this.focus.focus(window, cx); cx.notify() })).test_support()
            })))
            .child(div().id("settings-body").flex_1().min_h_0().overflow_y_scroll().child(v_flex().px_6().py_5().max_w(px(640.)).gap_4()
                .child(body)
                .children(self.note.clone().map(|(t, bad)| div().text_color(if bad { c.danger } else { c.muted_foreground }).child(t)))))
            .children(self.key_question(cx))
    }
}


#[cfg(test)]
mod tests {
    use super::regroup;
    use ugot_core::*;
    #[test]
    fn groups_can_be_renamed_changed_and_dissolved() {
        let s = Store::open_in_memory().unwrap();
        let e = Endpoint::new("h", 1, Security::Tls);
        let ids: Vec<i64> = ["a@x.dev", "b@x.dev", "c@x.dev"].iter().map(|m| s.save_account(NewAccount { email: m.to_string(), name: "".into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings::imap(e.clone(), e.clone(), "u") }).unwrap().id).collect();
        let now = || s.accounts().unwrap().into_iter().map(|a| a.group).collect::<Vec<_>>();
        s.set_account_place(ids[0], "Studio", "").unwrap();
        regroup(&s, None, "work", &ids[..2]).unwrap();
        let id = s.groups().unwrap()[0].id;
        regroup(&s, Some(id), "Work", &ids[..2]).unwrap();
        assert_eq!(now(), ["Work", "Work", ""]);
        let inside = s.add_group("Clients", Some(id)).unwrap();
        regroup(&s, Some(inside), "Clients", &ids[1..2]).unwrap();
        regroup(&s, Some(id), "Work", &ids[2..]).unwrap();
        assert_eq!(now(), ["", "Work/Clients", "Work"]);
        regroup(&s, Some(inside), "Clients", &[]).unwrap();
        assert_eq!(now(), ["", "Work", "Work"]);
        assert_eq!(s.accounts().unwrap()[0].label, "Studio");
    }
}
