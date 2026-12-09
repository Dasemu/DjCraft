//! Accessibility of the window (AGENTS.md rule 21; `docs/ACCESSIBILITY.md`).
//!
//! What custom-drawn controls tell assistive technology (role, a translated name that starts with
//! the visible label, value and state), their keys when focused, the focus ring, F6 regions,
//! windows that take focus when they open and give it back when they close, keyboard context
//! menus, and the live region that announces changes made away from focus.
//!
//! Every change a control makes still goes through the registered commands its mouse path runs;
//! this module only decides *when* (which key) and says *what* (the accessibility node).

use super::theme;
use crate::app::{deck_letter, DjCraftApp};
use djcraft_i18n::{msg, tr, trf};
use egui::accesskit::{self, Role};
use egui::{Context, EventFilter, Id, Key, Rect, Response, Ui};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------------------------
// Names, roles, values, states
// ---------------------------------------------------------------------------------------------

/// Writes to the accessibility node of `id` (nothing while AccessKit is off).
fn node(ctx: &Context, id: Id, f: impl FnOnce(&mut accesskit::Node)) {
    let _ = ctx.accesskit_node_builder(id, f);
}

fn bounds(rect: Rect) -> accesskit::Rect {
    accesskit::Rect {
        x0: f64::from(rect.min.x),
        y0: f64::from(rect.min.y),
        x1: f64::from(rect.max.x),
        y1: f64::from(rect.max.y),
    }
}

/// A push button: its role and name.
pub fn button(resp: &Response, name: &str) {
    let enabled = resp.enabled();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, name));
    // A momentary button drawn with the toggle widget has no pressed state.
    node(&resp.ctx, resp.id, |n| n.clear_toggled());
}

/// The value of a stock slider as a person reads it ("72 %").
pub fn value_text(resp: &Response, text: &str) {
    node(&resp.ctx, resp.id, |n| n.set_value(text));
}

/// A toggle button: its role, name and pressed state.
pub fn toggle(resp: &Response, name: &str, on: bool) {
    let enabled = resp.enabled();
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, on, name));
}

/// Names a control in a builder chain: `ui.small_button("×2").named(&name).clicked()`.
pub trait Named: Sized {
    /// A push button named `name`.
    fn named(self, name: &str) -> Self;
    /// A text field, combo box or value field named `name` (role and value stay egui's).
    fn labelled(self, name: &str) -> Self;
}

impl Named for Response {
    fn named(self, name: &str) -> Self {
        button(&self, name);
        self
    }

    fn labelled(self, label: &str) -> Self {
        name(&self, label);
        self
    }
}

/// A combo box: its name and the chosen value.
pub fn combo(resp: &Response, name: &str, value: &str) {
    let enabled = resp.enabled();
    resp.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, enabled, name);
        info.current_text_value = Some(value.to_string());
        info
    });
}

/// What a control does beyond its name, and its keys (read after the name and value).
pub fn describe(resp: &Response, text: &str) {
    node(&resp.ctx, resp.id, |n| n.set_description(text));
}

/// Names a stock control whose visible label is somewhere else (a hint text, a column header).
pub fn name(resp: &Response, name: &str) {
    node(&resp.ctx, resp.id, |n| n.set_label(name));
}

/// The value of a slider-like control, in user terms.
pub struct SliderValue<'a> {
    /// Translated name: the visible label first, then the deck or channel.
    pub name: &'a str,
    pub value: f64,
    pub min: f64,
    pub max: f64,
    /// One arrow-key step.
    pub step: f64,
    /// The value as a person reads it ("−3.0 dB", "52 %", "+2.50 %").
    pub text: String,
}

/// A 0–1 control read as a percentage.
pub fn percent(name: &str, v: f32) -> SliderValue<'_> {
    SliderValue {
        name,
        value: f64::from(v),
        min: 0.0,
        max: 1.0,
        step: 0.02,
        text: trf!("{value} %", value = format!("{:.0}", v * 100.0)),
    }
}

/// A control read in decibels.
pub fn decibels(name: &str, db: f32, min: f32, max: f32) -> SliderValue<'_> {
    SliderValue {
        name,
        value: f64::from(db),
        min: f64::from(min),
        max: f64::from(max),
        step: f64::from((max - min) / 50.0),
        text: trf!("{value} dB", value = format!("{db:+.1}")),
    }
}

