//! The window's accessibility tree as JSON: what `ui.accessibility_tree` returns to automation
//! and what the accessibility tests read. Each node has its role, name (its label, or the labels
//! of the nodes it is labelled by), value, states, whether it is editable, adjustable and
//! focusable, and its bounds in points.

use crate::app::DjCraftApp;
use egui::accesskit::{Action, Node, NodeId, Role, Toggled, TreeUpdate};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

/// Deepest nesting walked (the window's tree is a few levels deep; this bounds a cycle).
const MAX_DEPTH: usize = 64;

/// Roles whose value a person types.
fn is_text(role: Role) -> bool {
    matches!(
        role,
        Role::TextInput
            | Role::MultilineTextInput
            | Role::SearchInput
            | Role::DateInput
            | Role::NumberInput
            | Role::PasswordInput
            | Role::EmailInput
            | Role::PhoneNumberInput
            | Role::UrlInput
    )
}

/// The node's name: its label, else the labels (or values) of the nodes that label it.
fn name(node: &Node, nodes: &HashMap<NodeId, &Node>) -> String {
    if let Some(l) = node.label().filter(|l| !l.trim().is_empty()) {
        return l.to_string();
    }
    let by: Vec<String> = node
        .labelled_by()
        .iter()
        .filter_map(|id| nodes.get(id))
        .filter_map(|n| n.label().or(n.value()).map(str::to_string))
        .collect();
    if !by.is_empty() {
        return by.join(" ");
    }
    // A text label's text is its value.
    if node.role() == Role::Label {
        return node.value().unwrap_or_default().to_string();
    }
    String::new()
}

fn toggled(t: Toggled) -> Value {
    match t {
        Toggled::True => json!(true),
        Toggled::False => json!(false),
        Toggled::Mixed => json!("mixed"),
    }
}

/// One node, without its children.
fn node_json(id: NodeId, node: &Node, nodes: &HashMap<NodeId, &Node>, focus: NodeId) -> Map<String, Value> {
    let role = node.role();
    let mut o = Map::new();
    o.insert("id".into(), json!(id.0));
    o.insert("role".into(), json!(format!("{role:?}")));
    o.insert("name".into(), json!(name(node, nodes)));
    if let Some(v) = node.value().filter(|_| role != Role::Label) {
        o.insert("value".into(), json!(v));
    }
    if let Some(v) = node.numeric_value() {
        let mut n = json!({"value": v});
        if let (Some(min), Some(max)) = (node.min_numeric_value(), node.max_numeric_value()) {
            n["min"] = json!(min);
            n["max"] = json!(max);
        }
        o.insert("numeric".into(), n);
    }
    if let Some(d) = node.description() {
        o.insert("description".into(), json!(d));
    }
    let mut states = Map::new();
    if let Some(t) = node.toggled() {
        let key =
            if matches!(role, Role::CheckBox | Role::Switch | Role::RadioButton | Role::MenuItemCheckBox) {
                "checked"
            } else {
                "pressed"
            };
        states.insert(key.into(), toggled(t));
    }
    if node.is_disabled() {
        states.insert("disabled".into(), json!(true));
    }
    if let Some(e) = node.is_expanded() {
        states.insert("expanded".into(), json!(e));
    }
    if let Some(s) = node.is_selected() {
        states.insert("selected".into(), json!(s));
    }
    if let Some(l) = node.live() {
        states.insert("live".into(), json!(format!("{l:?}").to_lowercase()));
    }
    if let Some(s) = node.sort_direction() {
        states.insert("sort".into(), json!(format!("{s:?}").to_lowercase()));
    }
    o.insert("states".into(), Value::Object(states));
    o.insert("editable".into(), json!(is_text(role) && !node.is_read_only() && !node.is_disabled()));
    o.insert(
        "adjustable".into(),
        json!(node.supports_action(Action::Increment) || matches!(role, Role::Slider | Role::SpinButton)),
    );
    o.insert("focusable".into(), json!(node.supports_action(Action::Focus)));
    o.insert("focused".into(), json!(id == focus));
    if let Some(r) = node.bounds() {
        let round = |v: f64| (v * 10.0).round() / 10.0;
        o.insert("bounds".into(), json!([round(r.x0), round(r.y0), round(r.x1), round(r.y1)]));
    }
    if let (Some(r), Some(c)) = (node.row_index(), node.column_index()) {
        o.insert("cell".into(), json!({"row": r, "column": c}));
    } else if let Some(r) = node.row_index() {
        o.insert("row".into(), json!(r));
    }
    o
}

fn walk(
    id: NodeId,
    nodes: &HashMap<NodeId, &Node>,
    focus: NodeId,
    depth: usize,
    seen: &mut HashSet<NodeId>,
) -> Option<Value> {
    if depth > MAX_DEPTH || !seen.insert(id) {
        return None;
    }
    let node = nodes.get(&id)?;
    let mut o = node_json(id, node, nodes, focus);
    let children: Vec<Value> =
        node.children().iter().filter_map(|c| walk(*c, nodes, focus, depth + 1, seen)).collect();
    if !children.is_empty() {
        o.insert("children".into(), Value::Array(children));
    }
    Some(Value::Object(o))
}

/// The tree of one AccessKit update: `{"focus": id, "root": node}`, each node with `children`.
pub fn to_json(update: &TreeUpdate) -> Value {
    let nodes: HashMap<NodeId, &Node> = update.nodes.iter().map(|(id, n)| (*id, n)).collect();
    let root = update.tree.as_ref().map(|t| t.root);
    let mut seen = HashSet::new();
    let tree = root.and_then(|r| walk(r, &nodes, update.focus, 0, &mut seen));
    json!({"focus": update.focus.0, "root": tree})
}

/// Every node of a tree from [`to_json`], depth first, without `children`.
pub fn flatten(tree: &Value) -> Vec<Value> {
    fn go(v: &Value, out: &mut Vec<Value>, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        let mut node = v.clone();
        if let Some(o) = node.as_object_mut() {
            o.remove("children");
        }
        out.push(node);
        for c in v.get("children").and_then(Value::as_array).into_iter().flatten() {
            go(c, out, depth + 1);
        }
    }
    let mut out = Vec::new();
    if let Some(root) = tree.get("root").filter(|r| !r.is_null()) {
        go(root, &mut out, 0);
    }
    out
}

/// Draws the window once more, off screen, with the same state, size, focus and open windows,
/// and returns that frame's accessibility tree. (eframe hands each frame's tree to the platform
/// adapter and not to the app, so the command renders its own.) Nothing is announced and no
/// command runs from focus during this pass.
pub fn capture(app: &mut DjCraftApp) -> Result<Value, String> {
    let real = app.egui_ctx.clone().ok_or_else(|| djcraft_i18n::en!("the window is not running"))?;
    let ctx = egui::Context::default();
    ctx.set_style(real.style());
    let memory = real.memory(|m| m.clone());
    ctx.memory_mut(|m| *m = memory);
    ctx.enable_accesskit();
    let size = real.screen_rect().size() * real.zoom_factor();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        ..Default::default()
    };
    app.view.a11y.capturing = true;
    // Two passes: windows lay themselves out on the first.
    let mut tree = None;
    for _ in 0..2 {
        let out = ctx.run(input.clone(), |ctx| crate::ui::draw(app, ctx));
        tree = out.platform_output.accesskit_update;
    }
    app.view.a11y.capturing = false;
    let tree = tree.ok_or_else(|| djcraft_i18n::en!("no accessibility tree was produced"))?;
    Ok(to_json(&tree))
}
