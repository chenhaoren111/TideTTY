//! One preferences snapshot for all windows. Enumerate fonts lazily and measure
//! the current face only on a font or size change, never on a terminal frame.
use super::*;
use crate::settings::{FontChoice, Settings};

pub(super) struct Fonts(pub Vec<FontChoice>);
impl gpui::Global for Fonts {}
impl Fonts {
    pub(super) fn load(cx: &mut gpui::App) -> &[FontChoice] {
        if !cx.has_global::<Self>() {
            let installed = cx.text_system().all_font_names();
            let fonts = FontChoice::ALL
                .into_iter()
                .filter(|face| {
                    *face == FontChoice::Menlo
                        || (installed.is_empty()
                            && matches!(face, FontChoice::Monaco | FontChoice::CourierNew))
                        || installed
                            .iter()
                            .any(|family| family.eq_ignore_ascii_case(face.name()))
                })
                .collect();
            cx.set_global(Self(fonts));
        }
        &cx.global::<Self>().0
    }
}

#[derive(Clone)]
pub(super) struct Preferences {
    pub settings: Settings,
    pub font: gpui::Font,
    pub cw: f32,
    pub save_failed: bool,
}

impl gpui::Global for Preferences {}
impl Preferences {
    pub fn load(store: Option<&Store>, cx: &mut gpui::App) {
        if cx.has_global::<Self>() {
            return;
        }
        let saved = store.and_then(|db| db.settings().ok());
        let mut settings = saved.unwrap_or_default();
        if settings.font != FontChoice::Menlo && !Fonts::load(cx).contains(&settings.font) {
            settings.font = FontChoice::Menlo;
        }
        let prefs = Self::measure(settings, saved.is_none(), cx);
        cx.set_global(prefs);
    }

    pub(super) fn measure(settings: Settings, save_failed: bool, cx: &gpui::App) -> Self {
        let mut font = gpui::font(settings.font.name());
        font.features = gpui::FontFeatures::disable_ligatures();
        let text = cx.text_system();
        let id = text.resolve_font(&font);
        let size = f32::from(settings.size);
        let cw = text
            .advance(id, px(size), '0')
            .map(|size| f32::from(size.width))
            .ok()
            .filter(|width| width.is_finite() && *width > 0.)
            .unwrap_or(CW * size / 15.);
        Self {
            settings,
            font,
            cw,
            save_failed,
        }
    }
}

impl Tide {
    pub(super) fn sync_preferences(&mut self, cx: &mut Context<Self>) {
        let prefs = cx.global::<Preferences>().clone();
        let old = self.prefs.settings;
        let next = prefs.settings;
        self.prefs = prefs;
        if old.theme != next.theme {
            self.apply_colors(cx);
        }
        if old.font != next.font || old.size != next.size {
            self.scroll_px = 0.;
        }
        if old.motion && !next.motion {
            self.drawer = Spring::new(if self.expanded { 1. } else { 0. }, 0.34);
            self.sheet = Spring::new(if self.panel.is_some() { 1. } else { 0. }, 0.29);
            self.fading = None;
        }
        if self.front {
            cx.notify();
        }
    }

    pub(super) fn apply_colors(&mut self, cx: &mut Context<Self>) {
        let theme = self.prefs.settings.theme;
        if let Some(pipe) = &mut self.pipe {
            pipe.terminal.set_theme(theme);
        }
        for field in &self.fields {
            field.update(cx, |f, cx| f.set_theme(theme, cx));
        }
        if let Some(field) = self.tab_menu.as_ref().and_then(|menu| menu.field.as_ref()) {
            field.update(cx, |f, cx| f.set_theme(theme, cx));
        }
        self.ime.update(cx, |ime, cx| ime.set_theme(theme, cx));
    }

    pub(super) fn change_setting(&mut self, action: Setting, cx: &mut Context<Self>) {
        self.font_menu = false;
        let mut prefs = cx.global::<Preferences>().clone();
        let next = action.apply(prefs.settings);
        if next == prefs.settings && !prefs.save_failed {
            return;
        }
        let failed = !self
            .store
            .as_ref()
            .is_some_and(|s| s.save_settings(next).is_ok());
        if (next.font, next.size) != (prefs.settings.font, prefs.settings.size) {
            prefs = Preferences::measure(next, failed, cx);
        } else {
            prefs.settings = next;
            prefs.save_failed = failed;
        }
        cx.set_global(prefs);
    }

    pub(super) fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_from_hosts = self.panel == Some(Panel::Hosts);
        self.font_menu = false;
        self.show(Some(Panel::Settings), cx);
    }

    pub(super) fn leave_settings(&mut self, cx: &mut Context<Self>) {
        self.font_menu = false;
        if self.settings_from_hosts {
            self.settings_from_hosts = false;
            self.host_list("", cx);
        } else {
            self.show(None, cx);
        }
    }
}
