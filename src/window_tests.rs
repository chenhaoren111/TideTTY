//! Exercise GPUI's actual focus tree, click targets and window lifecycle.
//! Each test window uses an in-memory store. No network or personal data.
use super::*;
use gpui::{TestAppContext, VisualTestContext, size};

// Capture the UI/transport boundary without opening a socket. The SSH
// suite exercises the corresponding handshakes with real in-memory peers.
struct Attempt {
    profile: Profile,
    pin: Option<String>,
    login: ssh::Login,
    input: mpsc::Receiver<Input>,
    events: mpsc::Sender<Event>,
}
#[derive(Default)]
pub(super) struct Dials(std::cell::RefCell<Vec<Attempt>>);
impl gpui::Global for Dials {}
impl Dials {
    pub(super) fn record(
        &self,
        profile: Profile,
        pin: Option<String>,
        login: ssh::Login,
        input: mpsc::Receiver<Input>,
        events: mpsc::Sender<Event>,
    ) {
        self.0.borrow_mut().push(Attempt {
            profile,
            pin,
            login,
            input,
            events,
        });
    }
}
fn attempt(v: &mut VisualTestContext) -> Attempt {
    v.update(|_, cx| {
        let mut pending = cx.global::<Dials>().0.borrow_mut();
        assert_eq!(
            pending.len(),
            1,
            "a click must start exactly one connection"
        );
        pending.pop().unwrap()
    })
}

fn active_tab(w: &Window, cx: &gpui::App) -> Entity<Tide> {
    let root = w.root::<Workspace>().unwrap().unwrap();
    let workspace = root.read(cx);
    workspace.tabs[workspace.active].clone()
}

fn workspace(cx: &mut TestAppContext) -> (Entity<Tide>, VisualTestContext) {
    cx.update(crate::field::init);
    cx.update(|cx| {
        cx.set_global(Dials::default());
        cx.set_global(Preferences::measure(
            crate::settings::Settings {
                motion: false,
                ..Default::default()
            },
            false,
            cx,
        ));
    });
    let window = cx.open_window(size(px(1140.), px(710.)), |w, cx| {
        Workspace::new(Start::Welcome, w, cx)
    });
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.update(|w, _| w.activate_window());
    visual.run_until_parked();
    let view = visual.update(|w, cx| active_tab(w, cx));
    (view, visual)
}
fn click(v: &mut VisualTestContext, x: f32, y: f32) {
    v.simulate_click(point(px(x), px(y)), Default::default());
}
#[gpui::test]
fn saved_host_roundtrip_and_masked_password_focus(cx: &mut TestAppContext) {
    let (view, mut v) = workspace(cx);
    click(&mut v, 80., 139.);
    v.update(|_, cx| assert_eq!(view.read(cx).panel, None));
    click(&mut v, 80., 166.);
    v.update(|_, cx| assert_eq!(view.read(cx).panel, Some(Panel::Hosts)));
    click(&mut v, 750., 146.);
    v.update(|w, cx| {
        let t = view.read(cx);
        assert_eq!(t.panel, Some(Panel::New));
        assert_eq!(t.kind, FormKind::Create);
        assert!(t.fields[5].focus_handle(cx).is_focused(w));
    });
    v.simulate_input("lab");
    v.simulate_keystrokes("tab");
    v.simulate_input("test");
    v.simulate_keystrokes("tab tab");
    v.simulate_input("guest");
    v.simulate_keystrokes("enter");
    v.update(|_, cx| {
        let t = view.read(cx);
        assert_eq!(t.panel, Some(Panel::Hosts), "{}", t.message);
        assert_eq!(t.hosts.len(), 1);
        assert_eq!(t.hosts[0].name, "lab");
        assert_eq!(t.hosts[0].profile.address(), "guest@test:22");
    });
    click(&mut v, 800., 240.);
    let request = attempt(&mut v);
    assert!(request.login.password.is_none() && !request.login.remember && request.pin.is_none());
    v.update(|_, cx| {
        let t = view.read(cx);
        assert_eq!(t.panel, Some(Panel::Connecting));
        assert_eq!(t.info().title, "lab");
        assert_eq!(request.profile.address(), "guest@test:22");
    });
    // Only the transport can request credentials after verification.
    assert!(
        request
            .events
            .try_send(Event::Password {
                key: false,
                can_remember: true,
                reason: "未保存密码"
            })
            .is_ok()
    );
    v.run_until_parked();
    v.update(|w, cx| {
        let t = view.read(cx);
        assert_eq!(t.panel, Some(Panel::Password));
        assert!(t.fields[4].focus_handle(cx).is_focused(w));
    });
    v.simulate_input("temporary");
    v.update(|_, cx| assert_eq!(view.read(cx).fields[4].read(cx).value(), "temporary"));
    v.simulate_keystrokes("escape");
    v.update(|_, cx| {
        let t = view.read(cx);
        assert!(t.pipe.is_none() && t.fields[4].read(cx).value().is_empty());
    });
    v.simulate_keystrokes("cmd-k");
    click(&mut v, 710., 240.);
    v.update(|_, cx| assert!(matches!(view.read(cx).panel, Some(Panel::Remove(_)))));
    click(&mut v, 740., 417.);
    v.update(|_, cx| assert!(view.read(cx).hosts.is_empty()));
}

#[gpui::test]
fn auth_toggle_discards_secrets_and_hides_irrelevant_fields(cx: &mut TestAppContext) {
    let (view, mut v) = workspace(cx);
    v.simulate_keystrokes("cmd-n");
    v.update(|w, cx| {
        let t = view.read(cx);
        assert_eq!(t.panel, Some(Panel::New));
        assert!(t.fields[0].focus_handle(cx).is_focused(w));
    });
    v.simulate_keystrokes("tab tab tab");
    v.simulate_input("testonly");
    click(&mut v, 570., 402.);
    v.update(|w, cx| {
        let t = view.read(cx);
        assert_eq!(t.auth, Auth::Key);
        assert!(t.fields[4].read(cx).value().is_empty());
        assert!(t.fields[3].focus_handle(cx).is_focused(w));
    });
    click(&mut v, 473., 402.);
    v.update(|w, cx| assert!(view.read(cx).fields[4].focus_handle(cx).is_focused(w)));
    v.simulate_keystrokes("cmd-k");
    v.update(|_, cx| assert_eq!(view.read(cx).panel, Some(Panel::Hosts)));
}

fn connect_mock(
    v: &mut VisualTestContext,
    view: &Entity<Tide>,
    host: &str,
) -> (mpsc::Sender<Event>, mpsc::Receiver<Input>) {
    let (tx, incoming) = mpsc::channel(4);
    let (events, rx) = mpsc::channel(4);
    v.update(|_, cx| {
        view.update(cx, |t, cx| {
            assert!(t.front && t.pipe.is_none());
            t.selected = Some(Profile::parse(host, "22", "guest", "").unwrap());
            t.attach(tx, rx, cx);
            t.title_dirty = true;
            cx.notify();
        })
    });
    assert!(events.try_send(Event::Connected).is_ok());
    v.run_until_parked();
    v.update(|_, cx| assert!(view.read(cx).live));
    (events, incoming)
}

#[gpui::test]
fn opening_and_closing_another_window_leaves_the_first_pipe_live(cx: &mut TestAppContext) {
    let (view, mut v) = workspace(cx);
    let (events, mut incoming) = connect_mock(&mut v, &view, "alpha.test");
    assert!(events.try_send(Event::Data(b"first".to_vec())).is_ok());
    v.run_until_parked();
    v.update(|_, cx| {
        let screen = view.read(cx).pipe.as_ref().unwrap().terminal.screen();
        assert_eq!(screen.lines[0][0].text, "first");
    });
    v.simulate_keystrokes("cmd-shift-n");
    let other = v.update(|w, cx| {
        assert!(view.read(cx).live);
        assert_eq!(view.read(cx).panel, None);
        assert_eq!(cx.windows().len(), 2);
        cx.windows()
            .into_iter()
            .find(|other| other.window_id() != w.window_handle().window_id())
            .unwrap()
    });
    let mut next = VisualTestContext::from_window(other, cx);
    next.update(|w, cx| {
        assert_eq!(active_tab(w, cx).read(cx).panel, Some(Panel::Hosts));
    });
    next.simulate_keystrokes("cmd-q");
    next.update(|w, cx| {
        assert_eq!(active_tab(w, cx).read(cx).panel, Some(Panel::Quit));
    });
    next.simulate_keystrokes("escape cmd-w");
    v.update(|w, cx| {
        assert_eq!(cx.windows().len(), 1);
        assert!(view.read(cx).live);
        w.activate_window();
    });
    v.simulate_input("x");
    assert!(matches!(incoming.try_recv(),Ok(Input::Data(text)) if text==b"x"));
    v.simulate_keystrokes("cmd-w");
    v.update(|_, cx| assert_eq!(view.read(cx).panel, Some(Panel::End)));
    v.simulate_keystrokes("escape");
    v.update(|_, cx| assert!(view.read(cx).live));
    assert!(
        events
            .try_send(Event::Disconnected("closed".into()))
            .is_ok()
    );
    v.run_until_parked();
    v.update(|_, cx| {
        let t = view.read(cx);
        assert!(!t.live && t.pipe.is_none());
        assert_eq!(t.panel, Some(Panel::Error));
    });
    assert!(events.is_closed());
}

#[gpui::test]
fn tab_clicks_and_shortcuts_keep_background_sessions_isolated(cx: &mut TestAppContext) {
    let (first, mut v) = workspace(cx);
    let (a, mut input_a) = connect_mock(&mut v, &first, "alpha.test");

    // Click the real +, then switch away from the still-open connection sheet.
    click(&mut v, 471., 27.);
    let second = v.update(|w, cx| {
        assert_eq!(cx.windows().len(), 1);
        let second = active_tab(w, cx);
        assert!(second != first);
        let t = second.read(cx);
        assert_eq!(t.panel, Some(Panel::Hosts));
        assert_eq!(t.header.len(), 2);
        second
    });
    // Manual entry remains available even when there are no saved hosts.
    click(&mut v, 609., 146.);
    v.update(|w, cx| assert!(second.read(cx).fields[0].focus_handle(cx).is_focused(w)));
    v.simulate_input("beta");
    click(&mut v, 350., 27.);
    v.update(|w, cx| {
        assert!(active_tab(w, cx) == first);
        assert!(first.read(cx).live);
        assert!(first.read(cx).ime.focus_handle(cx).is_focused(w));
    });
    click(&mut v, 500., 27.);
    v.update(|w, cx| {
        assert!(active_tab(w, cx) == second);
        let t = second.read(cx);
        assert_eq!(t.panel, Some(Panel::New));
        assert_eq!(t.fields[0].read(cx).value(), "beta");
    });

    let (b, mut input_b) = connect_mock(&mut v, &second, "beta.test");
    assert!(a.try_send(Event::Data(b"alpha-log".to_vec())).is_ok());
    assert!(b.try_send(Event::Data(b"beta-log".to_vec())).is_ok());
    v.run_until_parked();
    v.simulate_input("b");
    assert!(matches!(input_b.try_recv(), Ok(Input::Data(bytes)) if bytes == b"b"));
    assert!(input_a.is_empty());
    v.simulate_keystrokes("cmd-1");
    v.update(|w, cx| {
        assert!(active_tab(w, cx) == first);
        let t = first.read(cx);
        assert!(t.header.iter().all(|tab| tab.state == TabState::Live));
        let screen = t.pipe.as_ref().unwrap().terminal.screen();
        assert_eq!(screen.lines[0][0].text, "alpha-log");
    });
    v.simulate_input("a");
    assert!(matches!(input_a.try_recv(), Ok(Input::Data(bytes)) if bytes == b"a"));
    assert!(input_b.is_empty());
    v.simulate_keystrokes("ctrl-tab");
    v.update(|w, cx| {
        assert!(active_tab(w, cx) == second);
        let screen = second.read(cx).pipe.as_ref().unwrap().terminal.screen();
        assert_eq!(screen.lines[0][0].text, "beta-log");
    });

    // Closing the background tab must confirm the correct session first.
    click(&mut v, 444., 27.);
    v.update(|w, cx| {
        assert!(active_tab(w, cx) == first);
        assert_eq!(first.read(cx).panel, Some(Panel::End));
        assert!(first.read(cx).live && second.read(cx).live);
    });
    click(&mut v, 738., 413.);
    v.run_until_parked();
    assert!(matches!(input_a.try_recv(), Ok(Input::Close)));
    assert!(a.is_closed() && !b.is_closed());
    v.update(|w, cx| {
        assert_eq!(cx.windows().len(), 1);
        assert!(active_tab(w, cx) == second);
        assert_eq!(second.read(cx).header.len(), 1);
        assert!(second.read(cx).live);
    });
    v.simulate_input("z");
    assert!(matches!(input_b.try_recv(), Ok(Input::Data(bytes)) if bytes == b"z"));
}