/// A slider, knob or fader: role, name, numeric value and its range, and the value as text.
pub fn slider(resp: &Response, v: &SliderValue<'_>) {
    let enabled = resp.enabled();
    resp.widget_info(|| {
        let mut info = egui::WidgetInfo::slider(enabled, v.value, v.name);
        info.current_text_value = Some(v.text.clone());
        info
    });
    node(&resp.ctx, resp.id, |n| {
        n.set_min_numeric_value(v.min);
        n.set_max_numeric_value(v.max);
        n.set_numeric_value_step(v.step);
        n.add_action(accesskit::Action::Increment);
        n.add_action(accesskit::Action::Decrement);
    });
}

/// A node for a drawn surface that has no widget of its own (a meter, a picture, a marker):
/// `role`, `name`, an optional value text, at `rect`.
pub fn surface(ctx: &Context, id: Id, rect: Rect, role: Role, name: &str, value: Option<&str>) {
    node(ctx, id, |n| {
        n.set_role(role);
        n.set_label(name);
        n.set_bounds(bounds(rect));
        if let Some(v) = value {
            n.set_value(v);
        }
    });
}

/// A scroll area's own nodes, once it has something to scroll (the content it lets you drag and
/// its scroll bar), named after the list it scrolls, so a long list has no unnamed control.
pub fn scroll_area<R>(ctx: &Context, out: &egui::scroll_area::ScrollAreaOutput<R>, list: &str) {
    let scrolls = out.content_size.y > out.inner_rect.height() || out.content_size.x > out.inner_rect.width();
    if !scrolls {
        return;
    }
    node(ctx, out.id.with("area"), |n| {
        n.set_role(Role::ScrollView);
        n.set_label(list);
    });
    for d in 0..2usize {
        let name = trf!("{list} scroll bar", list = list);
        node(ctx, out.id.with(d), |n| {
            n.set_role(Role::ScrollBar);
            n.set_label(name);
        });
    }
}

/// A level meter (no focus: its value is read, not announced).
pub fn meter(ctx: &Context, id: Id, rect: Rect, name: &str, db: f32) {
    let text = if db <= -59.5 { tr("silent").to_string() } else { trf!("{db} dB", db = format!("{db:.0}")) };
    node(ctx, id, |n| {
        n.set_role(Role::Meter);
        n.set_label(name);
        n.set_bounds(bounds(rect));
        n.set_min_numeric_value(-60.0);
        n.set_max_numeric_value(0.0);
        n.set_numeric_value(f64::from(db.clamp(-60.0, 0.0)));
        n.set_value(text);
    });
}

/// Runs `f` with the region node `id` (role, name) as the accessibility parent of what it draws.
pub fn group<R>(ctx: &Context, id: Id, role: Role, name: &str, f: impl FnOnce() -> R) -> R {
    // The parent must exist before a child is added under it.
    let exists = ctx
        .accesskit_node_builder(id, |n| {
            n.set_role(role);
            n.set_label(name);
        })
        .is_some();
    if exists {
        ctx.with_accessibility_parent(id, f)
    } else {
        f()
    }
}

/// A grouped region's bounds, once it is drawn.
pub fn group_bounds(ctx: &Context, id: Id, rect: Rect) {
    node(ctx, id, |n| n.set_bounds(bounds(rect)));
}

/// The node of the scrolling track table, its rows and cells.
pub mod table {
    use super::*;

    /// Column header `index` (0-based) with its sort direction.
    pub fn header(resp: &Response, name: &str, index: usize, sorted: Option<bool>) {
        let enabled = resp.enabled();
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, name));
        node(&resp.ctx, resp.id, |n| {
            n.set_role(Role::ColumnHeader);
            n.set_column_index(index);
            if let Some(desc) = sorted {
                n.set_sort_direction(if desc {
                    accesskit::SortDirection::Descending
                } else {
                    accesskit::SortDirection::Ascending
                });
            }
        });
    }

    /// A row (focusable, selectable) and its cells, named "<column> <value>".
    pub fn row(resp: &Response, index: usize, selected: bool, name: &str, cells: &[(String, String, Rect)]) {
        let enabled = resp.enabled();
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, enabled, name));
        node(&resp.ctx, resp.id, |n| {
            n.set_role(Role::Row);
            n.set_row_index(index);
            n.set_selected(selected);
        });
        resp.ctx.with_accessibility_parent(resp.id, || {
            for (c, (column, value, rect)) in cells.iter().enumerate() {
                node(&resp.ctx, resp.id.with(("cell", c)), |n| {
                    n.set_role(Role::Cell);
                    n.set_label(trf!("{column}: {value}", column = column, value = value));
                    n.set_value(value.as_str());
                    n.set_column_index(c);
                    n.set_row_index(index);
                    n.set_bounds(bounds(*rect));
                });
            }
        });
    }

    /// The table around the rows: its name, size and the columns.
    pub fn frame(ctx: &Context, id: Id, rect: Rect, name: &str, rows: usize, columns: usize) {
        node(ctx, id, |n| {
            n.set_role(Role::Table);
            n.set_label(name);
            n.set_row_count(rows);
            n.set_column_count(columns);
            n.set_bounds(bounds(rect));
        });
    }
}

