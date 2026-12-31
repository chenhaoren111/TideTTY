mod app;
mod demo;
mod design;
mod field;
mod file_promise;
mod files;
mod local_proxy;
mod motion;
mod palette;
mod preview_render;
mod protocol;
mod proxy_shell;
mod settings;
mod sftp;
mod ssh;
mod storage;
mod terminal;
mod vault;

use gpui::{
    App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point, prelude::*, px, size,
};

#[cfg(target_os = "macos")]
fn native_view(
    window: &gpui::Window,
    _: objc2_foundation::MainThreadMarker,
) -> Option<objc2::rc::Retained<objc2_app_kit::NSView>> {
    use objc2::rc::Retained;
    use objc2_app_kit::NSView;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(raw) = handle.as_raw() else {
        return None;
    };
    // SAFETY: the AppKit handle borrows this live GPUI NSView. Retain it
    // only for the current window operation, always on the main thread.
    unsafe { Retained::retain(raw.ns_view.cast::<NSView>().as_ptr()) }
}

fn open_workspace(
    cx: &mut App,
    start: app::Start,
) -> gpui::Task<gpui::Result<gpui::WindowHandle<app::Workspace>>> {
    // GPUI cascades subsequent windows relative to the currently active one.
    let window_bounds = cx
        .windows()
        .is_empty()
        .then(|| WindowBounds::Windowed(Bounds::centered(None, size(px(1140.), px(710.)), cx)));
    cx.open_window(
        WindowOptions {
            window_bounds,
            // The custom strip handles both zoom clicks and native drag initiation.
            // Don't let AppKit consume the gesture before GPUI receives it.
            app_owns_titlebar_drag: true,
            window_min_size: Some(size(px(880.), px(580.))),
            titlebar: Some(TitlebarOptions {
                title: Some("TideTTY".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(17.), px(21.))),
            }),
            ..Default::default()
        },
        move |w, cx| cx.new(|cx| app::Workspace::new(start, w, cx)),
    )
}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        field::init(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
        open_workspace(cx, app::Start::Welcome).detach_and_log_err(cx);
        cx.activate(true);
    });
}