#[gpui::test]
fn hosts_can_be_paged_and_edited_without_starting_a_connection(cx: &mut TestAppContext) {
    let (view, mut v) = workspace(cx);
    v.update(|_, cx| {
        let db = view.read(cx).store.as_ref().unwrap();
        for i in 1..=7 {
            db.save_host(
                None,
                &format!("lab{i}"),
                &Profile::parse(&format!("lab{i}.test"), "22", "guest", "").unwrap(),
            )
            .unwrap();
        }
    });
    v.simulate_keystrokes("cmd-k right");
    v.update(|_, cx| assert_eq!(view.read(cx).page, 1));
    click(&mut v, 660., 240.);
    v.update(|_, cx| {
        let t = view.read(cx);
        assert_eq!(t.kind, FormKind::Edit(2));
        assert_eq!(t.name, "lab2");
    });
    v.simulate_keystrokes("cmd-a");
    v.simulate_input("edited");
    v.simulate_keystrokes("enter");
    v.update(|_, cx| {
        let t = view.read(cx);
        assert_eq!(t.hosts.len(), 7);
        assert_eq!(t.hosts[5].name, "edited");
        assert_eq!(t.hosts[5].profile.host, "lab2.test");
        assert!(t.pipe.is_none());
    });
}

#[gpui::test]
fn quick_save_clears_password_and_does_not_connect(cx: &mut TestAppContext) {
    let (view, mut v) = workspace(cx);
    v.simulate_keystrokes("cmd-n");
    v.simulate_input("gateway");
    v.simulate_keystrokes("tab tab");
    v.simulate_input("guest");
    v.simulate_keystrokes("tab");
    v.simulate_input("temporary");
    click(&mut v, 393., 565.);
    v.update(|_, cx| {
        let t = view.read(cx);
        assert_eq!(t.panel, Some(Panel::Hosts));
        assert_eq!(t.hosts[0].name, "guest@gateway:22");
        assert!(t.hosts[0].profile.key_file.is_none());
        assert!(t.fields[4].read(cx).value().is_empty());
        assert!(t.pipe.is_none());
    });
}

#[gpui::test]
fn quick_save_with_remember_defers_password_storage_until_login(cx: &mut TestAppContext) {
    let (view, mut v) = workspace(cx);
    let p = Profile::parse("quick-save.test", "22", "guest", "").unwrap();
    let pin = "SHA256:QuickSave";
    v.update(|_, cx| {
        view.read(cx)
            .store
            .as_ref()
            .unwrap()
            .trust(&p, pin)
            .unwrap()
    });
    v.simulate_keystrokes("cmd-n");
    v.simulate_input(&p.host);
    v.simulate_keystrokes("tab tab");
    v.simulate_input(&p.user);
    v.simulate_keystrokes("tab");
    v.simulate_input("temporary");
    click(&mut v, 655., 403.);
    click(&mut v, 393., 565.);
    let request = attempt(&mut v);
    assert_eq!(request.profile, p);
    assert_eq!(request.pin.as_deref(), Some(pin));
    assert!(request.login.remember);
    assert!(request.login.password.as_ref().unwrap().as_str() == "temporary");
    assert!(crate::vault::read(&p, pin).unwrap().is_none());
    v.update(|_, cx| {
        let t = view.read(cx);
        assert_eq!(t.panel, Some(Panel::Connecting));
        assert!(t.fields[4].read(cx).value().is_empty());
        assert_eq!(t.store.as_ref().unwrap().hosts().unwrap()[0].profile, p);
    });
}