// ---------------------------------------------------------------------------------------------
// Keys of focused controls
// ---------------------------------------------------------------------------------------------

/// Arrow-key, page and fine steps of a slider-like control (in its own units).
#[derive(Clone, Copy, Debug)]
pub struct Steps {
    pub step: f32,
    pub fine: f32,
    pub page: f32,
}

impl Steps {
    /// Steps for a range: 1/50 per arrow, 1/250 with Shift, 1/10 per page.
    pub fn of_range(min: f32, max: f32) -> Self {
        let r = (max - min).abs().max(1e-6);
        Self { step: r / 50.0, fine: r / 250.0, page: r / 10.0 }
    }
}

/// Keeps the arrow keys on a focused control (they change its value) instead of moving focus.
pub fn keep_arrows(resp: &Response) {
    if resp.has_focus() {
        resp.ctx.memory_mut(|m| {
            m.set_focus_lock_filter(
                resp.id,
                EventFilter { horizontal_arrows: true, vertical_arrows: true, tab: false, escape: false },
            );
        });
    }
}

/// The value a focused slider-like control moves to: Up/Right one step up, Down/Left one step
/// down (Shift: fine), PageUp/PageDown a page, Home the minimum, End the maximum, Delete or
/// Backspace the default (what a double-click does). Assistive technology's increment and
/// decrement actions work without focus. `None` when nothing changes.
pub fn slider_keys(
    resp: &Response,
    value: f32,
    min: f32,
    max: f32,
    default: f32,
    steps: Steps,
) -> Option<f32> {
    let ctx = &resp.ctx;
    let (inc, dec) = ctx.input(|i| {
        (
            i.has_accesskit_action_request(resp.id, accesskit::Action::Increment),
            i.has_accesskit_action_request(resp.id, accesskit::Action::Decrement),
        )
    });
    let mut delta = 0.0;
    if inc {
        delta += steps.step;
    }
    if dec {
        delta -= steps.step;
    }
    let mut target = None;
    if resp.has_focus() {
        keep_arrows(resp);
        ctx.input(|i| {
            let step = if i.modifiers.shift { steps.fine } else { steps.step };
            for _ in 0..i.num_presses(Key::ArrowUp) + i.num_presses(Key::ArrowRight) {
                delta += step;
            }
            for _ in 0..i.num_presses(Key::ArrowDown) + i.num_presses(Key::ArrowLeft) {
                delta -= step;
            }
            for _ in 0..i.num_presses(Key::PageUp) {
                delta += steps.page;
            }
            for _ in 0..i.num_presses(Key::PageDown) {
                delta -= steps.page;
            }
            if i.key_pressed(Key::Home) {
                target = Some(min);
            } else if i.key_pressed(Key::End) {
                target = Some(max);
            } else if i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace) {
                target = Some(default);
            }
        });
    }
    let (lo, hi) = (min.min(max), min.max(max));
    let new = target.unwrap_or(value + delta).clamp(lo, hi);
    ((new - value).abs() > f32::EPSILON).then_some(new)
}

/// Space or Enter held on a focused momentary control (CUE, a pad, reverse): `Some(true)` on the
/// press, `Some(false)` on the release (also when focus moved away while the key was down).
pub fn key_hold(resp: &Response) -> Option<bool> {
    let held_id = resp.id.with("a11y-key-held");
    let held = resp.ctx.data(|d| d.get_temp::<bool>(held_id)).unwrap_or(false);
    let (pressed, released) = resp.ctx.input(|i| {
        let press = [Key::Space, Key::Enter].iter().any(|k| {
            i.events
                .iter()
                .any(|e| matches!(e, egui::Event::Key { key, pressed: true, repeat: false, .. } if key == k))
        });
        (press, i.key_released(Key::Space) || i.key_released(Key::Enter))
    });
    if !held && pressed && resp.has_focus() {
        resp.ctx.data_mut(|d| d.insert_temp(held_id, true));
        return Some(true);
    }
    if held && (released || !resp.ctx.input(|i| i.key_down(Key::Space) || i.key_down(Key::Enter))) {
        resp.ctx.data_mut(|d| d.insert_temp(held_id, false));
        return Some(false);
    }
    None
}

