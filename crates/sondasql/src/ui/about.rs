//! About window: version, author, license and project link.

use egui::RichText;

use crate::app::SondaApp;
use crate::i18n::{t, tf};

impl SondaApp {
    pub(crate) fn about_window(&mut self, ctx: &egui::Context) {
        if !self.about_open {
            return;
        }
        let mut open = true;
        let mut close = false;
        egui::Window::new(t("menu.about"))
            .id(egui::Id::unique("about"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(320.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    if let Some(logo) = &self.logo {
                        ui.add(egui::Image::new(logo).fit_to_exact_size(egui::vec2(64.0, 64.0)));
                    }
                    ui.label(RichText::new(crate::APP_NAME).strong().size(22.0));
                    ui.label(tf("about.version", &[("version", &crate::VERSION)]));
                    ui.add_space(6.0);
                    ui.label(t("welcome.tagline"));
                    ui.label(tf("about.by", &[("author", &"Pascal Walski (Pascold)")]));
                    ui.hyperlink(crate::REPOSITORY_URL);
                    ui.label(RichText::new(t("about.license")).weak());
                    ui.add_space(8.0);
                    if ui.button(t("common.close")).clicked() {
                        close = true;
                    }
                });
            });
        self.about_open = open && !close;
    }
}