#[gpui::test]
fn opening_same_saved_host_and_recent_target_never_reuses_a_live_tab(cx: &mut TestAppContext) {
    let (first, mut v) = workspace(cx);
    let p = Profile::parse("shared.test", "2222", "guest", "").unwrap();
    let pin = "SHA256:Example";
    v.update(|_, cx| {
        let db = first.read(cx).store.as_ref().unwrap();
        db.save_host(None, "dev", &p).unwrap();
        db.trust(&p, pin).unwrap();
    });
    v.simulate_keystrokes("cmd-k");
    click(&mut v, 800., 240.);
    let a = attempt(&mut v);
    assert!(a.events.try_send(Event::Connected).is_ok());
    v.run_until_parked();
    click(&mut v, 430., 27.);
    v.update(|w, cx| {
        let selected = active_tab(w, cx);
        let t = selected.read(cx);
        assert_eq!(t.panel, Some(Panel::Hosts));
        assert_eq!(t.hosts.len(), 1);
        assert_eq!(t.hosts[0].name, "dev");
        assert_eq!(t.header.len(), 2);
        assert_eq!(t.header[0].title, "dev");
        assert!(first.read(cx).live);
    });
    // Select a row in the new tab. It must dial in place without a third draft.
    click(&mut v, 365., 240.);
    let b = attempt(&mut v);
    let second = v.update(|w, cx| {
        let tab = active_tab(w, cx);
        assert!(tab != first && first.read(cx).live);
        assert_eq!(tab.read(cx).panel, Some(Panel::Connecting));
        assert_eq!(tab.read(cx).header.len(), 2);
        assert_eq!(
            tab.read(cx)
                .header
                .iter()
                .map(|e| e.ordinal)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        assert!(tab.read(cx).header.iter().all(|entry| entry.title == "dev"));
        tab
    });
    assert!(b.events.try_send(Event::Connected).is_ok());
    v.run_until_parked();
    click(&mut v, 70., 302.);
    let c = attempt(&mut v);
    for request in [&a, &b, &c] {
        assert_eq!(request.profile, p);
        assert_eq!(request.pin.as_deref(), Some(pin));
        assert!(request.login.password.is_none() && !request.login.remember);
        assert!(request.input.is_empty() && !request.events.is_closed());
    }
    v.update(|w, cx| {
        let tab = active_tab(w, cx);
        assert!(tab != second && tab != first);
        assert_eq!(tab.read(cx).header.len(), 3);
        assert_eq!(
            tab.read(cx)
                .header
                .iter()
                .map(|e| e.ordinal)
                .collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert_eq!(tab.read(cx).panel, Some(Panel::Connecting));
        assert!(tab.read(cx).header.iter().all(|entry| entry.title == "dev"));
        assert_eq!(cx.windows().len(), 1);
    });
    v.simulate_keystrokes("cmd-w cmd-n");
    v.update(|w, cx| {
        let tab = active_tab(w, cx);
        assert_eq!(tab.read(cx).panel, Some(Panel::New));
        assert_eq!(tab.read(cx).header.len(), 3);
        assert!(first.read(cx).live && second.read(cx).live);
        assert_eq!(cx.windows().len(), 1);
    });
    assert!(
        a.input.is_empty() && b.input.is_empty() && !a.events.is_closed() && !b.events.is_closed()
    );
}

#[gpui::test]
fn picker_cancel_and_saved_password_retry_stay_in_their_tab(cx: &mut TestAppContext) {
    let (first, mut v) = workspace(cx);
    let p = Profile::parse("saved.test", "22", "guest", "").unwrap();
    v.update(|_, cx| {
        let db = first.read(cx).store.as_ref().unwrap();
        db.save_host(None, "集群", &p).unwrap();
        db.trust(&p, "SHA256:trusted").unwrap();
    });
    let (_a, input_a) = connect_mock(&mut v, &first, "other.test");
    v.simulate_keystrokes("cmd-t escape");
    v.update(|w, cx| {
        assert!(first == active_tab(w, cx));
        assert_eq!(first.read(cx).header.len(), 1);
    });
    v.simulate_keystrokes("cmd-k");
    click(&mut v, 800., 240.);
    let mut request = attempt(&mut v);
    v.update(|w, cx| {
        let t = active_tab(w, cx);
        assert!(first != t);
        assert_eq!(t.read(cx).panel, Some(Panel::Connecting));
        assert_eq!(t.read(cx).info().title, "集群");
    });
    assert!(
        request
            .events
            .try_send(Event::Password {
                key: false,
                can_remember: true,
                reason: "已保存的密码未通过验证，请重新输入"
            })
            .is_ok()
    );
    v.run_until_parked();
    click(&mut v, 351., 402.);
    v.simulate_input("replacement");
    v.simulate_keystrokes("enter");
    assert!(matches!(request.input.try_recv(),Ok(Input::Secret(s,true)) if s=="replacement"));
    assert!(input_a.is_empty());
    v.update(|w, cx| {
        let t = active_tab(w, cx);
        assert_eq!(t.read(cx).panel, Some(Panel::Connecting));
        assert!(t.read(cx).fields[4].read(cx).value().is_empty());
    });
}

#[gpui::test]
fn direct_connection_discards_manual_draft_credentials_and_handles_key_hosts(
    cx: &mut TestAppContext,
) {
    let (first, mut v) = workspace(cx);
    let p = Profile::parse("other.test", "2222", "guest", "~/id_test").unwrap();
    v.update(|_, cx| {
        first
            .read(cx)
            .store
            .as_ref()
            .unwrap()
            .save_host(None, "文件服务器", &p)
            .unwrap();
    });
    v.simulate_keystrokes("cmd-n tab tab tab");
    v.simulate_input("draft-only");
    click(&mut v, 655., 403.);
    v.simulate_keystrokes("cmd-k");
    click(&mut v, 800., 240.);
    let request = attempt(&mut v);
    assert_eq!(request.profile, p);
    assert!(request.login.password.is_none() && !request.login.remember);
    v.update(|_, cx| {
        let t = first.read(cx);
        assert!(t.fields[4].read(cx).value().is_empty());
        assert_eq!(t.info().title, "文件服务器");
        assert_eq!(t.auth, Auth::Key);
        assert!(!t.remember);
    });
}

#[gpui::test]
fn remember_is_per_tab_and_forgetting_requires_confirmation(cx: &mut TestAppContext) {
    let (first, mut v) = workspace(cx);
    let p = Profile::parse("remember.test", "22", "guest", "").unwrap();
    let pin = "SHA256:Example";
    v.update(|_, cx| {
        first
            .read(cx)
            .store
            .as_ref()
            .unwrap()
            .trust(&p, pin)
            .unwrap()
    });
    crate::vault::write(&p, pin, "sample").unwrap();
    v.simulate_keystrokes("cmd-n");
    v.simulate_input(&p.host);
    v.simulate_keystrokes("tab tab");
    v.simulate_input(&p.user);
    v.simulate_keystrokes("tab");
    v.simulate_input("draft");
    click(&mut v, 655., 403.);
    v.update(|_, cx| assert!(first.read(cx).remember));
    v.simulate_keystrokes("cmd-t");
    v.update(|w, cx| {
        let tab = active_tab(w, cx);
        assert!(tab != first && !tab.read(cx).remember);
        assert!(tab.read(cx).fields[4].read(cx).value().is_empty());
    });
    v.simulate_keystrokes("cmd-1");
    v.update(|w, cx| {
        let t = first.read(cx);
        assert!(t.remember && t.fields[4].focus_handle(cx).is_focused(w));
        assert!(t.fields[4].read(cx).value() == "draft");
    });
    click(&mut v, 766., 444.);
    v.update(|_, cx| assert_eq!(first.read(cx).panel, Some(Panel::ForgetPassword)));
    v.simulate_keystrokes("escape");
    assert!(crate::vault::read(&p, pin).unwrap().is_some());
    click(&mut v, 766., 444.);
    click(&mut v, 745., 414.);
    v.run_until_parked();
    assert!(crate::vault::read(&p, pin).unwrap().is_none());
    v.update(|_, cx| {
        let t = first.read(cx);
        assert!(!t.remember && !t.forgetting_busy);
        assert_eq!(t.panel, Some(Panel::New));
        assert!(t.fields[4].read(cx).value().is_empty());
        assert_eq!(
            t.store.as_ref().unwrap().pin(&p).unwrap().as_deref(),
            Some(pin)
        );
    });
}

#[gpui::test]
fn settings_save_and_apply_to_new_windows(cx: &mut TestAppContext) {
    let (view, mut v) = workspace(cx);
    click(&mut v, 100., 670.);
    v.update(|_, cx| {
        let tab = view.read(cx);
        assert_eq!(tab.panel, Some(Panel::Settings));
        assert_eq!(tab.section, Section::General);
    });
    for y in [211., 268., 325., 438., 495.] {
        click(&mut v, 852., y);
    }
    v.update(|_, cx| {
        let tab = view.read(cx);
        let saved = tab.store.as_ref().unwrap().settings().unwrap();
        assert_eq!(tab.prefs.settings, saved);
        assert!(saved.start_hosts && !saved.sidebar && !saved.show_recent);
        assert!(!saved.copy_on_select && !saved.right_click_paste);
        assert!(
            tab.expanded,
            "a startup default must not resize the current session"
        );
    });
    click(&mut v, 825., 557.);
    v.update(|_, cx| assert_eq!(view.read(cx).panel, None));
    // The old sidebar switch no longer handles clicks. General still persists both states.
    click(&mut v, 195., 592.);
    v.update(|_, cx| assert!(!view.read(cx).prefs.settings.motion));
    v.simulate_keystrokes("cmd-,");
    v.update(|_, cx| assert_eq!(view.read(cx).panel, Some(Panel::Settings)));
    for enabled in [true, false] {
        click(&mut v, 852., 381.);
        v.update(|_, cx| {
            let t = view.read(cx);
            assert_eq!(t.prefs.settings.motion, enabled);
            assert_eq!(
                t.store.as_ref().unwrap().settings().unwrap().motion,
                enabled
            );
        });
    }
    v.simulate_keystrokes("escape");
    let window = cx.open_window(size(px(1140.), px(710.)), |w, cx| {
        Workspace::new(Start::Welcome, w, cx)
    });
    let mut next = VisualTestContext::from_window(window.into(), cx);
    next.update(|w, _| w.activate_window());
    next.run_until_parked();
    next.update(|w, cx| {
        let active = active_tab(w, cx);
        let tab = active.read(cx);
        assert_eq!(tab.panel, Some(Panel::Hosts));
        assert!(!tab.expanded && !tab.prefs.settings.show_recent);
        assert!(!tab.prefs.settings.copy_on_select && !tab.prefs.settings.right_click_paste);
    });
    next.simulate_keystrokes("cmd-,");
    for y in [325., 438., 495.] {
        click(&mut next, 852., y);
    }
    next.simulate_keystrokes("escape");
    next.update(|w, cx| {
        assert_eq!(active_tab(w, cx).read(cx).panel, Some(Panel::Hosts));
        let prefs = view.read(cx).prefs.settings;
        assert!(prefs.show_recent && prefs.copy_on_select && prefs.right_click_paste);
        assert!(cx.global::<Dials>().0.borrow().is_empty());
    });
}

#[gpui::test]
fn appearance_updates_a_live_terminal_and_restores_input(cx: &mut TestAppContext) {
    use crate::settings::{FontChoice, Theme};
    let (view, mut v) = workspace(cx);
    let (events, mut incoming) = connect_mock(&mut v, &view, "theme.test");
    assert!(events.try_send(Event::Data(b"hello".to_vec())).is_ok());
    v.run_until_parked();
    click(&mut v, 100., 670.);
    click(&mut v, 310., 255.);
    click(&mut v, 806., 260.);
    v.update(|_, cx| {
        let t = view.read(cx);
        assert_eq!(t.prefs.settings.theme, Theme::Daylight);
        let screen = t.pipe.as_ref().unwrap().terminal.screen();
        assert_eq!(screen.lines[0][0].text, "hello");
        assert_eq!(screen.lines[0][0].fg, 0x263347);
    });
    assert!(incoming.try_recv().is_err());
    click(&mut v, 680., 344.);
    v.simulate_keystrokes("escape");
    v.update(|_, cx| {
        let t = view.read(cx);
        assert!(!t.font_menu);
        assert_eq!(t.panel, Some(Panel::Settings));
    });
    click(&mut v, 680., 344.);
    let count = v.update(|_, cx| {
        assert!(view.read(cx).font_menu);
        cx.global::<Fonts>().0.len()
    });
    let top = 118. + 249_f32.min(459. - (32. * count as f32 + 12.));
    click(&mut v, 650., top + 54.);
    let before = v.update(|_, cx| {
        let t = view.read(cx);
        assert!(!t.font_menu);
        assert_eq!(t.prefs.settings.font, FontChoice::Monaco);
        t.grid
    });
    while let Ok(input) = incoming.try_recv() {
        assert!(matches!(input, Input::Resize(..)));
    }
    click(&mut v, 858., 397.);
    let after = v.update(|_, cx| {
        let t = view.read(cx);
        assert_eq!(t.prefs.settings.size, 16);
        assert_eq!(
            t.prefs.settings,
            t.store.as_ref().unwrap().settings().unwrap()
        );
        assert!(t.live);
        t.grid
    });
    assert_ne!(before, after);
    assert!(matches!(incoming.try_recv(), Ok(Input::Resize(cols,rows)) if (cols,rows)==after));
    v.simulate_keystrokes("escape");
    v.update(|w, cx| assert!(view.read(cx).ime.focus_handle(cx).is_focused(w)));
    v.simulate_input("x");
    assert!(matches!(incoming.try_recv(),Ok(Input::Data(text)) if text==b"x"));
}

#[gpui::test]
fn scroll_stays_in_the_terminal_with_the_sidebar_open_or_closed(cx: &mut TestAppContext) {
    let (view, mut v) = workspace(cx);
    let scroll = |v: &mut VisualTestContext, x, y| {
        v.simulate_event(ScrollEvent {
            position: point(px(x), px(y)),
            delta: gpui::ScrollDelta::Lines(point(0., 1.)),
            ..Default::default()
        })
    };
    for (x, y) in [
        (70., 120.),
        (248., 170.),
        (670., 51.),
        (800., 686.),
        (1137., 180.),
    ] {
        scroll(&mut v, x, y);
    }
    v.update(|_, cx| assert_eq!(view.read(cx).demo.offset, 0));
    scroll(&mut v, 310., 170.);
    v.update(|_, cx| assert_eq!(view.read(cx).demo.offset, 1));
    click(&mut v, 272., 28.);
    v.update(|_, cx| assert!(!view.read(cx).expanded));
    scroll(&mut v, 248., 170.);
    v.update(|_, cx| assert_eq!(view.read(cx).demo.offset, 2));
    v.simulate_keystrokes("cmd-,");
    scroll(&mut v, 310., 170.);
    v.update(|_, cx| assert_eq!(view.read(cx).demo.offset, 2));
}

#[gpui::test]
fn file_picker_is_bound_to_its_tab_and_transfer_can_be_cancelled(cx: &mut TestAppContext) {
    use crate::files::{Entry, Kind, Update};
    let (tab, mut v) = workspace(cx);
    let (events, mut input) = connect_mock(&mut v, &tab, "files.test");
    let next_job = |input: &mut mpsc::Receiver<Input>| loop {
        match input.try_recv() {
            Ok(Input::Resize(..)) => continue,
            Ok(Input::Files(job)) => break job,
            _ => panic!("expected a file request and no shell input"),
        }
    };
    click(&mut v, 997., 27.);
    assert!(matches!(next_job(&mut input).op,Operation::List(ref path) if path=="."));
    let entries = vec![
        Entry {
            name: "数据".into(),
            kind: Kind::Directory,
            size: None,
        },
        Entry {
            name: "results.tsv".into(),
            kind: Kind::File,
            size: Some(12),
        },
    ];
    let listing = || {
        Event::Files(Update::Directory {
            path: "/work".into(),
            entries: entries.clone(),
        })
    };
    assert!(events.try_send(listing()).is_ok());
    v.run_until_parked();
    v.update(|_, cx| assert!(tab.read(cx).files.open));
    click(&mut v, 890., 244.);
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|_| Some("/tmp/renamed.tsv".into()));
    v.run_until_parked();
    let job = next_job(&mut input);
    assert!(
        matches!(job.op,Operation::Download{local,remote} if local.as_path()==std::path::Path::new("/tmp/renamed.tsv")&&remote=="/work/results.tsv")
    );
    assert!(
        events
            .try_send(Event::Files(Update::Progress(5, Some(12))))
            .is_ok()
    );
    v.run_until_parked();
    click(&mut v, 1093., 653.);
    assert!(job.cancelled.load(std::sync::atomic::Ordering::Relaxed));
    assert!(events.try_send(Event::Files(Update::Cancelled)).is_ok());
    v.run_until_parked();
    click(&mut v, 1036., 82.);
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(options.files && !options.multiple && options.directories);
        Some(vec!["/tmp/实验 1.tsv".into()])
    });
    v.run_until_parked();
    assert!(
        matches!(next_job(&mut input).op,Operation::Upload{remote,..} if remote=="/work/实验 1.tsv")
    );
    v.simulate_keystrokes("cmd-t");
    v.update(|w, cx| assert!(!active_tab(w, cx).read(cx).files.open));
    assert!(events.try_send(Event::Files(Update::Finished(25))).is_ok());
    v.run_until_parked();
    assert!(matches!(next_job(&mut input).op,Operation::List(ref path) if path=="/work"));
    assert!(events.try_send(listing()).is_ok());
    v.simulate_keystrokes("cmd-1");
    v.run_until_parked();
    click(&mut v, 838., 210.);
    assert!(matches!(next_job(&mut input).op,Operation::List(ref path) if path=="/work/数据"));
    assert!(
        events
            .try_send(Event::Files(Update::Failed("拒绝访问".into())))
            .is_ok()
    );
    v.run_until_parked();
    v.update(|_, cx| {
        let t = tab.read(cx);
        assert!(t.live && t.files.error && t.files.open);
        assert_eq!(t.files.path, "/work");
    });
    click(&mut v, 906., 128.);
    v.update(|w, cx| assert!(tab.read(cx).fields[6].focus_handle(cx).is_focused(w)));
    v.simulate_input("/test");
    v.simulate_keystrokes("enter");
    assert!(matches!(next_job(&mut input).op,Operation::List(ref path) if path=="/work/test"));
    assert!(events.try_send(listing()).is_ok());
    v.run_until_parked();
    v.simulate_keystrokes("cmd-shift-f");
    v.update(|w, cx| {
        assert!(!tab.read(cx).files.open && tab.read(cx).ime.focus_handle(cx).is_focused(w))
    });
}

#[gpui::test]
fn finder_drop_uses_the_visible_panel_directory_and_never_clicks_through(cx: &mut TestAppContext) {
    use crate::files::{Entry, Kind, Operation, Update};
    use gpui::FileDropEvent;
    let (view, mut v) = workspace(cx);
    let (events, mut incoming) = connect_mock(&mut v, &view, "drop.test");
    let drop_files = |v: &mut VisualTestContext, x, y, paths: &[&str]| {
        let position = point(px(x), px(y));
        v.simulate_event(FileDropEvent::Entered {
            position: point(px(5.), px(90.)),
            paths: gpui::ExternalPaths(paths.iter().map(std::path::PathBuf::from).collect()),
        });
        v.simulate_event(FileDropEvent::Pending { position });
        v.run_until_parked();
        v.simulate_event(FileDropEvent::Submit { position });
        v.simulate_event(FileDropEvent::Ended);
        v.run_until_parked();
    };
    let paths = &["/tmp/数据 1.tsv"];
    drop_files(&mut v, 864., 387., paths);
    assert!(incoming.is_empty(), "hidden panel");
    click(&mut v, 997., 27.);
    assert!(matches!(incoming.try_recv(), Ok(Input::Files(_))));
    while let Ok(msg) = incoming.try_recv() {
        assert!(matches!(msg, Input::Resize(..)));
    }
    drop_files(&mut v, 864., 387., paths);
    assert!(incoming.is_empty(), "waiting for initial directory");
    assert!(
        events
            .try_send(Event::Files(Update::Directory {
                path: "/home/guest".into(),
                entries: vec![
                    Entry {
                        name: "子目录".into(),
                        kind: Kind::Directory,
                        size: None,
                    },
                    Entry {
                        name: "readme.txt".into(),
                        kind: Kind::File,
                        size: Some(12),
                    },
                ]
            }))
            .is_ok()
    );
    v.run_until_parked();
    drop_files(&mut v, 344., 180., paths);
    assert!(incoming.is_empty(), "over the terminal");
    click(&mut v, 906., 128.);
    v.update(|_, cx| assert_eq!(view.read(cx).panel, Some(Panel::FilePath)));
    drop_files(&mut v, 1044., 520., paths);
    assert!(incoming.is_empty(), "modal is open");
    v.simulate_keystrokes("escape");
    // Finder can enter directly after a keypress, without a mouse move.
    v.update(|w, cx| {
        assert!(w.last_input_was_keyboard());
        assert!(view.read(cx).panel.is_none());
    });
    drop_files(&mut v, 864., 387., &["/tmp/a", "/tmp/b"]);
    assert!(incoming.is_empty(), "multiple files");
    v.update(|_, cx| assert!(view.read(cx).files.error));
    // All parts of the panel, including the internal download zone, should
    // target the same displayed directory when dragging in from Finder.
    for (x, y) in [
        (864., 387.),
        (839., 209.),
        (890., 244.),
        (1036., 82.),
        (893., 664.),
        (906., 128.),
    ] {
        drop_files(&mut v, x, y, paths);
        let Ok(Input::Files(job)) = incoming.try_recv() else {
            panic!("expected a file request at ({x}, {y})");
        };
        let Operation::Upload { remote, local } = job.op else {
            panic!("dropping on a row must not activate it");
        };
        assert_eq!(remote, "/home/guest/数据 1.tsv");
        assert_eq!(local, std::path::Path::new(paths[0]));
        assert!(!cx.did_prompt_for_paths() && !cx.did_prompt_for_new_path());
        v.update(|_, cx| assert!(view.read(cx).panel.is_none()));
        drop_files(&mut v, 932., 327., paths);
        assert!(incoming.is_empty(), "busy panel");
        assert!(events.try_send(Event::Files(Update::Cancelled)).is_ok());
        v.run_until_parked();
    }
}