/// Whether Space or Enter is held on this control (see [`key_hold`]).
pub fn key_held(resp: &Response) -> bool {
    resp.ctx.data(|d| d.get_temp::<bool>(resp.id.with("a11y-key-held"))).unwrap_or(false)
}

/// Left or Right held on a focused control, without Shift: `Some(-1)` or `Some(1)` on the press,
/// `Some(0)` on the release (also when focus moved away while the key was down).
pub fn arrow_hold(resp: &Response) -> Option<i8> {
    let held_id = resp.id.with("a11y-arrow-held");
    let held = resp.ctx.data(|d| d.get_temp::<i8>(held_id)).unwrap_or(0);
    if resp.has_focus() {
        keep_arrows(resp);
    }
    let (left, right, shift, down) = resp.ctx.input(|i| {
        let pressed = |k: Key| {
            i.events
                .iter()
                .any(|e| matches!(e, egui::Event::Key { key, pressed: true, repeat: false, .. } if *key == k))
        };
        (
            pressed(Key::ArrowLeft),
            pressed(Key::ArrowRight),
            i.modifiers.shift,
            i.key_down(Key::ArrowLeft) || i.key_down(Key::ArrowRight),
        )
    });
    if held == 0 && resp.has_focus() && !shift && (left || right) {
        let dir = if right { 1 } else { -1 };
        resp.ctx.data_mut(|d| d.insert_temp(held_id, dir));
        return Some(dir);
    }
    if held != 0 && !down {
        resp.ctx.data_mut(|d| d.insert_temp(held_id, 0_i8));
        return Some(0);
    }
    None
}

/// Shift+F10 on a focused control: the keyboard's right-click.
pub fn secondary_key(resp: &Response) -> bool {
    resp.has_focus() && resp.ctx.input(|i| i.modifiers.shift && i.key_pressed(Key::F10))
}

/// A menu button's menu closed (by Escape, a choice or a click elsewhere) while focus was in it:
/// focus goes back to the button. `open` is whether the menu was drawn this frame.
pub fn menu_focus_back(resp: &Response, open: bool) {
    let was_id = resp.id.with("a11y-menu-open");
    let was = resp.ctx.data(|d| d.get_temp::<bool>(was_id)).unwrap_or(false);
    resp.ctx.data_mut(|d| d.insert_temp(was_id, open));
    if was && !open && resp.ctx.memory(|m| m.focused()).is_none() {
        resp.request_focus();
    }
}

/// Whether this frame's click came from the keyboard (Space or Enter on the focused control),
/// for controls whose keyboard path is [`key_hold`].
pub fn clicked_by_key(resp: &Response) -> bool {
    resp.has_focus() && resp.ctx.input(|i| i.key_pressed(Key::Space) || i.key_pressed(Key::Enter))
}

/// The context menu of a control, also from the keyboard: Shift+F10 on the focused control opens
/// it below the control; Tab moves into it and Escape closes it.
pub fn context_menu(ui: &Ui, resp: &Response, add: &mut dyn FnMut(&mut Ui)) {
    resp.context_menu(|ui| add(ui));
    let popup = resp.id.with("a11y-key-menu");
    if secondary_key(resp) {
        ui.memory_mut(|m| m.open_popup(popup));
    }
    if !ui.memory(|m| m.is_popup_open(popup)) {
        return;
    }
    egui::popup_below_widget(ui, popup, resp, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
        ui.set_min_width(theme::tokens().master_meter_w);
        add(ui);
        // An item chosen by keyboard (or a click inside) closes the menu, as the mouse menu does.
        let chosen = ui.input(|i| i.pointer.any_click() || i.key_pressed(Key::Enter))
            || (ui.input(|i| i.key_pressed(Key::Space)) && !ui.ctx().wants_keyboard_input());
        if chosen {
            ui.memory_mut(|m| m.close_popup());
        }
    });
    if ui.input(|i| i.key_pressed(Key::Escape)) {
        ui.memory_mut(|m| m.close_popup());
        resp.request_focus();
    }
}

