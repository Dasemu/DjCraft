//! The window at a grid of sizes and interface scales, 2 and 4 decks, read from its AccessKit
//! tree: nothing outside the window or its region, no two controls on top of each other, targets
//! big enough or far enough apart (WCAG 2.5.8, the suite's accessibility standard), and every
//! control of the roomy reference layout still there, directly or behind a deck's section tab.

use crate::a11y_tests::{rig, Rig};
use crate::ui::layout::min_window;
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// Window sizes in screen pixels, from the minimum to 4K.
const SIZES: [(f32, f32); 6] = [
    (1024.0, 640.0),
    (1280.0, 720.0),
    (1600.0, 1000.0),
    (1920.0, 1080.0),
    (2560.0, 1440.0),
    (3840.0, 2160.0),
];
/// Interface scales.
const SCALES: [f32; 3] = [1.0, 1.5, 2.0];
/// The roomy layout every other one is compared with.
const REFERENCE: (f32, f32) = (2560.0, 1440.0);
/// WCAG 2.5.8: a target is at least this big, or this far from the others, in points.
const TARGET: f64 = 24.0;

fn rig_at(decks: usize, size: (f32, f32), scale: f32) -> Rig {
    let mut r = rig(decks);
    r.app.run("settings.set", json!({"key": "ui_scale", "value": scale}));
    r.size = egui::vec2(size.0, size.1);
    settle(&mut r);
    r
}

/// Frames until the measurements the layout uses stop changing.
fn settle(r: &mut Rig) {
    for _ in 0..8 {
        r.frame(vec![]);
    }
}

#[derive(Debug, Clone, Copy)]
struct Bounds([f64; 4]);

impl Bounds {
    fn of(n: &Value) -> Option<Bounds> {
        let b = n["bounds"].as_array()?;
        let v: Vec<f64> = b.iter().filter_map(Value::as_f64).collect();
        (v.len() == 4).then(|| Bounds([v[0], v[1], v[2], v[3]]))
    }
    fn w(&self) -> f64 {
        self.0[2] - self.0[0]
    }
    fn h(&self) -> f64 {
        self.0[3] - self.0[1]
    }
    fn inside(&self, o: &Bounds, slack: f64) -> bool {
        self.0[0] >= o.0[0] - slack
            && self.0[1] >= o.0[1] - slack
            && self.0[2] <= o.0[2] + slack
            && self.0[3] <= o.0[3] + slack
    }
    fn overlap(&self, o: &Bounds) -> f64 {
        let w = self.0[2].min(o.0[2]) - self.0[0].max(o.0[0]);
        let h = self.0[3].min(o.0[3]) - self.0[1].max(o.0[1]);
        if w > 0.0 && h > 0.0 {
            w * h
        } else {
            0.0
        }
    }
    fn centre(&self) -> (f64, f64) {
        ((self.0[0] + self.0[2]) / 2.0, (self.0[1] + self.0[3]) / 2.0)
    }
    /// Distance from a point to the rectangle (0 inside).
    fn distance(&self, (x, y): (f64, f64)) -> f64 {
        let dx = (self.0[0] - x).max(x - self.0[2]).max(0.0);
        let dy = (self.0[1] - y).max(y - self.0[3]).max(0.0);
        dx.hypot(dy)
    }
}

/// A focusable control with the region it is drawn in.
#[derive(Debug, Clone)]
struct Control {
    name: String,
    bounds: Option<Bounds>,
    region: Option<(String, Bounds)>,
}

fn controls(tree: &Value) -> Vec<Control> {
    fn go(v: &Value, region: Option<(String, Bounds)>, out: &mut Vec<Control>, depth: usize) {
        if depth > 64 {
            return;
        }
        let role = v["role"].as_str().unwrap_or_default().to_string();
        let name = v["name"].as_str().unwrap_or_default().to_string();
        let here = if matches!(role.as_str(), "Region" | "Toolbar") {
            Bounds::of(v).map(|b| (name.clone(), b)).or(region)
        } else {
            region
        };
        // Unnamed focusable nodes are egui's scroll bars, drawn over the list they scroll.
        if v["focusable"] == json!(true) && !name.is_empty() {
            out.push(Control { name, bounds: Bounds::of(v), region: here.clone() });
        }
        for c in v["children"].as_array().into_iter().flatten() {
            go(c, here.clone(), out, depth + 1);
        }
    }
    let mut out = Vec::new();
    if let Some(root) = tree.get("root") {
        go(root, None, &mut out, 0);
    }
    out
}