#[gpui::test]
fn offline_file_button_connects_selected_host_without_a_second_login(cx: &mut TestAppContext) {
    let (view, mut v) = workspace(cx);
    v.update(|_, cx| {
        let store = view.read(cx).store.as_ref().unwrap();
        let profile = Profile::parse("alias.example", "2222", "guest", "").unwrap();
        store.save_host(None, "qa", &profile).unwrap();
        store.save_host(None, "另一入口", &profile).unwrap();
    });
    v.simulate_keystrokes("cmd-shift-f");
    v.update(|_, cx| assert_eq!(view.read(cx).panel, Some(Panel::Hosts)));
    click(&mut v, 366., 302.);
    let mut peer = attempt(&mut v);
    assert!(peer.events.try_send(Event::Connected).is_ok());
    v.run_until_parked();
    v.update(|_, cx| {
        let tab = view.read(cx);
        assert!(tab.live && tab.files.open);
        assert_eq!(tab.recent[0].name, "qa");
    });
    assert!(matches!(peer.input.try_recv(), Ok(Input::Files(_))));
    assert!(
        peer.events
            .try_send(Event::Files(crate::files::Update::Failed(
                "SFTP 未启用".into()
            )))
            .is_ok()
    );
    v.run_until_parked();
    v.update(|_, cx| assert!(view.read(cx).live));
    click(&mut v, 70., 302.);
    let other = attempt(&mut v);
    assert_eq!(other.profile, peer.profile);
    v.update(|w, cx| {
        let next = active_tab(w, cx);
        assert_eq!(next.read(cx).session_name, "qa");
        assert!(!next.read(cx).files.open);
    });
}

// The mock captures the file promise only, so a drag cannot touch Finder,
// the local filesystem or the network in a simulated window.
#[derive(Default)]
pub(super) struct Finder(std::cell::RefCell<Vec<(String, bool, crate::file_promise::Offer)>>);
impl gpui::Global for Finder {}
impl Finder {
    pub(super) fn record(&self, name: &str, is_dir: bool, offer: crate::file_promise::Offer) {
        self.0.borrow_mut().push((name.into(), is_dir, offer));
    }
}

fn remote_drag(v: &mut VisualTestContext) -> crate::file_promise::Offer {
    let start = point(px(855.), px(212.));
    let moved = point(px(1160.), px(212.));
    v.simulate_mouse_down(start, MouseButton::Left, Default::default());
    v.simulate_mouse_move(moved, MouseButton::Left, Default::default());
    v.run_until_parked();
    // Even a release on the original row must not open the save dialog.
    v.simulate_mouse_up(start, MouseButton::Left, Default::default());
    v.run_until_parked();
    v.update(|_, cx| {
        assert!(!cx.has_active_drag(), "AppKit takes over the GPUI drag");
        let mut requests = cx.global::<Finder>().0.borrow_mut();
        assert_eq!(requests.len(), 1);
        let (name, is_dir, offer) = requests.pop().unwrap();
        assert!(!is_dir);
        assert_eq!(name, "结果 1.tsv");
        offer
    })
}

fn accept_drop(offer: crate::file_promise::Offer) -> std::rc::Rc<std::cell::RefCell<Vec<bool>>> {
    let result = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let captured = result.clone();
    let _ = offer.send(crate::file_promise::Destination::new(
        "/tmp/结果 1 2.tsv".into(),
        move |ok| captured.borrow_mut().push(ok),
    ));
    result
}

#[gpui::test]
fn drag_out_is_lazy_and_only_fulfils_finders_promise_on_the_original_tab(cx: &mut TestAppContext) {
    use crate::files::{Entry, Kind, Update};
    cx.update(|cx| cx.set_global(Finder::default()));
    let (tab, mut v) = workspace(cx);
    let (events, mut input) = connect_mock(&mut v, &tab, "files.test");
    click(&mut v, 997., 27.);
    assert!(matches!(input.try_recv(), Ok(Input::Files(_))));
    while let Ok(msg) = input.try_recv() {
        assert!(matches!(msg, Input::Resize(..)));
    }
    let listing = |path: &str| {
        Event::Files(Update::Directory {
            path: path.into(),
            entries: vec![
                Entry {
                    name: "结果 1.tsv".into(),
                    kind: Kind::File,
                    size: Some(64),
                },
                Entry {
                    name: "子目录".into(),
                    kind: Kind::Directory,
                    size: None,
                },
            ],
        })
    };
    assert!(events.try_send(listing("/work")).is_ok());
    v.run_until_parked();

    // Escape, missing drop destination, or an unsupported target.
    drop(remote_drag(&mut v));
    v.run_until_parked();
    assert!(!cx.did_prompt_for_new_path() && input.is_empty());
    let offer = remote_drag(&mut v);
    assert!(!cx.did_prompt_for_new_path() && input.is_empty());

    // Change directory and switch tabs before Finder asks for file contents.
    click(&mut v, 849., 242.);
    assert!(
        matches!(input.try_recv(), Ok(Input::Files(job)) if matches!(&job.op,Operation::List(path) if path=="/work/子目录"))
    );
    assert!(events.try_send(listing("/work/子目录")).is_ok());
    v.run_until_parked();
    v.simulate_keystrokes("cmd-t");
    let result = accept_drop(offer);
    v.run_until_parked();
    assert!(
        matches!(input.try_recv(), Ok(Input::Files(job)) if matches!(&job.op,Operation::FinderDownload{local,remote,is_dir:false}
        if local == std::path::Path::new("/tmp/结果 1 2.tsv") && remote=="/work/结果 1.tsv"))
    );
    assert!(
        events
            .try_send(Event::Files(Update::Progress(10, Some(64))))
            .is_ok()
    );
    v.run_until_parked();
    assert!(result.borrow().is_empty());
    v.update(|w, cx| {
        assert!(!active_tab(w, cx).read(cx).files.locked());
        assert_eq!(tab.read(cx).files.progress, Some((10, Some(64))));
    });
    assert!(events.try_send(Event::Files(Update::Finished(64))).is_ok());
    v.run_until_parked();
    assert_eq!(&*result.borrow(), &[true]);
    assert!(input.is_empty());
}

#[gpui::test]
fn drag_out_rejects_busy_and_stale_sessions_and_reports_cancellation_once(cx: &mut TestAppContext) {
    use crate::files::{Entry, Kind, Update};
    cx.update(|cx| cx.set_global(Finder::default()));
    let (tab, mut v) = workspace(cx);
    let (events, mut input) = connect_mock(&mut v, &tab, "files.test");
    click(&mut v, 997., 27.);
    assert!(matches!(input.try_recv(), Ok(Input::Files(_))));
    while let Ok(msg) = input.try_recv() {
        assert!(matches!(msg, Input::Resize(..)));
    }
    assert!(
        events
            .try_send(Event::Files(Update::Directory {
                path: "/work".into(),
                entries: vec![Entry {
                    name: "结果 1.tsv".into(),
                    kind: Kind::File,
                    size: Some(64)
                }],
            }))
            .is_ok()
    );
    v.run_until_parked();
    let late = remote_drag(&mut v);
    let duplicate = remote_drag(&mut v);
    let status = accept_drop(remote_drag(&mut v));
    v.run_until_parked();
    let Ok(Input::Files(job)) = input.try_recv() else {
        panic!("expected a download")
    };
    let refused = accept_drop(duplicate);
    v.run_until_parked();
    assert_eq!(&*refused.borrow(), &[false]);
    assert!(input.is_empty());
    click(&mut v, 1093., 653.);
    assert!(job.cancelled.load(std::sync::atomic::Ordering::Relaxed));
    assert!(events.try_send(Event::Files(Update::Cancelled)).is_ok());
    v.run_until_parked();
    assert_eq!(&*status.borrow(), &[false]);
    let second = accept_drop(remote_drag(&mut v));
    v.run_until_parked();
    assert!(matches!(input.try_recv(), Ok(Input::Files(_))));
    v.update(|_, cx| tab.update(cx, |t, cx| t.stop(cx)));
    v.run_until_parked();
    assert_eq!(&*second.borrow(), &[false]);
    let (_other, mut next) = connect_mock(&mut v, &tab, "other.test");
    let stale = accept_drop(late);
    v.run_until_parked();
    assert_eq!(&*stale.borrow(), &[false]);
    // Closing the panel on disconnect may reflow the next terminal.
    while let Ok(msg) = next.try_recv() {
        assert!(matches!(msg, Input::Resize(..)), "stale file request");
    }
}

#[gpui::test]
fn folder_arrow_and_drag_download_choose_correct_destination(cx: &mut TestAppContext) {
    use crate::files::{Entry, Kind, Update};
    cx.update(|cx| cx.set_global(Finder::default()));
    let (tab, mut v) = workspace(cx);
    let (events, mut input) = connect_mock(&mut v, &tab, "folders.example");
    click(&mut v, 997., 27.);
    assert!(matches!(input.try_recv(), Ok(Input::Files(_))));
    while let Ok(msg) = input.try_recv() {
        assert!(matches!(msg, Input::Resize(..)));
    }
    assert!(
        events
            .try_send(Event::Files(Update::Directory {
                path: "/project".into(),
                entries: vec![Entry {
                    name: "数据".into(),
                    kind: Kind::Directory,
                    size: None
                }],
            }))
            .is_ok()
    );
    v.run_until_parked();
    click(&mut v, 1105., 212.);
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && !options.files && !options.multiple);
        Some(vec!["/tmp/test".into()])
    });
    v.run_until_parked();
    assert!(
        matches!(input.try_recv(),Ok(Input::Files(job)) if matches!(&job.op,
        Operation::DownloadFolder {local,remote} if local==std::path::Path::new("/tmp/test/数据") && remote=="/project/数据"))
    );
    assert!(events.try_send(Event::Files(Update::Finished(0))).is_ok());
    v.run_until_parked();
    v.simulate_mouse_down(
        point(px(850.), px(211.)),
        MouseButton::Left,
        Default::default(),
    );
    let moved = point(px(1160.), px(309.));
    v.simulate_mouse_move(moved, MouseButton::Left, Default::default());
    v.simulate_mouse_up(moved, MouseButton::Left, Default::default());
    v.run_until_parked();
    assert!(input.is_empty());
    let offer = v.update(|_, cx| {
        let (name, is_dir, offer) = cx.global::<Finder>().0.borrow_mut().pop().unwrap();
        assert!(is_dir);
        assert_eq!(name, "数据");
        offer
    });
    let (done, mut result) = tokio::sync::oneshot::channel();
    assert!(
        offer
            .send(crate::file_promise::Destination::new(
                "/tmp/数据 2".into(),
                move |ok| {
                    let _ = done.send(ok);
                }
            ))
            .is_ok()
    );
    v.run_until_parked();
    assert!(
        matches!(input.try_recv(),Ok(Input::Files(job)) if matches!(&job.op,
        Operation::FinderDownload {local,remote,is_dir:true} if local==std::path::Path::new("/tmp/数据 2") && remote=="/project/数据"))
    );
    assert!(result.try_recv().is_err());
    assert!(events.try_send(Event::Files(Update::Finished(1))).is_ok());
    v.run_until_parked();
    assert!(result.try_recv().unwrap());
}

fn mock_screenshot(v: &mut VisualTestContext) {
    v.update(|_, cx| {
        cx.write_to_clipboard(ClipboardItem::new_image(&gpui::Image {
            format: gpui::ImageFormat::Png,
            bytes: vec![1, 2, 3],
            id: 123,
        }))
    });
    v.simulate_keystrokes("cmd-v");
    v.run_until_parked();
}