// ---------------------------------------------------------------------------------------------
// Regions (F6), windows (focus in, Escape, focus back), focus ring
// ---------------------------------------------------------------------------------------------

/// The regions of the main window, in visual order (F6 visits them in this order).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Region {
    TopBar,
    Deck(usize),
    Mixer,
    Browser,
}

impl Region {
    /// Position in the visual order: top bar, deck A, deck C, mixer, deck B, deck D, browser.
    fn rank(self) -> usize {
        match self {
            Region::TopBar => 0,
            Region::Deck(0) => 1,
            Region::Deck(2) => 2,
            Region::Mixer => 3,
            Region::Deck(1) => 4,
            Region::Deck(_) => 5,
            Region::Browser => 6,
        }
    }

    /// The accessibility node id of the region.
    pub fn id(self) -> Id {
        Id::new(("djcraft-region", self.rank(), self.deck()))
    }

    fn deck(self) -> Option<usize> {
        match self {
            Region::Deck(d) => Some(d),
            _ => None,
        }
    }

    /// The region's translated name.
    pub fn name(self) -> String {
        match self {
            Region::TopBar => tr("Master and tools").to_string(),
            Region::Deck(d) => trf!("Deck {deck}", deck = deck_letter(d)),
            Region::Mixer => tr("Mixer").to_string(),
            Region::Browser => tr("Library").to_string(),
        }
    }
}

/// One drawn region: where it is and the control F6 moves focus to.
#[derive(Clone, Debug)]
pub struct RegionMark {
    pub region: Region,
    pub rect: Rect,
    pub entry: Option<Id>,
}

/// The secondary windows that take focus when they open and close with Escape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Window {
    Settings,
    Midi,
    Shortcuts,
    About,
    SmartPlaylist,
    /// Library folders: the confirmation before tracks are deleted.
    LibraryFolders,
    VideoMixer,
    VideoOutput,
}

/// An open window: what had focus before it opened, where it is.
#[derive(Clone, Debug)]
pub struct OpenWindow {
    pub window: Window,
    pub opener: Option<Id>,
    pub rect: Rect,
    seen: bool,
}

/// Window-only accessibility state (view state: none of it is session state).
#[derive(Default)]
pub struct A11yView {
    regions: Vec<RegionMark>,
    prev_regions: Vec<RegionMark>,
    /// Open windows, oldest first.
    windows: Vec<OpenWindow>,
    /// The focused widget at the end of the last frame.
    pub last_focus: Option<Id>,
    /// Where the decks area goes: the rect the panels left last frame (see `ui::draw`).
    pub central_rect: Option<Rect>,
    /// The play and CUE buttons of each deck: a change made with them is not announced again.
    pub transport_ids: [[Option<Id>; 2]; djcraft_engine::NUM_DECKS],
    pub announcer: Announcer,
    /// Set while `ui.accessibility_tree` draws the window off screen: nothing is announced and
    /// no command runs from focus changes.
    pub capturing: bool,
}

impl A11yView {
    /// Records the control F6 moves to in `region` (the first call in a frame wins).
    pub fn region_entry(&mut self, region: Region, id: Id) {
        match self.regions.iter_mut().find(|r| r.region == region) {
            Some(r) => {
                if r.entry.is_none() {
                    r.entry = Some(id);
                }
            }
            None => self.regions.push(RegionMark { region, rect: Rect::NOTHING, entry: Some(id) }),
        }
    }

    /// Records where `region` was drawn.
    pub fn region_rect(&mut self, region: Region, rect: Rect) {
        match self.regions.iter_mut().find(|r| r.region == region) {
            Some(r) => r.rect = rect,
            None => self.regions.push(RegionMark { region, rect, entry: None }),
        }
    }

    /// The regions drawn last frame, in visual order.
    pub fn regions(&self) -> Vec<RegionMark> {
        let mut out = self.prev_regions.clone();
        out.sort_by_key(|r| r.region.rank());
        out
    }

    /// The open windows, oldest first.
    #[cfg(test)]
    pub fn open_windows(&self) -> &[OpenWindow] {
        &self.windows
    }