fn names(cs: &[Control]) -> BTreeSet<String> {
    cs.iter().map(|c| c.name.clone()).collect()
}

/// Names reachable by opening each section tab in turn (what is behind them). Tabs are found by
/// name before each click: opening a tall row can make the decks area scroll, which gives its
/// widgets new ids.
fn behind_tabs(r: &mut Rig) -> BTreeSet<String> {
    let mut seen = names(&controls(&r.tree));
    let tabs: Vec<String> = seen.iter().filter(|s| s.contains(": show the")).cloned().collect();
    for tab in tabs {
        let Some(id) = r.find(&tab).and_then(|n| n["id"].as_u64()) else { continue };
        r.frame(vec![egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Click,
            target: egui::accesskit::NodeId(id),
            data: None,
        })]);
        settle(r);
        seen.extend(names(&controls(&r.tree)));
    }
    seen
}

/// The windows' points are the screen size over the scale; the layout is checked where that is at
/// least the supported minimum (below it the decks area scrolls, and only reachability counts).
fn supported(decks: usize, size: (f32, f32), scale: f32) -> bool {
    let (w, h) = min_window(decks);
    size.0 / scale >= w - 0.5 && size.1 / scale >= h - 0.5
}

fn check_geometry(decks: usize, size: (f32, f32), scale: f32, cs: &[Control]) -> Vec<String> {
    let mut bad = Vec::new();
    let what = format!("{decks} decks at {}x{} ×{scale}", size.0, size.1);
    // AccessKit bounds are in points: the window is the screen size over the scale.
    let window = Bounds([0.0, 0.0, f64::from(size.0 / scale), f64::from(size.1 / scale)]);
    // The library's lists scroll: a control below its region's bottom edge is scrolled out of view.
    let scrolled = |c: &Control, b: &Bounds| {
        c.region
            .as_ref()
            .is_some_and(|(name, rb)| name == djcraft_i18n::tr("Library") && b.0[3] > rb.0[3] + 1.0)
    };
    let with_bounds: Vec<(&Control, Bounds)> =
        cs.iter().filter_map(|c| c.bounds.map(|b| (c, b))).filter(|(c, b)| !scrolled(c, b)).collect();
    for (c, b) in &with_bounds {
        if !b.inside(&window, 0.5) {
            bad.push(format!("{what}: {} {:?} is outside the window", c.name, b.0));
        }
        if let Some((region, rb)) = &c.region {
            if !b.inside(rb, 1.0) {
                bad.push(format!("{what}: {} {:?} is outside its region {region} {:?}", c.name, b.0, rb.0));
            }
        }
    }
    for (i, (a, ab)) in with_bounds.iter().enumerate() {
        for (b, bb) in &with_bounds[i + 1..] {
            if ab.overlap(bb) > 1.0 {
                bad.push(format!("{what}: {} and {} overlap ({:?} / {:?})", a.name, b.name, ab.0, bb.0));
            }
        }
        // Target size: 24 points, or a 24-point circle around its centre clear of the others.
        let small = ab.w() < TARGET - 0.5 || ab.h() < TARGET - 0.5;
        if small {
            let centre = ab.centre();
            let crowded = with_bounds.iter().enumerate().find(|(j, (_, ob))| {
                *j != i && ob.distance(centre) < TARGET / 2.0 - 0.5 && ob.overlap(ab) == 0.0
            });
            if let Some((_, (o, _))) = crowded {
                bad.push(format!("{what}: {} is under {TARGET} points and crowds {}", a.name, o.name));
            }
        }
    }
    bad
}

/// Opens the beat grid editor on every visible deck (its three rows are the tallest section).
fn open_grid_editors(r: &mut Rig, decks: usize) {
    for d in 1..=decks {
        r.app.run("deck.view", json!({"deck": d, "grid": true}));
    }
    settle(r);
}