#[gpui::test]
fn image_paste_waits_for_upload_and_never_sends_enter_or_leaks_to_another_tab(
    cx: &mut TestAppContext,
) {
    use crate::files::Update;
    let (tab, mut v) = workspace(cx);
    mock_screenshot(&mut v);
    v.update(|_, cx| assert!(!tab.read(cx).files.locked()));
    let (events, mut input) = connect_mock(&mut v, &tab, "paste.example");
    mock_screenshot(&mut v);
    assert!(input.is_empty(), "bracketed paste is off");
    assert!(
        events
            .try_send(Event::Data(b"\x1b[?2004h".to_vec()))
            .is_ok()
    );
    v.run_until_parked();
    mock_screenshot(&mut v);
    assert!(
        matches!(input.try_recv(),Ok(Input::Files(job)) if matches!(&job.op,Operation::PasteImage(data) if data==&[1,2,3]))
    );
    mock_screenshot(&mut v);
    v.simulate_keystrokes("enter");
    assert!(input.is_empty(), "one image at a time; no premature submit");
    v.simulate_keystrokes("cmd-t");
    let other = v.update(|w, cx| active_tab(w, cx));
    assert_ne!(other, tab);
    let path = "/home/guest/.tidetty-clip-123.png";
    assert!(
        events
            .try_send(Event::Files(Update::ImageReady(path.into())))
            .is_ok()
    );
    v.run_until_parked();
    assert!(
        matches!(input.try_recv(),Ok(Input::Data(b)) if b==format!("\x1b[200~{path}\x1b[201~").as_bytes())
    );
    assert!(input.is_empty());
    v.update(|_, cx| {
        assert!(!tab.read(cx).files.locked());
        assert!(!other.read(cx).files.locked());
        assert!(!tab.read(cx).files.open);
    });
}

#[gpui::test]
fn cancelled_image_paste_and_sftp_errors_leave_terminal_usable(cx: &mut TestAppContext) {
    use crate::files::Update;
    let (tab, mut v) = workspace(cx);
    let (events, mut input) = connect_mock(&mut v, &tab, "paste.example");
    assert!(
        events
            .try_send(Event::Data(b"\x1b[?2004h".to_vec()))
            .is_ok()
    );
    v.run_until_parked();
    mock_screenshot(&mut v);
    let Ok(Input::Files(job)) = input.try_recv() else {
        panic!("upload expected")
    };
    v.simulate_keystrokes("escape");
    assert!(job.cancelled.load(std::sync::atomic::Ordering::Relaxed));
    assert!(
        events
            .try_send(Event::Files(Update::ImageReady("/work/ignored.png".into())))
            .is_ok()
    );
    v.run_until_parked();
    assert!(input.is_empty(), "late completion after cancellation");
    mock_screenshot(&mut v);
    assert!(matches!(input.try_recv(), Ok(Input::Files(_))));
    assert!(
        events
            .try_send(Event::Files(Update::Failed("SFTP 未启用".into())))
            .is_ok()
    );
    v.run_until_parked();
    v.update(|_, cx| {
        assert!(tab.read(cx).live);
        assert_eq!(tab.read(cx).notice, "SFTP 未启用");
        cx.write_to_clipboard(ClipboardItem::new_string("文本".into()))
    });
    v.simulate_keystrokes("cmd-v");
    assert!(
        matches!(input.try_recv(),Ok(Input::Data(b)) if b=="\x1b[200~文本\x1b[201~".as_bytes())
    );
    v.simulate_keystrokes("ctrl-v");
    assert!(matches!(input.try_recv(),Ok(Input::Data(b)) if b==[22]));
}

#[gpui::test]
fn dragging_to_downloads_uses_the_mac_folder_without_opening_finder(cx: &mut TestAppContext) {
    use crate::files::{Entry, Kind, Update};
    cx.update(|cx| cx.set_global(Finder::default()));
    let (tab, mut v) = workspace(cx);
    let (events, mut input) = connect_mock(&mut v, &tab, "local.example");
    click(&mut v, 997., 27.);
    assert!(matches!(input.try_recv(), Ok(Input::Files(_))));
    while let Ok(msg) = input.try_recv() {
        assert!(matches!(msg, Input::Resize(..)));
    }
    assert!(
        events
            .try_send(Event::Files(Update::Directory {
                path: "/work".into(),
                entries: vec![
                    Entry {
                        name: "结果.tsv".into(),
                        kind: Kind::File,
                        size: Some(6)
                    },
                    Entry {
                        name: "目录".into(),
                        kind: Kind::Directory,
                        size: None
                    },
                ]
            }))
            .is_ok()
    );
    v.run_until_parked();
    for (y, name, dir) in [(212., "结果.tsv", false), (244., "目录", true)] {
        v.simulate_mouse_down(
            point(px(850.), px(y)),
            MouseButton::Left,
            Default::default(),
        );
        let target = point(px(895.), px(660.));
        v.simulate_mouse_move(target, MouseButton::Left, Default::default());
        v.run_until_parked();
        assert!(input.is_empty());
        v.simulate_mouse_up(target, MouseButton::Left, Default::default());
        v.run_until_parked();
        let Ok(Input::Files(job)) = input.try_recv() else {
            panic!("download expected")
        };
        let (local, remote) = match job.op {
            Operation::Download { local, remote } if !dir => (local, remote),
            Operation::DownloadFolder { local, remote } if dir => (local, remote),
            _ => panic!("incorrect download kind"),
        };
        assert_eq!(
            local,
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
                .join("Downloads")
                .join(name)
        );
        assert_eq!(remote, format!("/work/{name}"));
        assert!(events.try_send(Event::Files(Update::Finished(6))).is_ok());
        v.run_until_parked();
    }
    v.update(|_, cx| assert!(cx.global::<Finder>().0.borrow().is_empty()));
    assert!(!cx.did_prompt_for_paths() && !cx.did_prompt_for_new_path());
}

#[gpui::test]
fn horizontal_drag_reaches_finder_while_the_pointer_is_still_inside_a_large_window(
    cx: &mut TestAppContext,
) {
    use crate::files::{Entry, Kind, Update};
    cx.update(|cx| cx.set_global(Finder::default()));
    let (tab, mut v) = workspace(cx);
    let (events, mut input) = connect_mock(&mut v, &tab, "drag.example");
    click(&mut v, 997., 27.);
    assert!(matches!(input.try_recv(), Ok(Input::Files(_))));
    while let Ok(msg) = input.try_recv() {
        assert!(matches!(msg, Input::Resize(..)));
    }
    assert!(
        events
            .try_send(Event::Files(Update::Directory {
                path: "/work".into(),
                entries: vec![Entry {
                    name: "icon.svg".into(),
                    kind: Kind::File,
                    size: Some(42)
                }]
            }))
            .is_ok()
    );
    v.run_until_parked();
    // Use short motions like a trackpad as well as a single large move.
    // All points, including the final one, are inside this GPUI window.
    for route in [
        vec![(895., 211.), (873., 214.), (816., 215.), (592., 218.)],
        vec![(901., 204.), (902., 180.)],
        vec![(611., 221.)],
    ] {
        v.simulate_mouse_down(
            point(px(902.), px(211.)),
            MouseButton::Left,
            Default::default(),
        );
        v.run_until_parked();
        for &(x, y) in &route {
            v.simulate_mouse_move(point(px(x), px(y)), MouseButton::Left, Default::default());
            v.run_until_parked();
        }
        let offer = v.update(|_, cx| {
            assert!(!cx.has_active_drag());
            let mut offers = cx.global::<Finder>().0.borrow_mut();
            assert_eq!(offers.len(), 1, "exactly one native drag per gesture");
            let (name, is_dir, offer) = offers.pop().unwrap();
            assert_eq!(name, "icon.svg");
            assert!(!is_dir);
            offer
        });
        let &(x, y) = route.last().unwrap();
        v.simulate_mouse_up(point(px(x), px(y)), MouseButton::Left, Default::default());
        drop(offer);
        v.run_until_parked();
        v.update(|_, cx| {
            let files = &tab.read(cx).files;
            assert!(!files.locked());
            assert!(files.message.contains("未下载"));
        });
        assert!(!cx.did_prompt_for_new_path());
        assert!(
            input.is_empty(),
            "a cancelled drag must never fetch any bytes"
        );
    }
}

fn terminal_point(l: Layout, col: f32, row: usize) -> gpui::Point<gpui::Pixels> {
    point(px(l.ox + col * l.cw), px(l.oy + (row as f32 + 0.5) * l.lh))
}

fn terminal_click(
    v: &mut VisualTestContext,
    position: gpui::Point<gpui::Pixels>,
    button: MouseButton,
    count: usize,
) {
    v.simulate_event(gpui::MouseDownEvent {
        button,
        position,
        click_count: count,
        modifiers: Default::default(),
        first_mouse: false,
    });
    v.simulate_mouse_up(position, button, Default::default());
    v.run_until_parked();
}

fn test_clipboard(v: &mut VisualTestContext) -> Option<String> {
    v.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
}

#[gpui::test]
fn terminal_selection_path_and_right_click_send_text_once(cx: &mut TestAppContext) {
    let (tab, mut v) = workspace(cx);
    let (events, mut input) = connect_mock(&mut v, &tab, "select.example");
    let path = "/work/team/sample-A_2.0/tmp";
    assert!(
        events
            .try_send(Event::Data(format!("$ pwd\r\n{path}\r\n$ ").into_bytes()))
            .is_ok()
    );
    v.run_until_parked();
    let l = v.update(|w, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string("original".into()));
        let t = tab.read(cx);
        t.layout(w, t.now())
    });
    let pos = terminal_point(l, 8.3, 1);
    terminal_click(&mut v, pos, MouseButton::Left, 1);
    assert_eq!(test_clipboard(&mut v).as_deref(), Some("original"));
    terminal_click(&mut v, pos, MouseButton::Left, 2);
    assert_eq!(test_clipboard(&mut v).as_deref(), Some(path));
    assert!(input.is_empty());
    v.simulate_keystrokes("cmd-shift-c");
    assert!(test_clipboard(&mut v).unwrap().contains("$ pwd\n"));
    v.simulate_keystrokes("cmd-c");
    assert_eq!(test_clipboard(&mut v).as_deref(), Some(path));
    terminal_click(&mut v, pos, MouseButton::Right, 1);
    assert!(matches!(input.try_recv(),Ok(Input::Data(bytes)) if bytes==path.as_bytes()));
    assert!(input.is_empty());
    v.update(|_, cx| assert!(tab.read(cx).notice.is_empty()));
    terminal_click(&mut v, terminal_point(l, 2.2, 0), MouseButton::Left, 3);
    assert_eq!(test_clipboard(&mut v).as_deref(), Some("$ pwd"));
    v.simulate_keystrokes("ctrl-c");
    assert!(matches!(input.try_recv(),Ok(Input::Data(bytes)) if bytes==[3]));
    assert!(input.is_empty());
}

#[gpui::test]
fn terminal_selection_drag_reverse_multiline_and_paste_protections(cx: &mut TestAppContext) {
    let (tab, mut v) = workspace(cx);
    let (events, mut input) = connect_mock(&mut v, &tab, "drag-select.example");
    assert!(
        events
            .try_send(Event::Data(
                "\x1b[?2004habcDEF\r\n中文GHI".as_bytes().to_vec()
            ))
            .is_ok()
    );
    v.run_until_parked();
    let l = v.update(|w, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
        let t = tab.read(cx);
        t.layout(w, t.now())
    });
    let start = terminal_point(l, 4.1, 1);
    let end = terminal_point(l, 3.1, 0);
    v.simulate_mouse_down(start, MouseButton::Left, Default::default());
    v.simulate_mouse_move(end, MouseButton::Left, Default::default());
    v.run_until_parked();
    assert_eq!(test_clipboard(&mut v).as_deref(), Some("before"));
    v.update(|_, cx| {
        assert_eq!(
            tab.read(cx)
                .pipe
                .as_ref()
                .unwrap()
                .terminal
                .selected_text()
                .as_deref(),
            Some("DEF\n中文")
        )
    });
    v.simulate_mouse_up(end, MouseButton::Left, Default::default());
    assert_eq!(test_clipboard(&mut v).as_deref(), Some("DEF\n中文"));
    terminal_click(&mut v, end, MouseButton::Right, 1);
    assert!(input.is_empty(), "no multilines");
    v.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("x\x1b[1m".into())));
    terminal_click(&mut v, end, MouseButton::Right, 1);
    assert!(input.is_empty(), "no escape sequences");
    v.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("test text".into())));
    terminal_click(&mut v, end, MouseButton::Right, 1);
    assert!(
        matches!(input.try_recv(),Ok(Input::Data(bytes)) if bytes==b"\x1b[200~test text\x1b[201~")
    );
    v.update(|_, cx| {
        cx.write_to_clipboard(ClipboardItem::new_image(&gpui::Image {
            format: gpui::ImageFormat::Png,
            bytes: vec![1, 2, 3],
            id: 111,
        }))
    });
    terminal_click(&mut v, end, MouseButton::Right, 1);
    assert!(
        input.is_empty(),
        "a secondary click cannot upload a screenshot"
    );
    v.simulate_mouse_down(end, MouseButton::Left, Default::default());
    v.simulate_mouse_up(
        point(px(115.), end.y),
        MouseButton::Left,
        Default::default(),
    );
    assert_eq!(test_clipboard(&mut v).as_deref(), Some("abc"));
    v.update(|_, cx| assert!(tab.read(cx).selecting.is_none()));
}

