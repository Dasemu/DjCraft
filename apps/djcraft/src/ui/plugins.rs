//! Hosted CLAP plugins in the UI: the plugin entries of an effect slot's selector, the generic
//! parameter panel of a plugin slot, and the Settings section (folders, rescan, scan results,
//! master effects).

use super::{theme, widgets};
use crate::app::DjCraftApp;
use crate::plugins;
use djcraft_clap_host::{ParamInfo, PluginDescriptor};
use djcraft_dsp::plugin::PluginFault;
use djcraft_engine::FxTarget;
use egui::{Color32, RichText};

/// Parameters shown as knobs in the slot; the rest are in the "More" menu.
const KNOBS: usize = 2;

/// `(plugin id, name)` of the plugin in a slot, if any.
pub fn slot_plugin(app: &DjCraftApp, target: FxTarget, slot: usize) -> Option<(String, String)> {
    app.plugins.slots.get(&(target, slot)).map(|s| (s.plugin_id.clone(), s.name.clone()))
}

/// The plugin part of an effect slot's selector.
pub fn selector_entries(
    ui: &mut egui::Ui,
    list: &[PluginDescriptor],
    current: &Option<(String, String)>,
    chosen: &mut Option<String>,
) {
    ui.separator();
    if list.is_empty() {
        ui.label(
            RichText::new("No CLAP plugins found (Settings → Plugins)").small().color(theme::tokens().dim),
        );
        return;
    }
    ui.label(RichText::new("CLAP plugins").small().color(theme::tokens().dim));
    for p in list {
        let on = current.as_ref().is_some_and(|(id, _)| *id == p.id);
        let r = ui.selectable_label(on, &p.name).on_hover_text(format!("{} ({})", p.vendor, p.id));
        if r.clicked() && !on {
            *chosen = Some(p.id.clone());
        }
    }
}

fn short(name: &str) -> String {
    let s: String = name.chars().take(7).collect();
    if s.len() < name.len() {
        format!("{s}…")
    } else {
        s
    }
}

fn param_editor(ui: &mut egui::Ui, p: &ParamInfo, value: f64, text: Option<String>) -> Option<f64> {
    let mut v = value;
    let changed = ui
        .horizontal(|ui| {
            ui.label(RichText::new(&p.name).small());
            if p.read_only {
                ui.label(
                    RichText::new(text.unwrap_or_else(|| format!("{value:.2}")))
                        .small()
                        .color(theme::tokens().dim),
                );
                return false;
            }
            let mut slider = egui::Slider::new(&mut v, p.min..=p.max).text("");
            if p.stepped {
                slider = slider.step_by(1.0);
            }
            if let Some(t) = text {
                slider = slider.custom_formatter(move |_, _| t.clone());
            }
            ui.add(slider).changed()
        })
        .inner;
    changed.then_some(v)
}

/// The generic panel of a plugin slot: status, the first parameters as knobs, dry/wet, and every
/// parameter in a menu.
pub fn slot_panel(
    app: &mut DjCraftApp,
    ui: &mut egui::Ui,
    target: FxTarget,
    slot: usize,
    mix: f32,
    accent: Color32,
) {
    let Some(s) = app.plugins.slots.get(&(target, slot)) else { return };
    let params: Vec<ParamInfo> = s.handle.as_ref().map(|h| h.params().to_vec()).unwrap_or_default();
    let values = s.values.clone();
    let latency = s.handle.as_ref().map_or(0, |h| h.latency());
    let loaded = s.handle.is_some();
    let error = s.error.clone();
    let fault = s.fault();
    let texts: Vec<Option<String>> = params
        .iter()
        .map(|p| {
            let v = values.get(&p.id).copied().unwrap_or(p.default);
            let live = if p.read_only { s.handle.as_ref().and_then(|h| h.value(p.id)) } else { None };
            let v = live.unwrap_or(v);
            s.handle.as_ref().and_then(|h| h.value_text(p.id, v)).or(live.map(|l| format!("{l:.2}")))
        })
        .collect();

    // Status: load errors, bypass after an error, silenced output.
    let mut retry = false;
    match (loaded, fault) {
        (false, _) => {
            let msg = error.clone().unwrap_or_else(|| "Plugin failed to load".into());
            ui.label(RichText::new("Plugin failed").small().color(theme::tokens().bad)).on_hover_text(msg);
        }
        (true, PluginFault::Error) => {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Plugin failed: bypassed").small().color(theme::tokens().bad))
                    .on_hover_text("The plugin reported a processing error. The slot passes the dry signal.");
                retry = ui.small_button("Retry").clicked();
            });
        }
        (true, PluginFault::NonFinite) => {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Bad output silenced").small().color(theme::tokens().warn))
                    .on_hover_text(
                        "The plugin produced invalid samples (NaN or infinity); those blocks were silenced.",
                    );
                retry = ui.small_button("Reset").clicked();
            });
        }
        (true, PluginFault::None) => {
            if let Some(w) = &error {
                ui.label(RichText::new("State not restored").small().color(theme::tokens().warn))
                    .on_hover_text(w);
            }
        }
    }
    if retry {
        if let Err(e) = plugins::retry(app, target, slot) {
            app.set_status(e);
        }
    }

    let mut changes: Vec<(u32, f64)> = Vec::new();
    let mut new_mix = None;
    ui.horizontal(|ui| {
        let editable: Vec<&ParamInfo> = params.iter().filter(|p| !p.read_only && !p.bypass).collect();
        for p in editable.iter().take(KNOBS) {
            let mut v = values.get(&p.id).copied().unwrap_or(p.default) as f32;
            let r = widgets::knob_colored(
                ui,
                &mut v,
                p.min as f32,
                p.max as f32,
                p.default as f32,
                &short(&p.name),
                24.0,
                accent,
                false,
            )
            .on_hover_text(&p.name);
            if r.changed() {
                let v = if p.stepped { f64::from(v).round() } else { f64::from(v) };
                changes.push((p.id, v));
            }
        }
        let mut m = mix;
        if widgets::knob_colored(ui, &mut m, 0.0, 1.0, 0.5, "Mix", 24.0, accent, false).changed() {
            new_mix = Some(m);
        }
        if !params.is_empty() {
            ui.menu_button(RichText::new("More").small(), |ui| {
                ui.label(
                    RichText::new(format!("Latency: {latency} samples")).small().color(theme::tokens().dim),
                );
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    for (p, text) in params.iter().zip(texts.iter()) {
                        let v = values.get(&p.id).copied().unwrap_or(p.default);
                        if let Some(nv) = param_editor(ui, p, v, text.clone()) {
                            changes.push((p.id, nv));
                        }
                    }
                });
            })
            .response
            .on_hover_text("All plugin parameters");
        }
    });
    for (id, v) in changes {
        if let Err(e) = plugins::set_param(app, target, slot, id, v) {
            app.set_status(e);
        }
    }
    if let Some(m) = new_mix {
        app.set_fx(target, slot, |f| f.mix = m);
    }
}

