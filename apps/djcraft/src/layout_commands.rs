//! Registered commands for the window's layout: the interface scale in steps, which section a
//! short deck shows, and the window size (for automation and screenshots). The scale and the
//! library height are settings too (`settings.set ui_scale`, `settings.set library_height`).

use crate::app::DjCraftApp;
use crate::ui::layout::{self, Section};
use djcraft_i18n::en;
use djcraft_session::registry::{always, opt, req, CommandSpec, Effect, ParamType};
use serde_json::json;

const SECTIONS: [&str; 5] = ["pads", "loops", "grid", "fx", "stems"];

/// The layout commands.
pub static COMMANDS: &[CommandSpec<DjCraftApp>] = &[
    CommandSpec {
        id: "ui.scale.step",
        label: "Interface scale",
        help: "Make the whole interface larger (`steps` above 0) or smaller (below 0) in steps of 10 %, or back to 100 % with `reset`; the scale is saved (`ui_scale`, 80 % to 200 %, on top of the system's own scale).",
        params: &[
            opt("steps", ParamType::Int { min: -12, max: 12 }, "steps of 10 %; leave out with reset"),
            opt("reset", ParamType::Bool, "back to 100 %"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |app, a| {
            let now = layout::clamp_scale(app.session.config.ui_scale);
            let next = if a.opt_bool("reset") == Some(true) {
                1.0
            } else {
                let steps = a.opt_int("steps").ok_or(en!("give `steps` or `reset`"))?;
                layout::step_scale(now, steps as i32)
            };
            app.session.config.ui_scale = next;
            app.session.save_config();
            Ok(json!({"ui_scale": next}))
        },
    },
    CommandSpec {
        id: "ui.deck.section",
        label: "Show a deck section",
        help: "On a deck too short for all its rows, show this one first (`pads`, `loops`, `grid`, `fx`, `stems`); the deck's section tabs do the same. FX and grid also need their row turned on (`deck.view`).",
        params: &[
            req("deck", ParamType::Deck, "the deck"),
            req("section", ParamType::Choice(&SECTIONS), "the row to show"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |app, a| {
            let d = a.deck("deck")?;
            let section = Section::from_id(a.text("section")?).ok_or(en!("unknown section"))?;
            if let Some(slot) = app.view.layout.pinned.get_mut(d) {
                *slot = Some(section);
            }
            Ok(json!({"deck": d + 1, "section": section.id()}))
        },
    },
    CommandSpec {
        id: "ui.window.size",
        label: "Window size",
        help: "Resize the window to `width` × `height` screen points, as the system counts them (before DjCraft's interface scale; at least the supported minimum, 1024 × 640).",
        params: &[
            req("width", ParamType::Number { min: 1024.0, max: 7680.0 }, "width in points"),
            req("height", ParamType::Number { min: 640.0, max: 4320.0 }, "height in points"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |app, a| {
            let (w, h) = (a.number("width")? as f32, a.number("height")? as f32);
            // egui sizes the window in its own points, which the interface scale multiplies.
            let zoom = app.egui_ctx.as_ref().map_or(1.0, |c| c.zoom_factor());
            app.viewport_cmds.push(egui::ViewportCommand::InnerSize(egui::vec2(w, h) / zoom));
            Ok(json!({"width": w, "height": h}))
        },
    },
];

#[cfg(test)]
mod tests {
    use crate::a11y_tests::rig;
    use serde_json::json;

    #[test]
    fn scale_steps_are_saved_and_stay_in_range() {
        let mut r = rig(2);
        r.app.execute("ui.scale.step", &json!({"steps": 1})).expect("step");
        assert!(r.app.config.ui_scale > 1.0);
        for _ in 0..30 {
            let _ = r.app.execute("ui.scale.step", &json!({"steps": 1}));
        }
        assert!(r.app.config.ui_scale <= djcraft_session::config::UI_SCALE_MAX);
        r.app.execute("ui.scale.step", &json!({"reset": true})).expect("reset");
        assert_eq!(r.app.config.ui_scale, 1.0);
        assert!(r.app.execute("ui.scale.step", &json!({})).is_err(), "nothing to do is an error");
    }

    #[test]
    fn a_section_can_be_pinned_by_name_and_junk_is_refused() {
        let mut r = rig(2);
        r.app.execute("ui.deck.section", &json!({"deck": "B", "section": "fx"})).expect("pin");
        assert_eq!(r.app.view.layout.pinned[1], Some(crate::ui::layout::Section::Fx));
        assert!(r.app.execute("ui.deck.section", &json!({"deck": 1, "section": "jog"})).is_err());
        assert!(r.app.execute("ui.window.size", &json!({"width": 10, "height": 10})).is_err());
    }
}