#[gpui::test]
fn terminal_selection_settings_disable_independently_and_modal_blocks_paste(
    cx: &mut TestAppContext,
) {
    let (tab, mut v) = workspace(cx);
    let (events, mut input) = connect_mock(&mut v, &tab, "copy.example");
    assert!(
        events
            .try_send(Event::Data(b"/data/model.bin".to_vec()))
            .is_ok()
    );
    v.run_until_parked();
    let pos = v.update(|w, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string("keep".into()));
        let t = tab.read(cx);
        terminal_point(t.layout(w, t.now()), 3.1, 0)
    });
    v.simulate_keystrokes("cmd-,");
    terminal_click(&mut v, pos, MouseButton::Right, 1);
    assert!(input.is_empty());
    click(&mut v, 852., 438.);
    v.simulate_keystrokes("escape");
    terminal_click(&mut v, pos, MouseButton::Left, 2);
    assert_eq!(test_clipboard(&mut v).as_deref(), Some("keep"));
    v.simulate_keystrokes("cmd-c");
    assert_eq!(test_clipboard(&mut v).as_deref(), Some("/data/model.bin"));
    terminal_click(&mut v, pos, MouseButton::Right, 1);
    assert!(matches!(input.try_recv(),Ok(Input::Data(bytes)) if bytes==b"/data/model.bin"));
    v.simulate_keystrokes("cmd-,");
    click(&mut v, 852., 438.);
    click(&mut v, 852., 495.);
    v.simulate_keystrokes("escape");
    v.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("reset".into())));
    terminal_click(&mut v, pos, MouseButton::Left, 2);
    assert_eq!(test_clipboard(&mut v).as_deref(), Some("/data/model.bin"));
    terminal_click(&mut v, pos, MouseButton::Right, 1);
    assert!(input.is_empty());
    v.simulate_keystrokes("cmd-v");
    assert!(matches!(input.try_recv(),Ok(Input::Data(bytes)) if bytes==b"/data/model.bin"));
}

#[gpui::test]
fn terminal_selection_demo_copies_without_a_connection(cx: &mut TestAppContext) {
    let (tab, mut v) = workspace(cx);
    v.simulate_keystrokes("ctrl-l l s enter");
    let pos = v.update(|w, cx| {
        let t = tab.read(cx);
        terminal_point(t.layout(w, t.now()), 2.3, 1)
    });
    terminal_click(&mut v, pos, MouseButton::Left, 2);
    assert_eq!(test_clipboard(&mut v).as_deref(), Some("demo-app/"));
    terminal_click(&mut v, pos, MouseButton::Right, 1);
    v.update(|_, cx| {
        let t = tab.read(cx);
        assert!(!t.demo_selection.has_selection());
        assert_eq!(t.demo.input, "demo-app/");
    });
}

#[gpui::test]
fn terminal_selection_is_local_to_each_tab_and_excludes_file_panel(cx: &mut TestAppContext) {
    let (first, mut v) = workspace(cx);
    let (a, mut input_a) = connect_mock(&mut v, &first, "alpha.test");
    assert!(a.try_send(Event::Data(b"first.txt".to_vec())).is_ok());
    v.run_until_parked();
    let pos = v.update(|w, cx| {
        let t = first.read(cx);
        terminal_point(t.layout(w, t.now()), 2.3, 0)
    });
    terminal_click(&mut v, pos, MouseButton::Left, 2);
    assert_eq!(test_clipboard(&mut v).as_deref(), Some("first.txt"));
    v.simulate_keystrokes("cmd-t");
    let second = v.update(|w, cx| active_tab(w, cx));
    let (b, mut input_b) = connect_mock(&mut v, &second, "beta.test");
    assert!(b.try_send(Event::Data(b"second.txt".to_vec())).is_ok());
    v.run_until_parked();
    terminal_click(&mut v, pos, MouseButton::Left, 2);
    assert_eq!(test_clipboard(&mut v).as_deref(), Some("second.txt"));
    v.simulate_keystrokes("cmd-1 cmd-c");
    assert_eq!(test_clipboard(&mut v).as_deref(), Some("first.txt"));
    v.simulate_keystrokes("cmd-2 cmd-c");
    assert_eq!(test_clipboard(&mut v).as_deref(), Some("second.txt"));
    terminal_click(&mut v, pos, MouseButton::Right, 1);
    assert!(matches!(input_b.try_recv(), Ok(Input::Data(bytes)) if bytes==b"second.txt"));
    assert!(input_a.is_empty() && input_b.is_empty());
    v.simulate_keystrokes("cmd-1 cmd-shift-f");
    v.run_until_parked();
    let file_pos = v.update(|w, cx| {
        let t = first.read(cx);
        assert!(t.files.open);
        let r = t.layout(w, t.now()).files_bounds();
        point(px(r.x + 50.), px(r.y + 100.))
    });
    while let Ok(msg) = input_a.try_recv() {
        assert!(!matches!(msg, Input::Data(_)));
    }
    terminal_click(&mut v, file_pos, MouseButton::Right, 1);
    assert!(input_a.is_empty() && input_b.is_empty());
    terminal_click(&mut v, pos, MouseButton::Right, 1);
    assert!(matches!(input_a.try_recv(), Ok(Input::Data(bytes)) if bytes==b"second.txt"));
    assert!(input_a.is_empty() && input_b.is_empty());
}

fn assert_list_job(input: &mut mpsc::Receiver<Input>, path: &str) {
    loop {
        match input.try_recv() {
            Ok(Input::Resize(..)) => continue,
            Ok(Input::Files(job)) => {
                assert!(matches!(job.op,Operation::List(ref p) if p==path));
                return;
            }
            _ => panic!("expected directory request"),
        }
    }
}

fn reply_directory(
    v: &mut VisualTestContext,
    events: &mpsc::Sender<Event>,
    path: &str,
    dirs: &[&str],
) {
    use crate::files::{Entry, Kind, Update};
    assert!(
        events
            .try_send(Event::Files(Update::Directory {
                path: path.into(),
                entries: dirs
                    .iter()
                    .map(|name| Entry {
                        name: (*name).into(),
                        kind: Kind::Directory,
                        size: None
                    })
                    .collect(),
            }))
            .is_ok()
    );
    v.run_until_parked();
}

#[gpui::test]
fn directory_navigation_returns_locally_but_refresh_and_reopen_contact_server(
    cx: &mut TestAppContext,
) {
    let (tab, mut v) = workspace(cx);
    let (events, mut input) = connect_mock(&mut v, &tab, "browse.example");
    v.simulate_keystrokes("cmd-shift-f");
    assert_list_job(&mut input, ".");
    reply_directory(&mut v, &events, "/work", &["project"]);
    click(&mut v, 840., 210.);
    assert_list_job(&mut input, "/work/project");
    reply_directory(&mut v, &events, "/work/project", &["folder"]);
    let check = |v: &mut VisualTestContext, expected: &str| {
        v.update(|_, cx| {
            let f = &tab.read(cx).files;
            assert_eq!(f.path, expected);
            assert!(!f.locked());
        })
    };
    click(&mut v, 806., 168.);
    check(&mut v, "/work");
    click(&mut v, 840., 210.);
    check(&mut v, "/work/project");
    click(&mut v, 840., 168.);
    check(&mut v, "/work");
    click(&mut v, 906., 128.);
    v.simulate_input("/project");
    v.simulate_keystrokes("enter");
    check(&mut v, "/work/project");
    assert!(
        input.is_empty(),
        "cached Up, Enter, Home and path jumps send no SSH input"
    );
    click(&mut v, 875., 168.);
    assert_list_job(&mut input, "/work/project");
    reply_directory(&mut v, &events, "/work/project", &["updated"]);
    v.update(|_, cx| assert_eq!(tab.read(cx).files.entries[0].name, "updated"));
    click(&mut v, 806., 168.);
    assert_list_job(&mut input, "/work");
    reply_directory(&mut v, &events, "/work", &["project"]);
    v.simulate_keystrokes("cmd-shift-f cmd-shift-f");
    assert_list_job(&mut input, "/work");
    reply_directory(&mut v, &events, "/work", &["project"]);
    click(&mut v, 840., 210.);
    assert_list_job(&mut input, "/work/project");
}

#[gpui::test]
fn directory_navigation_coalesces_fast_climbs_and_cancel_discards_queued_jump(
    cx: &mut TestAppContext,
) {
    let (tab, mut v) = workspace(cx);
    let (events, mut input) = connect_mock(&mut v, &tab, "browse.example");
    v.simulate_keystrokes("cmd-shift-f");
    assert_list_job(&mut input, ".");
    reply_directory(&mut v, &events, "/work/a/b/c", &[]);
    click(&mut v, 806., 168.);
    assert_list_job(&mut input, "/work/a/b");
    click(&mut v, 806., 168.);
    click(&mut v, 806., 168.);
    assert!(input.is_empty());
    reply_directory(&mut v, &events, "/work/a/b", &[]);
    assert_list_job(&mut input, "/work");
    reply_directory(&mut v, &events, "/work", &["a"]);
    v.update(|_, cx| assert_eq!(tab.read(cx).files.path, "/work"));
    click(&mut v, 806., 168.);
    assert_list_job(&mut input, "/");
    click(&mut v, 840., 168.);
    click(&mut v, 1093., 653.);
    reply_directory(&mut v, &events, "/", &[]);
    assert!(input.is_empty());
    v.update(|_, cx| {
        let f = &tab.read(cx).files;
        assert!(!f.locked());
        assert_eq!(f.path, "/work");
    });
}

fn assert_reveal_job(input: &mut mpsc::Receiver<Input>, path: &str) {
    let mut requests = 0;
    while let Ok(event) = input.try_recv() {
        match event {
            Input::Resize(..) => {}
            Input::Files(job) => {
                assert!(matches!(&job.op, Operation::Reveal(p) if p == path));
                requests += 1;
            }
            _ => panic!("a path link must never send terminal input"),
        }
    }
    assert_eq!(requests, 1, "jump directly, without first opening home");
}

#[gpui::test]
fn terminal_path_hover_is_local_and_command_click_reveals_once(cx: &mut TestAppContext) {
    let (tab, mut v) = workspace(cx);
    let (events, mut input) = connect_mock(&mut v, &tab, "paths.example");
    let path = "/work/team/project-A_2.0/tmp";
    let output = format!("$ pwd\r\n{path}\r\n~/数据\r\n$ ");
    assert!(events.try_send(Event::Data(output.into_bytes())).is_ok());
    v.run_until_parked();
    let l = v.update(|w, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string("untouched".into()));
        let t = tab.read(cx);
        t.layout(w, t.now())
    });
    let pos = terminal_point(l, 9.5, 1);
    v.simulate_mouse_move(pos, None, Default::default());
    v.update(|_, cx| {
        let t = tab.read(cx);
        assert_eq!(
            t.path_link.hovered.as_ref().map(|hit| hit.path.as_str()),
            Some(path),
        );
        assert!(!t.files.open);
        let mut scene = Scene::default();
        t.content(&mut scene, l);
        let fg = crate::palette::color(l.settings.theme, crate::demo::FG);
        let lines: Vec<_> = scene
            .nodes
            .iter()
            .filter(|n| matches!(n.shape, Shape::Block { color, .. } if color == fg) && n.r.h == 1.)
            .map(|n| (n.r.x, n.r.y, n.r.w))
            .collect();
        assert_eq!(
            lines,
            [(l.ox, l.oy + 2. * l.lh - 2., path.len() as f32 * l.cw)]
        );
    });
    v.simulate_mouse_move(terminal_point(l, 2.5, 0), None, Default::default());
    v.update(|_, cx| assert!(tab.read(cx).path_link.hovered.is_none()));
    v.simulate_mouse_move(pos, None, Default::default());
    v.simulate_mouse_move(point(px(95.), px(170.)), None, Default::default());
    v.update(|_, cx| assert!(tab.read(cx).path_link.hovered.is_none()));
    assert!(input.is_empty(), "hovering never probes the server");

    let cmd = gpui::Modifiers::command();
    v.simulate_mouse_move(pos, None, Default::default());
    v.simulate_mouse_down(pos, MouseButton::Left, cmd);
    assert!(input.is_empty());
    v.simulate_mouse_up(pos, MouseButton::Left, cmd);
    assert_reveal_job(&mut input, path);
    reply_directory(&mut v, &events, path, &[]);
    let home = v.update(|w, cx| {
        let t = tab.read(cx);
        assert!(t.files.open);
        assert_eq!(t.files.path, path);
        terminal_point(t.layout(w, t.now()), 2.3, 2)
    });
    v.simulate_click(home, cmd);
    assert_reveal_job(&mut input, "./数据");
    assert_eq!(test_clipboard(&mut v).as_deref(), Some("untouched"));
}