/// Settings → Plugins.
pub fn settings_section(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    ui.separator();
    egui::CollapsingHeader::new(RichText::new("Plugins (CLAP)").heading())
        .id_salt("plugins_section")
        .default_open(false)
        .show(ui, |ui| section_body(app, ui));
}

fn section_body(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    ui.label(
        RichText::new(
            "CLAP effect plugins can be loaded into deck and master effect slots. Plugins run inside \
             DjCraft: a plugin that crashes takes DjCraft with it. Plugin windows are not shown; \
             parameters are edited in the slot.",
        )
        .small()
        .color(theme::tokens().dim),
    );
    ui.label(RichText::new("Standard folders").strong());
    for d in djcraft_clap_host::default_search_paths() {
        ui.label(RichText::new(d.display().to_string()).small().color(theme::tokens().dim));
    }
    ui.label(RichText::new("Your folders").strong());
    let mut remove = None;
    for (i, d) in app.config.plugins.folders.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.label(RichText::new(d.display().to_string()).small());
            if ui.small_button("Remove").on_hover_text("Remove this folder from the plugin search").clicked()
            {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        plugins::remove_folder(app, i);
    }
    let mut rescan = false;
    ui.horizontal(|ui| {
        if ui.button("Add folder…").clicked() {
            if let Some(d) = rfd::FileDialog::new().pick_folder() {
                match plugins::add_folder(app, d) {
                    Ok(()) => plugins::rescan(app, false),
                    Err(e) => app.set_status(format!("Plugin folder not added: {e}")),
                }
            }
        }
        if ui.button("Rescan").on_hover_text("Load every plugin again, including ones that failed").clicked()
        {
            rescan = true;
        }
    });
    if rescan {
        plugins::rescan(app, true);
        let msg = format!(
            "Plugin scan: {} found, {} failed",
            app.plugins.report.plugins.len(),
            app.plugins.report.failures.len()
        );
        app.set_status(msg);
    }

    let report = &app.plugins.report;
    ui.label(
        RichText::new(format!(
            "{} plugins found ({} loaded in the last scan, {} from the cache)",
            report.plugins.len(),
            report.loaded,
            report.cached
        ))
        .small(),
    );
    egui::Grid::new("clap_plugins_grid").num_columns(3).spacing([12.0, 4.0]).striped(true).show(ui, |ui| {
        for p in &report.plugins {
            ui.label(&p.name);
            ui.label(RichText::new(&p.vendor).small().color(theme::tokens().dim));
            if p.is_effect() {
                ui.label(RichText::new("effect").small().color(theme::tokens().good));
            } else {
                ui.label(RichText::new("not an effect: not supported").small().color(theme::tokens().dim));
            }
            ui.end_row();
        }
    });
    if !report.failures.is_empty() {
        ui.label(
            RichText::new(format!("{} could not be used", report.failures.len())).color(theme::tokens().bad),
        );
        for f in &report.failures {
            ui.label(
                RichText::new(format!("{}: {}", f.path.display(), f.reason))
                    .small()
                    .color(theme::tokens().dim),
            );
        }
    }

    ui.separator();
    ui.label(RichText::new("Master effects").strong());
    ui.label(
        RichText::new("Effects on the master output, after the mixer.").small().color(theme::tokens().dim),
    );
    super::fx::chain(app, ui, FxTarget::Master, theme::tokens().accent);
}