/// One test per deck count and grid editor state: the grid of sizes is the same for all.
fn grid(decks: usize, grid_editor: bool) {
    let mut reference = rig_at(decks, REFERENCE, 1.0);
    if grid_editor {
        open_grid_editors(&mut reference, decks);
    }
    let wanted = behind_tabs(&mut reference);
    let ref_count = names(&controls(&reference.tree)).len();
    assert!(ref_count > 100, "the reference layout has its controls ({ref_count})");
    let mut problems = Vec::new();
    for size in SIZES {
        for scale in SCALES {
            let mut r = rig_at(decks, size, scale);
            if grid_editor {
                open_grid_editors(&mut r, decks);
            }
            let cs = controls(&r.tree);
            let what = if grid_editor { " (grid editors open)" } else { "" };
            if supported(decks, size, scale) {
                if r.app.view.layout.decks_scrolled {
                    problems.push(format!(
                        "{decks} decks at {}x{} ×{scale}: the decks area scrolls",
                        size.0, size.1
                    ));
                }
                problems.extend(check_geometry(decks, size, scale, &cs));
            }
            let reachable = behind_tabs(&mut r);
            let missing: Vec<&String> = wanted.difference(&reachable).collect();
            if !missing.is_empty() {
                problems.push(format!(
                    "{decks} decks at {}x{} ×{scale}{what}: not reachable: {missing:?}",
                    size.0, size.1
                ));
            }
        }
    }
    assert!(problems.is_empty(), "{} layout problems:\n{}", problems.len(), problems.join("\n"));
}

#[test]
fn two_decks_fit_every_supported_size_and_scale() {
    grid(2, false);
}

#[test]
fn two_decks_with_the_grid_editor_open_fit_and_keep_every_control_reachable() {
    grid(2, true);
}

#[test]
fn four_decks_fit_every_supported_size_and_scale() {
    grid(4, false);
}

/// The bars row of the grid editor included: reachable on the lower decks too.
#[test]
fn four_decks_with_the_grid_editor_open_fit_and_keep_every_control_reachable() {
    grid(4, true);
}

#[test]
fn the_library_resizes_from_the_keyboard_and_remembers_its_height() {
    let mut r = rig_at(2, (1600.0, 1000.0), 1.0);
    let before = r.app.config.library_height;
    r.focus("Library height");
    let splitter = r.focused().expect("the splitter takes focus");
    assert_eq!(splitter["role"], json!("Splitter"));
    r.press(egui::Key::ArrowUp, egui::Modifiers::NONE);
    settle(&mut r);
    assert!(r.app.config.library_height > before, "Up makes the library taller");
    let browser = |r: &Rig| {
        r.nodes()
            .into_iter()
            .find(|n| {
                n["role"] == json!("Region") && n["name"].as_str().is_some_and(|s| s.contains("ibrary"))
            })
            .and_then(|n| Bounds::of(&n))
            .map(|b| b.h())
    };
    let tall = browser(&r);
    r.press(egui::Key::End, egui::Modifiers::NONE);
    r.press(egui::Key::Home, egui::Modifiers::NONE);
    settle(&mut r);
    assert!(browser(&r) < tall, "Home makes it as short as it goes");
    assert!(r.app.config.library_height >= crate::ui::theme::tokens().library_min - 0.5);
}

#[test]
fn a_bigger_scale_makes_controls_bigger_on_screen() {
    let small = rig_at(2, (1920.0, 1080.0), 1.0);
    let big = rig_at(2, (1920.0, 1080.0), 1.5);
    let size = |r: &Rig, name: &str| {
        controls(&r.tree).into_iter().find(|c| c.name.starts_with(name)).and_then(|c| c.bounds).map(|b| b.h())
    };
    // Bounds are in points: on screen they are times the scale.
    let (a, b) = (size(&small, "CUE, deck A"), size(&big, "CUE, deck A").map(|h| h * 1.5));
    assert!(matches!((a, b), (Some(a), Some(b)) if b > a * 1.2), "{a:?} → {b:?}");
}