#[gpui::test]
fn terminal_path_queues_during_listing_but_leaves_transfers_alone(cx: &mut TestAppContext) {
    use crate::files::Update;
    let (tab, mut v) = workspace(cx);
    let (events, mut input) = connect_mock(&mut v, &tab, "paths.example");
    assert!(
        events
            .try_send(Event::Data(
                b"/work/one\r\n/work/two\r\n/work/three".to_vec()
            ))
            .is_ok()
    );
    v.run_until_parked();
    let jump = |v: &mut VisualTestContext, row| {
        let pos = v.update(|w, cx| {
            let t = tab.read(cx);
            terminal_point(t.layout(w, t.now()), 3.5, row)
        });
        v.simulate_click(pos, gpui::Modifiers::command());
    };
    jump(&mut v, 0);
    assert_reveal_job(&mut input, "/work/one");
    jump(&mut v, 1);
    assert!(input.is_empty());
    reply_directory(&mut v, &events, "/work/one", &[]);
    assert_reveal_job(&mut input, "/work/two");
    reply_directory(&mut v, &events, "/work/two", &["reports"]);

    click(&mut v, 1105., 212.);
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec!["/tmp/test".into()]));
    v.run_until_parked();
    let Ok(Input::Files(job)) = input.try_recv() else {
        panic!("expected a folder download");
    };
    assert!(
        matches!(job.op, Operation::DownloadFolder { remote, .. } if remote == "/work/two/reports")
    );
    jump(&mut v, 2);
    assert!(!job.cancelled.load(std::sync::atomic::Ordering::Relaxed));
    v.update(|_, cx| assert!(tab.read(cx).files.locked()));
    assert!(events.try_send(Event::Files(Update::Finished(12))).is_ok());
    v.run_until_parked();
    assert!(input.is_empty());
    v.update(|_, cx| {
        let f = &tab.read(cx).files;
        assert_eq!(f.path, "/work/two");
        assert!(!f.locked());
    });
}

#[gpui::test]
fn terminal_path_plain_click_drags_and_tab_switches_do_not_navigate(cx: &mut TestAppContext) {
    let (tab, mut v) = workspace(cx);
    let (events, input) = connect_mock(&mut v, &tab, "paths.example");
    assert!(
        events
            .try_send(Event::Data(b"/work/one\r\n/work/two".to_vec()))
            .is_ok()
    );
    v.run_until_parked();
    let l = v.update(|w, cx| {
        let t = tab.read(cx);
        t.layout(w, t.now())
    });
    let pos = terminal_point(l, 2.4, 0);
    let other = terminal_point(l, 2.4, 1);
    v.simulate_mouse_move(pos, None, Default::default());
    terminal_click(&mut v, pos, MouseButton::Left, 1);
    terminal_click(&mut v, pos, MouseButton::Left, 2);
    assert_eq!(test_clipboard(&mut v).as_deref(), Some("/work/one"));
    let cmd = gpui::Modifiers::command();
    v.simulate_mouse_down(pos, MouseButton::Left, cmd);
    v.simulate_mouse_up(pos, MouseButton::Left, Default::default());
    v.simulate_mouse_down(pos, MouseButton::Left, cmd);
    v.simulate_mouse_move(other, MouseButton::Left, cmd);
    v.simulate_mouse_up(other, MouseButton::Left, cmd);
    // A redraw can replace the destination while the button is still held.
    v.simulate_mouse_down(pos, MouseButton::Left, cmd);
    assert!(
        events
            .try_send(Event::Data(b"\x1b[H/work/new".to_vec()))
            .is_ok()
    );
    v.run_until_parked();
    v.simulate_mouse_up(pos, MouseButton::Left, cmd);
    v.simulate_mouse_down(pos, MouseButton::Left, cmd);
    v.simulate_keystrokes("cmd-t cmd-1");
    v.simulate_mouse_up(pos, MouseButton::Left, cmd);
    v.update(|w, cx| {
        assert_eq!(active_tab(w, cx), tab);
        assert!(!tab.read(cx).files.open);
    });
    assert!(input.is_empty());
}

#[gpui::test]
fn terminal_path_offline_demo_does_not_open_a_host(cx: &mut TestAppContext) {
    let (tab, mut v) = workspace(cx);
    v.simulate_keystrokes("ctrl-l p w d enter");
    let pos = v.update(|w, cx| {
        let t = tab.read(cx);
        terminal_point(t.layout(w, t.now()), 2.3, 1)
    });
    v.simulate_mouse_move(pos, None, Default::default());
    v.simulate_click(pos, gpui::Modifiers::command());
    v.update(|_, cx| {
        let t = tab.read(cx);
        assert!(t.path_link.hovered.is_none() && !t.files.open && t.panel.is_none());
        assert!(cx.global::<Dials>().0.borrow().is_empty());
    });
}

#[gpui::test]
fn home_to_forwarding_connects_once_and_never_starts_automatically(cx: &mut TestAppContext) {
    let (view, mut v) = workspace(cx);
    v.update(|_, cx| {
        let t = view.read(cx);
        assert_eq!(t.info().title, "主页");
        assert!(t.demo.art && t.panel.is_none() && t.pipe.is_none());
        let p = Profile::parse("forward.example", "22", "guest", "").unwrap();
        let db = t.store.as_ref().unwrap();
        db.save_host(None, "dev", &p).unwrap();
        let spec =
            protocol::ForwardSpec::parse(protocol::ForwardKind::Local, "8001", "localhost", "8501")
                .unwrap();
        db.save_forward(&p, None, &spec).unwrap();
    });
    click(&mut v, 80., 208.);
    v.update(|_, cx| assert_eq!(view.read(cx).panel, Some(Panel::Forwards)));
    click(&mut v, 816., 453.);
    v.update(|_, cx| assert_eq!(view.read(cx).panel, Some(Panel::Hosts)));
    click(&mut v, 800., 240.);
    let mut peer = attempt(&mut v);
    peer.events.try_send(Event::Connected).unwrap();
    v.run_until_parked();
    v.update(|w, cx| {
        let t = view.read(cx);
        assert!(t.live && t.fields[7].focus_handle(cx).is_focused(w));
        assert_eq!(t.panel, Some(Panel::Forwards));
        assert_eq!(t.forwards.rows.len(), 1);
        assert_eq!(t.forwards.count(), 0);
    });
    assert!(peer.input.is_empty());
    click(&mut v, 829., 392.);
    let Ok(Input::Forward(id, spec)) = peer.input.try_recv() else {
        panic!("listener not requested")
    };
    assert_eq!(spec.port, 8001);
    peer.events.try_send(Event::Forwarded(id)).unwrap();
    v.run_until_parked();
    v.simulate_keystrokes("escape");
    v.update(|_, cx| assert_eq!(view.read(cx).forwards.count(), 1));
    v.simulate_keystrokes("cmd-shift-p");
    click(&mut v, 829., 392.);
    assert!(matches!(peer.input.try_recv(),Ok(Input::StopForward(n)) if n==id));
    peer.events
        .try_send(Event::ForwardStopped(id, None))
        .unwrap();
    v.run_until_parked();
    v.update(|_, cx| assert_eq!(view.read(cx).forwards.count(), 0));
    click(&mut v, 742., 392.);
    v.update(|_, cx| assert!(view.read(cx).forwards.rows.is_empty()));
    assert!(peer.input.is_empty());
}

#[gpui::test]
fn forwarding_editor_tracks_errors_and_isolates_background_tabs(cx: &mut TestAppContext) {
    let (first, mut v) = workspace(cx);
    let (events, mut input) = connect_mock(&mut v, &first, "forward.test");
    v.simulate_keystrokes("cmd-shift-p");
    click(&mut v, 820., 259.);
    v.update(|_, cx| assert!(!first.read(cx).forwards.error.is_empty()));
    assert!(input.is_empty());
    v.simulate_input("8901");
    v.simulate_keystrokes("tab tab");
    v.simulate_input("8888");
    click(&mut v, 820., 259.);
    let Ok(Input::Forward(id, spec)) = input.try_recv() else {
        panic!("missing request")
    };
    assert_eq!(
        (spec.port, spec.host.as_str(), spec.target),
        (8901, "127.0.0.1", 8888)
    );
    events
        .try_send(Event::ForwardStopped(id, Some("监听端口已被占用".into())))
        .unwrap();
    v.run_until_parked();
    v.update(|_, cx| assert!(first.read(cx).forwards.error.contains("占用")));
    click(&mut v, 695., 392.);
    click(&mut v, 649., 189.);
    click(&mut v, 820., 259.);
    let Ok(Input::Forward(next, spec)) = input.try_recv() else {
        panic!("missing proxy")
    };
    assert_ne!(id, next);
    assert_eq!(spec.kind, protocol::ForwardKind::Dynamic);
    assert_eq!((spec.port, spec.host.as_str(), spec.target), (8901, "", 0));
    events.try_send(Event::Forwarded(next)).unwrap();
    events.try_send(Event::ForwardStopped(id, None)).unwrap();
    v.run_until_parked();
    v.simulate_keystrokes("cmd-t");
    let second = v.update(|w, cx| active_tab(w, cx));
    let (_other, other_input) = connect_mock(&mut v, &second, "forward.test");
    v.simulate_keystrokes("cmd-shift-p");
    v.update(|_, cx| {
        assert_eq!(first.read(cx).forwards.count(), 1);
        assert_eq!(second.read(cx).forwards.rows.len(), 1);
        assert_eq!(second.read(cx).forwards.count(), 0);
    });
    assert!(other_input.is_empty());
    events
        .try_send(Event::Disconnected("closed".into()))
        .unwrap();
    v.run_until_parked();
    v.update(|_, cx| {
        assert_eq!(first.read(cx).forwards.count(), 0);
        assert!(second.read(cx).live);
    });
}

#[gpui::test]
fn background_codex_changes_only_its_own_tab_and_stops_on_approval(cx: &mut TestAppContext) {
    let (a, mut v) = workspace(cx);
    let (events, inputs) = connect_mock(&mut v, &a, "first.example");
    v.simulate_keystrokes("cmd-t");
    let b = v.update(|w, cx| active_tab(w, cx));
    let (_b_tx, b_input) = connect_mock(&mut v, &b, "second.example");
    for (state, busy, motion) in [
        ("working:app=codex", true, false),
        ("blocked:app=codex:kind=permission", false, false),
        ("working:app=codex", true, true),
        ("blocked:app=codex:kind=permission", false, true),
        ("working:app=codex", true, true),
        ("done:app=codex", false, true),
    ] {
        v.update(|_, cx| b.update(cx, |t, _| t.prefs.settings.motion = motion));
        events
            .try_send(Event::Data(
                format!("\x1b]7501;state={state}\x07").into_bytes(),
            ))
            .unwrap();
        v.run_until_parked();
        v.update(|w, cx| {
            assert!(active_tab(w, cx) == b);
            let t = b.read(cx);
            assert_eq!(t.header[0].busy, busy);
            assert!(!t.header[1].busy);
            assert_eq!(t.glow.contains(t.header[0].id), motion && busy);
        });
    }
    assert!(inputs.is_empty() && b_input.is_empty());
}