    /// Call inside a window each frame with its rect and its first control: a window that has
    /// just opened takes focus (on `entry`) and remembers what had it, to give it back on close.
    pub fn window(&mut self, window: Window, rect: Rect, entry: &Response) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.window == window) {
            w.rect = rect;
            w.seen = true;
            return;
        }
        if !self.capturing {
            entry.request_focus();
        }
        self.windows.push(OpenWindow { window, opener: self.last_focus, rect, seen: true });
    }
}

/// Start of a frame: region bookkeeping and the announcements of what changed since the last one.
pub fn begin_frame(app: &mut DjCraftApp, ctx: &Context) {
    let a = &mut app.view.a11y;
    a.prev_regions = std::mem::take(&mut a.regions);
    for w in &mut a.windows {
        w.seen = false;
    }
    if !app.view.a11y.capturing {
        let snap = Snapshot::of(app);
        let focus = ctx.memory(|m| m.focused());
        let ids = app.view.a11y.transport_ids;
        let by_focus = move |d: usize| focus.is_some() && ids.get(d).is_some_and(|t| t.contains(&focus));
        app.view.a11y.announcer.observe(snap, by_focus);
    }
}

/// End of a frame: windows that closed give focus back, the deck that owns the focused control
/// becomes the focused deck, the focus ring and the live region are drawn.
pub fn end_frame(app: &mut DjCraftApp, ctx: &Context) {
    // Closed windows: focus back to what opened them.
    let mut give_back = None;
    app.view.a11y.windows.retain(|w| {
        if !w.seen {
            give_back = w.opener.or(give_back);
        }
        w.seen
    });
    let focus = ctx.memory(|m| m.focused());
    if let (Some(id), false) = (give_back, app.view.a11y.capturing) {
        let inside_closed_window = focus.is_none();
        if inside_closed_window {
            ctx.memory_mut(|m| m.request_focus(id));
        }
    }
    // The focused deck follows keyboard focus.
    if focus != app.view.a11y.last_focus && !app.view.a11y.capturing {
        if let Some(rect) = focus.and_then(|id| ctx.read_response(id)).map(|r| r.rect) {
            let deck = app
                .view
                .a11y
                .regions
                .iter()
                .find(|r| r.rect.contains(rect.center()))
                .and_then(|r| r.region.deck());
            if let Some(d) = deck.filter(|d| *d != app.focused_deck) {
                app.run("deck.focus", serde_json::json!({"deck": d + 1}));
            }
        }
    }
    app.view.a11y.last_focus = focus;
    for r in &app.view.a11y.regions {
        if r.rect.is_positive() {
            group_bounds(ctx, r.region.id(), r.rect);
        }
    }
    focus_ring(ctx, focus);
    app.view.a11y.announcer.publish(ctx);
}

/// A ring around the focused control, in the `focus.ring` theme colour (checked for 3:1 against
/// every surface it is drawn on), above everything else so no panel hides it.
fn focus_ring(ctx: &Context, focus: Option<Id>) {
    let Some(resp) = focus.and_then(|id| ctx.read_response(id)) else { return };
    if !resp.rect.is_positive() {
        return;
    }
    let painter =
        ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::new("djcraft-focus-ring")));
    let t = theme::tokens();
    painter.rect_stroke(
        resp.rect.expand(2.0),
        egui::CornerRadius::same(t.radius_sm),
        egui::Stroke::new(2.0_f32, t.focus_ring),
        egui::StrokeKind::Outside,
    );
}

/// Whether a text field (or a value field being typed into) has keyboard focus. egui's own
/// `wants_keyboard_input` is true for any focused control, which would turn every shortcut off
/// while a button has focus.
pub fn editing_text(ctx: &Context) -> bool {
    ctx.memory(|m| m.focused()).is_some_and(|id| egui::text_edit::TextEditState::load(ctx, id).is_some())
}

/// F6 / Shift+F6: focus moves to the next / previous region's main control.
pub fn cycle_region(app: &mut DjCraftApp, ctx: &Context, backwards: bool) {
    let regions: Vec<RegionMark> =
        app.view.a11y.regions().into_iter().filter(|r| r.entry.is_some()).collect();
    if regions.is_empty() {
        return;
    }
    let focus_rect = app.view.a11y.last_focus.and_then(|id| ctx.read_response(id)).map(|r| r.rect);
    let current = focus_rect.and_then(|f| regions.iter().position(|r| r.rect.contains(f.center())));
    let n = regions.len();
    let next = match (current, backwards) {
        (Some(i), false) => (i + 1) % n,
        (Some(i), true) => (i + n - 1) % n,
        (None, false) => 0,
        (None, true) => n - 1,
    };
    if let Some(r) = regions.get(next) {
        if let Some(id) = r.entry {
            ctx.memory_mut(|m| m.request_focus(id));
        }
        if let Some(d) = r.region.deck() {
            app.run("deck.focus", serde_json::json!({"deck": d + 1}));
        }
    }
}

