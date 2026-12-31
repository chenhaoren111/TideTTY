//! One transient menu on the front view, targeting a stable tab ID.
//! The editor owns its field only while visible, independently of host forms.
use super::*;
use gpui::{FocusHandle, MouseDownEvent};

const TOP: f32 = 50.;
const MENU_WIDTH: f32 = 144.;
const EDIT_WIDTH: f32 = 308.;
const PENCIL: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 24 24"><path d="M15 5l4 4M4 16L17 3a2.83 2.83 0 0 1 4 4L8 20l-5 1z" stroke="black" stroke-width="1.8" fill="none" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;

pub(super) struct Menu {
    id: u64,
    x: f32,
    restore: Option<FocusHandle>,
    pub(super) field: Option<Entity<Field>>,
}

impl Tide {
    pub(super) fn open_tab_menu(
        &mut self,
        e: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        let Some(id) = self.tab_strip.tab_at(e.position) else {
            self.dismiss_tab_menu(w, cx);
            return;
        };
        self.title_bar.cancel();
        self.tab_strip.cancel();
        let restore = self
            .tab_menu
            .take()
            .and_then(|m| m.restore)
            .or_else(|| w.focused(cx));
        self.tab_menu = Some(Menu {
            id,
            x: e.position.x.into(),
            restore,
            field: None,
        });
        w.focus(&self.root, cx);
        cx.notify();
    }

    pub(super) fn dismiss_tab_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = self.tab_menu.take() {
            if let Some(handle) = menu.restore {
                w.focus(&handle, cx);
            } else {
                self.focus_pending = true;
            }
            cx.notify();
        }
    }

    fn edit_tab_name(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = &mut self.tab_menu else {
            return;
        };
        let Some(tab) = self.header.iter().find(|t| t.id == menu.id) else {
            self.dismiss_tab_menu(w, cx);
            return;
        };
        // The shortcut number, duplicate suffix and ellipsis are display decorations.
        let field = cx.new(|cx| {
            let mut field = Field::new("留空恢复默认名称", false, cx);
            field.set_theme(self.prefs.settings.theme, cx);
            field.set_selected(tab.title.clone(), cx);
            field
        });
        w.focus(&field.focus_handle(cx), cx);
        menu.field = Some(field);
        cx.notify();
    }

    fn save_tab_name(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(Menu {
            id,
            field: Some(field),
            ..
        }) = &self.tab_menu
        {
            // Clicking Save while the IME is choosing a candidate must not commit preedit text.
            if field.read(cx).composing() {
                return;
            }
            let value = field.read(cx).value();
            let title = value.trim();
            if self.header.iter().any(|t| t.id == *id && t.title != title) {
                cx.emit(Command::Rename {
                    id: *id,
                    title: title.to_owned(),
                });
            }
        }
        self.dismiss_tab_menu(w, cx);
    }

    pub(super) fn tab_menu_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let field = self.tab_menu.as_ref().and_then(|m| m.field.as_ref());
        if field.is_some_and(|f| f.read(cx).composing()) {
            return;
        }
        match e.keystroke.key.as_str() {
            "escape" => self.dismiss_tab_menu(w, cx),
            "enter" | "return" if field.is_some() => self.save_tab_name(w, cx),
            "enter" | "return" => self.edit_tab_name(w, cx),
            _ => return,
        }
        w.prevent_default();
        cx.stop_propagation();
    }

    pub(super) fn paint_tab_menu(
        &self,
        root: gpui::Div,
        l: Layout,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let Some(menu) = &self.tab_menu else {
            return root;
        };
        let ink = |n| rgb(color(l.settings.theme, n));
        let width = if menu.field.is_some() {
            EDIT_WIDTH
        } else {
            MENU_WIDTH
        };
        let x = menu.x.clamp(8., (l.w - width - 8.).max(8.));
        // The shield is a sibling of the card: outside clicks dismiss only,
        // never paste into a terminal or select a connection underneath.
        let shield = div()
            .absolute()
            .size_full()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|t, _, w, cx| {
                    t.dismiss_tab_menu(w, cx);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(MouseButton::Right, cx.listener(Self::open_tab_menu));
        let card = div()
            .absolute()
            .left(px(x))
            .top(px(TOP))
            .w(px(width))
            .occlude()
            .rounded(px(11.))
            .border_1()
            .border_color(ink(0x394457))
            .bg(ink(0x1b2230))
            .shadow_lg()
            .font_family(".SystemUIFont")
            .text_color(ink(crate::demo::FG))
            .text_size(px(14.));
        let pencil = svg()
            .data(PENCIL)
            .size(px(18.))
            .text_color(ink(crate::demo::FG));
        let card = if let Some(field) = &menu.field {
            let button = |id: &'static str, text: &'static str, save: bool| {
                let hover = ink(if save { 0x63d4c0 } else { 0x394457 });
                div()
                    .id(id)
                    .cursor_pointer()
                    .w(px(56.))
                    .h(px(28.))
                    .rounded_md()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.))
                    .bg(ink(if save { MINT } else { 0x2b3547 }))
                    .text_color(ink(if save { 0x102927 } else { crate::demo::FG }))
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(move |t, _, w, cx| {
                        if save {
                            t.save_tab_name(w, cx)
                        } else {
                            t.dismiss_tab_menu(w, cx)
                        }
                    }))
                    .child(text)
            };
            card.p(px(14.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .h(px(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(pencil)
                        .child("重命名标签页"),
                )
                .child(field.clone())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.))
                                .text_color(ink(0xa0aec2))
                                .child("留空恢复默认名称"),
                        )
                        .child(button("cancel-rename", "取消", false))
                        .child(button("save-rename", "保存", true)),
                )
        } else {
            let hover = ink(0x253744);
            card.p(px(4.)).child(
                div()
                    .id("rename-tab")
                    .cursor_pointer()
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .h(px(32.))
                    .px(px(10.))
                    .gap(px(9.))
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(|t, _, w, cx| t.edit_tab_name(w, cx)))
                    .child(pencil)
                    .child("重命名"),
            )
        };
        root.child(shield).child(card)
    }
}
