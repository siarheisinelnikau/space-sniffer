//! Renders the persisted appearance and startup preferences.

use eframe::egui;
use space_sniffer::i18n::{Language, Preferences, Theme};

pub(crate) fn show(ctx: &egui::Context, open: &mut bool, prefs: &mut Preferences) {
    let before = *prefs;
    let t = before.language;
    egui::Window::new(t.text("Settings"))
        .id(egui::Id::new("interface-settings"))
        .open(open)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .collapsible(false)
        .resizable(false)
        .default_width(340.0)
        .show(ctx, |ui| {
            egui::Grid::new("appearance")
                .num_columns(2)
                .spacing([20.0, 10.0])
                .show(ui, |ui| {
                    ui.label(t.text("Language"));
                    egui::ComboBox::from_id_salt("interface_language")
                        .width(165.0)
                        .selected_text(prefs.language.name())
                        .show_ui(ui, |ui| {
                            for choice in Language::ALL {
                                ui.selectable_value(&mut prefs.language, choice, choice.name());
                            }
                        });
                    ui.end_row();
                    ui.label(t.text("Theme"));
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut prefs.theme, Theme::Light, t.text("Light"));
                        ui.selectable_value(&mut prefs.theme, Theme::Dark, t.text("Dark"));
                    });
                    ui.end_row();
                });
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);
            ui.checkbox(
                &mut prefs.show_splash_on_launch,
                t.text("Show splash screen on launch"),
            );
        });
    if prefs.theme != before.theme {
        prefs.theme.apply(ctx);
    }
    if *prefs != before {
        ctx.request_repaint();
    }
}