/// The window Escape closes: the newest one, when focus was in it or nowhere.
pub fn escape_target(app: &DjCraftApp, ctx: &Context) -> Option<Window> {
    let w = app.view.a11y.windows.last()?;
    let focus_rect = app.view.a11y.last_focus.and_then(|id| ctx.read_response(id)).map(|r| r.rect);
    match focus_rect {
        None => Some(w.window),
        Some(r) if w.rect.contains(r.center()) => Some(w.window),
        Some(_) => None,
    }
}

// ---------------------------------------------------------------------------------------------
// Live region
// ---------------------------------------------------------------------------------------------

/// What the announcer compares from frame to frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub status: String,
    /// Per visible deck: playing, title of the loaded track, error, BPM known.
    pub decks: Vec<DeckSnap>,
    pub midi: Option<String>,
    pub hid: bool,
    pub audio: bool,
    pub recording: bool,
    pub broadcast: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeckSnap {
    pub playing: bool,
    pub title: Option<String>,
    pub error: Option<String>,
    pub analysed: bool,
}

impl Snapshot {
    fn of(app: &DjCraftApp) -> Self {
        let shared = app.engine.shared();
        let decks = (0..app.visible_decks())
            .map(|d| {
                let st = &shared.decks[d];
                let deck = &app.decks[d];
                let loaded = st.loaded.load(Ordering::Relaxed);
                DeckSnap {
                    playing: st.playing.load(Ordering::Relaxed),
                    title: loaded.then(|| deck.title.clone()),
                    error: deck.error.clone(),
                    analysed: loaded && st.bpm.get() > 0.0,
                }
            })
            .collect();
        let broadcast = app
            .broadcast
            .broadcaster
            .as_ref()
            .map(|b| b.status().state.label().to_string())
            .unwrap_or_default();
        Self {
            status: if app.status_time.elapsed().as_secs() < 8 { app.status.clone() } else { String::new() },
            decks,
            midi: app.midi.conn.as_ref().map(|c| c.name.clone()),
            hid: app.hid.status.connected,
            audio: app.stream.as_ref().is_some_and(|s| !s.is_null),
            recording: app.engine.is_recording(),
            broadcast,
        }
    }
}

/// The messages that tell what changed from `old` to `new`, in the interface language. A deck's
/// play state is not announced when `by_focus(deck)` (the focused control made the change and
/// says so itself).
pub fn changes(old: &Snapshot, new: &Snapshot, by_focus: impl Fn(usize) -> bool) -> Vec<String> {
    let mut out = Vec::new();
    if new.status != old.status && !new.status.is_empty() {
        out.push(super::status_text(&new.status));
    }
    for (d, (o, n)) in old.decks.iter().zip(&new.decks).enumerate() {
        let deck = deck_letter(d);
        if n.title != o.title {
            if let Some(t) = &n.title {
                out.push(trf!("Deck {deck} loaded: {title}", deck = deck, title = t));
            }
        }
        if n.error != o.error {
            if let Some(e) = &n.error {
                out.push(trf!("Deck {deck}: {error}", deck = deck, error = msg(e)));
            }
        }
        if n.analysed && !o.analysed {
            out.push(trf!("Deck {deck} analysed", deck = deck));
        }
        if n.playing != o.playing && !by_focus(d) {
            out.push(if n.playing {
                trf!("Deck {deck} playing", deck = deck)
            } else {
                trf!("Deck {deck} stopped", deck = deck)
            });
        }
    }
    if new.midi != old.midi {
        out.push(match &new.midi {
            Some(name) => trf!("MIDI controller connected: {name}", name = name),
            None => tr("MIDI controller disconnected").to_string(),
        });
    }
    if new.hid != old.hid {
        out.push(
            if new.hid { tr("HID controller connected") } else { tr("HID controller disconnected") }.into(),
        );
    }
    if new.audio != old.audio {
        out.push(if new.audio { tr("Audio device connected") } else { tr("No audio device") }.into());
    }
    if new.recording != old.recording {
        out.push(if new.recording { tr("Recording started") } else { tr("Recording stopped") }.into());
    }
    if new.broadcast != old.broadcast && !new.broadcast.is_empty() {
        out.push(trf!("Broadcast: {state}", state = tr(&new.broadcast)));
    }
    out
}