#[gpui::test]
fn only_a_double_click_on_the_empty_tab_strip_zooms_the_window(cx: &mut TestAppContext) {
    use title_bar::WindowAction::Zoom;
    let (tab, mut v) = workspace(cx);
    let bar = v.update(|_, cx| tab.read(cx).title_bar.clone());
    let blank = point(px(700.), px(28.));
    let left = MouseButton::Left;

    v.simulate_mouse_down(blank, left, Default::default());
    assert!(bar.actions.borrow().is_empty());
    // A small amount of trackpad jitter and a redraw still count as a click.
    v.update(|_, cx| tab.update(cx, |_, cx| cx.notify()));
    v.run_until_parked();
    let nearby = blank + point(px(1.), px(1.));
    v.simulate_mouse_move(nearby, left, Default::default());
    v.simulate_mouse_up(nearby, left, Default::default());
    assert!(bar.actions.borrow().is_empty());
    terminal_click(&mut v, blank, left, 2);
    assert_eq!(bar.actions.take(), [Zoom]);
    terminal_click(&mut v, blank, left, 3);
    terminal_click(&mut v, blank, left, 0);
    click(&mut v, 700., 28.);
    click(&mut v, 700., 28.);
    terminal_click(&mut v, blank, MouseButton::Right, 2);
    assert!(bar.actions.borrow().is_empty());
    for (x, y) in [
        (180., 28.),  // native title area, outside the rounded strip
        (700., 4.),   // resize margin
        (700., 180.), // terminal
        (332., 28.),  // active tab
        (1000., 28.), // SFTP
        (1060., 28.), // copy
        (1105., 28.), // reset
    ] {
        terminal_click(&mut v, point(px(x), px(y)), left, 2);
        v.simulate_keystrokes("escape");
    }
    assert!(bar.actions.borrow().is_empty());
    v.simulate_keystrokes("cmd-k");
    terminal_click(&mut v, blank, left, 2);
    assert!(bar.actions.borrow().is_empty());
    v.simulate_keystrokes("escape cmd-b");
    click(&mut v, 700., 28.);
    assert!(bar.actions.borrow().is_empty());
    terminal_click(&mut v, blank, left, 2);
    assert_eq!(bar.actions.take(), [Zoom]);
}

#[gpui::test]
fn dragging_the_title_bar_never_zooms_on_release(cx: &mut TestAppContext) {
    use title_bar::WindowAction::{Move, Zoom};
    let (tab, mut v) = workspace(cx);
    let bar = v.update(|_, cx| tab.read(cx).title_bar.clone());
    let left = MouseButton::Left;
    let blank = point(px(700.), px(28.));
    for end in [
        point(px(704.), px(28.)),
        point(px(350.), px(28.)),
        point(px(700.), px(75.)),
    ] {
        click(&mut v, 700., 28.);
        v.simulate_event(gpui::MouseDownEvent {
            button: left,
            position: blank,
            click_count: 2,
            modifiers: Default::default(),
            first_mouse: false,
        });
        v.simulate_mouse_move(end, left, Default::default());
        v.simulate_mouse_move(blank, left, Default::default());
        v.simulate_mouse_up(blank, left, Default::default());
        assert_eq!(bar.actions.take(), [Move]);
    }
    v.simulate_mouse_down(blank, left, Default::default());
    v.simulate_mouse_up(point(px(708.), px(28.)), left, Default::default());
    v.simulate_mouse_down(point(px(332.), px(28.)), left, Default::default());
    v.simulate_mouse_move(blank, left, Default::default());
    v.simulate_mouse_up(blank, left, Default::default());
    assert!(bar.actions.borrow().is_empty());
    click(&mut v, 700., 28.);
    assert!(bar.actions.borrow().is_empty());
    terminal_click(&mut v, blank, left, 2);
    assert_eq!(bar.actions.take(), [Zoom]);
}

#[cfg(target_os = "macos")]
mod media_tests {
    use super::*;
    use crate::files::{Entry, Kind, Update};
    use crate::preview_render::tests::pdf;

    #[gpui::test]
    fn preview_path_pages_zoom_and_escape_keep_ssh_input_separate(cx: &mut TestAppContext) {
        let (tab, mut v) = workspace(cx);
        let (events, mut input) = connect_mock(&mut v, &tab, "plots.example");
        assert!(
            events
                .try_send(Event::Data(b"/work/figure.PDF\r\n$ ".to_vec()))
                .is_ok()
        );
        v.run_until_parked();
        let pos = v.update(|w, cx| {
            let t = tab.read(cx);
            terminal_point(t.layout(w, t.now()), 7., 0)
        });
        v.simulate_click(pos, gpui::Modifiers::command());
        let Ok(Input::Files(job)) = input.try_recv() else {
            panic!("no preview read")
        };
        assert!(matches!(job.op,Operation::Preview(ref p) if p=="/work/figure.PDF"));
        assert!(
            events
                .try_send(Event::Files(Update::PreviewReady(pdf())))
                .is_ok()
        );
        v.run_until_parked();
        v.update(|_, cx| {
            let t = tab.read(cx);
            assert!(!t.files.open && !t.files.locked());
            assert_eq!(t.media.displayed(), Some((1, 2, 100)));
        });
        v.simulate_keystrokes("right right - a");
        v.run_until_parked();
        v.update(|_, cx| assert_eq!(tab.read(cx).media.displayed(), Some((2, 2, 80))));
        v.simulate_keystrokes("left 0 cmd-t cmd-1");
        v.run_until_parked();
        v.update(|_, cx| assert_eq!(tab.read(cx).media.displayed(), Some((1, 2, 100))));
        v.simulate_keystrokes("escape");
        assert!(input.is_empty());
        v.update(|_, cx| assert!(!tab.read(cx).media.viewing()));
        v.simulate_keystrokes("a");
        assert!(matches!(input.try_recv(),Ok(Input::Data(d)) if d==b"a"));
    }

    #[gpui::test]
    fn preview_sftp_filename_cancel_and_late_response(cx: &mut TestAppContext) {
        let (tab, mut v) = workspace(cx);
        let (events, mut input) = connect_mock(&mut v, &tab, "figures.example");
        v.simulate_keystrokes("cmd-shift-f");
        assert_list_job(&mut input, ".");
        assert!(
            events
                .try_send(Event::Files(Update::Directory {
                    path: "/work".into(),
                    entries: vec![Entry {
                        name: "结果.png".into(),
                        kind: Kind::File,
                        size: Some(45)
                    }]
                }))
                .is_ok()
        );
        v.run_until_parked();
        while let Ok(msg) = input.try_recv() {
            assert!(matches!(msg, Input::Resize(..)));
        }
        click(&mut v, 840., 210.);
        let Ok(Input::Files(job)) = input.try_recv() else {
            panic!("no preview read")
        };
        assert!(matches!(job.op,Operation::Preview(ref p) if p=="/work/结果.png"));
        v.simulate_keystrokes("escape");
        assert!(job.cancelled.load(std::sync::atomic::Ordering::Relaxed));
        assert!(
            events
                .try_send(Event::Files(Update::PreviewReady(pdf())))
                .is_ok()
        );
        v.run_until_parked();
        v.update(|_, cx| {
            let t = tab.read(cx);
            assert!(t.files.open && !t.files.locked());
            assert!(!t.media.viewing());
            assert_eq!(t.panel, None);
        });
    }

    #[gpui::test]
    fn preview_inline_osc_is_local_and_opens_in_place(cx: &mut TestAppContext) {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let (tab, mut v) = workspace(cx);
        let (events, input) = connect_mock(&mut v, &tab, "paper.example");
        let escape = format!("\x1b]1337;File=inline=1:{}\x07", STANDARD.encode(pdf()));
        assert!(events.try_send(Event::Data(escape.into_bytes())).is_ok());
        v.run_until_parked();
        let pos = v.update(|w, cx| {
            let t = tab.read(cx);
            assert!(!t.media.viewing());
            terminal_point(t.layout(w, t.now()), 9., 2)
        });
        v.simulate_click(pos, Default::default());
        v.run_until_parked();
        v.update(|_, cx| assert_eq!(tab.read(cx).media.displayed(), Some((1, 2, 100))));
        click(&mut v, 1099., 82.);
        v.update(|_, cx| assert!(!tab.read(cx).media.viewing()));
        assert!(input.is_empty());
    }

    #[gpui::test]
    fn preview_open_path_replaces_default_and_respects_remote_cwd(cx: &mut TestAppContext) {
        let (tab, mut v) = workspace(cx);
        let (events, mut input) = connect_mock(&mut v, &tab, "plots.example");
        assert!(
            events
                .try_send(Event::Data(
                    b"\x1b]7;file://plots.example/work\x07$ ".to_vec()
                ))
                .is_ok()
        );
        v.run_until_parked();
        for (typed, want) in [
            ("./plot.png", "/work/plot.png"),
            ("/figures/demo.pdf", "/figures/demo.pdf"),
            ("~/chart.jpg", "./chart.jpg"),
        ] {
            v.simulate_keystrokes("cmd-o");
            v.update(|_, cx| assert_eq!(tab.read(cx).panel, Some(Panel::FilePath)));
            v.simulate_input(typed);
            v.simulate_keystrokes("enter");
            let Ok(Input::Files(job)) = input.try_recv() else {
                panic!("no preview read")
            };
            assert!(matches!(job.op,Operation::Preview(ref p) if p==want));
            assert!(
                events
                    .try_send(Event::Files(Update::Failed("无法读取".into())))
                    .is_ok()
            );
            v.run_until_parked();
            v.update(|_, cx| assert!(!tab.read(cx).media.waiting_for_file()));
            v.simulate_keystrokes("escape");
        }
        assert!(input.is_empty());
    }

    #[gpui::test]
    fn preview_unknown_cwd_never_uses_a_stale_sftp_listing(cx: &mut TestAppContext) {
        let (tab, mut v) = workspace(cx);
        let (events, input) = connect_mock(&mut v, &tab, "charts.example");
        assert!(events.try_send(Event::Data(b"chart.png".to_vec())).is_ok());
        v.run_until_parked();
        let pos = v.update(|w, cx| {
            tab.update(cx, |t, _| {
                t.files.path = "/past".into();
                terminal_point(t.layout(w, t.now()), 4.5, 0)
            })
        });
        terminal_click(&mut v, pos, MouseButton::Left, 2);
        v.simulate_keystrokes("cmd-o");
        v.update(|_, cx| {
            let t = tab.read(cx);
            assert_eq!(t.panel, Some(Panel::FilePath));
            assert_eq!(t.fields[6].read(cx).value(), "~/chart.png");
        });
        assert!(input.is_empty());
    }
}

#[gpui::test]
fn busy_glow_leaves_terminal_asleep_and_moves_with_the_active_tab(cx: &mut TestAppContext) {
    let (a, mut v) = workspace(cx);
    let (events, a_in) = connect_mock(&mut v, &a, "first.example");
    v.simulate_keystrokes("cmd-t");
    let b = v.update(|w, cx| active_tab(w, cx));
    let (_events_b, b_in) = connect_mock(&mut v, &b, "second.example");
    let id = v.update(|_, cx| {
        for tab in [&a, &b] {
            tab.update(cx, |t, _| t.prefs.settings.motion = true);
        }
        a.read(cx).id
    });
    assert!(
        events
            .try_send(Event::Data(
                b"\x1b]7501;state=working:app=codex\x07".to_vec()
            ))
            .is_ok()
    );
    v.run_until_parked();
    let updates = std::rc::Rc::new(std::cell::Cell::new(0));
    let observed = updates.clone();
    let _sub = v.update(|_, cx| {
        assert!(b.read(cx).glow.contains(id));
        cx.observe(&b, move |_, _| observed.set(observed.get() + 1))
    });
    for _ in 0..5 {
        cx.executor().advance_clock(Duration::from_millis(50));
        v.run_until_parked();
    }
    assert_eq!(updates.get(), 0, "the shimmer must not notify the terminal");
    v.simulate_keystrokes("cmd-1");
    v.update(|_, cx| {
        assert!(a.read(cx).glow.contains(id));
        assert!(!b.read(cx).glow.contains(id));
    });
    v.simulate_keystrokes("cmd-q");
    v.update(|_, cx| {
        assert_eq!(a.read(cx).panel, Some(Panel::Quit));
        assert!(!a.read(cx).glow.contains(id));
    });
    v.simulate_keystrokes("escape");
    // The overlay spring uses Instant rather than GPUI's virtual timers.
    // Keep the highlight behind the shade until it has finished fading.
    v.update(|_, cx| {
        a.update(cx, |t, cx| {
            t.born -= Duration::from_secs(1);
            cx.notify();
        })
    });
    v.run_until_parked();
    v.update(|_, cx| assert!(a.read(cx).glow.contains(id)));
    assert!(
        events
            .try_send(Event::Data(b"\x1b]7501;state=done:app=codex\x07".to_vec()))
            .is_ok()
    );
    v.run_until_parked();
    v.update(|_, cx| assert!(!a.read(cx).glow.contains(id)));
    assert!(a_in.is_empty() && b_in.is_empty());
}