/// Least time between two announcements: changes in between are joined into one message.
const COALESCE: Duration = Duration::from_millis(300);
/// Longest announcement (characters); more is cut with an ellipsis.
const MAX_CHARS: usize = 300;

/// The polite live region: what changed away from focus, coalesced so a burst of changes is one
/// message and a value that changes every frame (meters, the playhead) is never announced.
#[derive(Default)]
pub struct Announcer {
    last: Option<Snapshot>,
    pending: Vec<String>,
    /// The announcement the live region holds now, and how many were made.
    pub current: String,
    pub count: u64,
    published: Option<Instant>,
}

impl Announcer {
    /// Compares with the last frame and queues what changed (the first frame only remembers).
    pub fn observe(&mut self, snap: Snapshot, by_focus: impl Fn(usize) -> bool) {
        let said = match &self.last {
            Some(old) if *old != snap => changes(old, &snap, by_focus),
            _ => Vec::new(),
        };
        for m in said {
            self.say(m);
        }
        self.last = Some(snap);
    }

    /// Queues a message (once: the same message queued twice is said once).
    pub fn say(&mut self, text: impl Into<String>) {
        let text = text.into();
        if !text.is_empty() && !self.pending.contains(&text) {
            self.pending.push(text);
        }
    }

    /// Moves the queued messages into the live region when the last announcement is old enough.
    pub fn flush(&mut self, now: Instant) -> bool {
        if self.pending.is_empty() || self.published.is_some_and(|t| now.duration_since(t) < COALESCE) {
            return false;
        }
        let mut text = std::mem::take(&mut self.pending).join(". ");
        if text.chars().count() > MAX_CHARS {
            text = text.chars().take(MAX_CHARS - 1).collect::<String>() + "…";
        }
        self.current = text;
        self.count += 1;
        self.published = Some(now);
        true
    }

    /// Flushes and writes the live region node (a status node, polite) under the window root.
    fn publish(&mut self, ctx: &Context) {
        if self.flush(Instant::now()) {
            ctx.request_repaint();
        }
        if !self.pending.is_empty() {
            ctx.request_repaint_after(COALESCE);
        }
        let text = self.current.clone();
        let screen = ctx.screen_rect();
        node(ctx, Id::new("djcraft-announcer"), |n| {
            n.set_role(Role::Status);
            n.set_live(accesskit::Live::Polite);
            n.set_label(tr("Announcements"));
            n.set_value(text);
            n.set_bounds(bounds(Rect::from_min_size(screen.left_bottom(), egui::Vec2::ZERO)));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(playing: bool) -> Snapshot {
        Snapshot {
            decks: vec![DeckSnap { playing, ..Default::default() }, DeckSnap::default()],
            ..Default::default()
        }
    }

    #[test]
    fn a_deck_started_away_from_focus_is_announced_and_one_started_by_its_focused_button_is_not() {
        let said = changes(&snap(false), &snap(true), |_| false);
        assert!(said.iter().any(|m| m.contains('A')), "{said:?}");
        assert!(changes(&snap(false), &snap(true), |d| d == 0).is_empty());
        assert!(changes(&snap(true), &snap(true), |_| false).is_empty(), "no change, nothing said");
    }

    #[test]
    fn a_burst_of_changes_becomes_one_announcement_and_waits_for_the_coalescing_interval() {
        let mut a = Announcer::default();
        let t0 = Instant::now();
        a.say("one");
        a.say("two");
        a.say("two");
        assert!(a.flush(t0));
        assert!(a.current.contains("one") && a.current.contains("two"));
        assert_eq!(a.current.matches("two").count(), 1, "the same message is said once");
        a.say("three");
        assert!(!a.flush(t0 + COALESCE / 2), "too soon after the last announcement");
        assert!(a.flush(t0 + COALESCE * 2));
        assert!(a.current.contains("three") && !a.current.contains("one"));
    }

    #[test]
    fn the_first_frame_only_remembers_and_later_changes_are_queued() {
        let mut a = Announcer::default();
        a.observe(snap(true), |_| false);
        assert!(!a.flush(Instant::now()), "nothing changed yet: the start state is not announced");
        a.observe(snap(false), |_| false);
        assert!(a.flush(Instant::now()));
    }
}
