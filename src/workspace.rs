//! One macOS window owns its tab entities. Switching the rendered child does
//! not drop a transport, move a credential, or route events by a visual index.
use super::*;
use std::rc::Rc;

pub(super) enum Command {
    Open(Start),
    Select(u64),
    Rename {
        id: u64,
        title: String,
    },
    Reorder {
        source: u64,
        anchor: u64,
        after: bool,
    },
    Close(u64),
    Remove,
    Changed,
}

impl gpui::EventEmitter<Command> for Tide {}

pub struct Workspace {
    pub(super) tabs: Vec<Entity<Tide>>,
    pub(super) active: usize,
    next: u64,
    store: Option<Rc<Store>>,
}
impl Workspace {
    pub fn new(start: Start, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            tabs: Vec::new(),
            active: 0,
            next: 1,
            store: Store::open().ok().map(Rc::new),
        };
        Preferences::load(this.store.as_deref(), cx);
        let start =
            if matches!(start, Start::Welcome) && cx.global::<Preferences>().settings.start_hosts {
                Start::PickHost
            } else {
                start
            };
        let weak = cx.weak_entity();
        w.on_window_should_close(cx, move |_, cx| {
            weak.update(cx, |this, cx| {
                if !this.tabs.iter().any(|tab| tab.read(cx).pipe.is_some()) {
                    return true;
                }
                let count = this.tabs.len();
                this.tabs[this.active].update(cx, |tab, cx| {
                    if count == 1 && tab.live {
                        tab.confirm(AfterClose::Tab, cx);
                    } else {
                        tab.confirm_all(Panel::CloseWindow, cx);
                    }
                });
                false
            })
            .unwrap_or(true)
        });
        cx.observe_window_activation(w, |this, w, cx| {
            if let Some(current) = this.tabs.get(this.active) {
                current.update(cx, |t, cx| {
                    if w.is_window_active() {
                        t.refresh_local();
                        cx.notify();
                    } else {
                        if t.tab_strip.cancel() {
                            cx.notify();
                        }
                        if t.tab_menu.as_ref().is_some_and(|m| m.field.is_none()) {
                            t.dismiss_tab_menu(w, cx);
                        }
                    }
                });
            }
        })
        .detach();
        this.add(start, w, cx);
        this
    }

    fn add(&mut self, start: Start, w: &mut Window, cx: &mut Context<Self>) {
        let id = self.next;
        self.next += 1;
        let tab = cx.new(|cx| Tide::new(start, id, self.store.clone(), cx));
        cx.subscribe_in(&tab, w, |this, source, cmd, w, cx| {
            let Some(origin) = this.tabs.iter().position(|t| t == source) else {
                return;
            };
            if matches!(cmd, Command::Changed) {
                this.update_bar(cx);
                return;
            }
            // Ignore stale commands once focus has left their tab.
            if origin != this.active {
                return;
            }
            match cmd {
                Command::Changed => {}
                Command::Open(start) => this.add(start.clone(), w, cx),
                Command::Rename { id, title } => {
                    // Resolve the right-clicked tab, even when another tab owns the keyboard.
                    if let Some(tab) = this.tabs.iter().find(|t| t.read(cx).id == *id) {
                        tab.update(cx, |t, _| {
                            t.tab_title = (!title.is_empty()).then(|| title.clone());
                        });
                        this.update_bar(cx);
                    }
                }
                Command::Reorder {
                    source,
                    anchor,
                    after,
                } => {
                    this.reorder(*source, *anchor, *after, cx);
                }
                Command::Select(target) | Command::Close(target) => {
                    let Some(index) = this.tabs.iter().position(|t| t.read(cx).id == *target)
                    else {
                        return;
                    };
                    if matches!(cmd, Command::Select(_)) {
                        this.switch(index, w, cx);
                    } else if this.tabs[index].read(cx).live {
                        this.switch(index, w, cx);
                        this.tabs[index].update(cx, |t, cx| t.confirm(AfterClose::Tab, cx));
                    } else {
                        this.remove(index, w, cx);
                    }
                }
                Command::Remove => this.remove(origin, w, cx),
            }
        })
        .detach();
        self.tabs.push(tab);
        self.switch(self.tabs.len() - 1, w, cx);
    }

    fn reorder(&mut self, source: u64, anchor: u64, after: bool, cx: &mut Context<Self>) {
        let index = |id| self.tabs.iter().position(|t| t.read(cx).id == id);
        let (Some(from), Some(target)) = (index(source), index(anchor)) else {
            return;
        };
        if from == target {
            return;
        }
        let to = target + usize::from(after) - usize::from(from < target);
        if from == to {
            return;
        }
        // Keep the focused entity, its input method and running PTY untouched.
        let active = self.tabs[self.active].clone();
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = self.tabs.iter().position(|t| *t == active).unwrap();
        self.update_bar(cx);
        cx.notify();
    }

    fn remove(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() == 1 {
            self.tabs[0].update(cx, |t, cx| t.stop(cx));
            w.remove_window();
            return;
        }
        if index == self.active {
            let adjacent = if index > 0 { index - 1 } else { 1 };
            self.switch(adjacent, w, cx);
        }
        let removed = self.tabs.remove(index);
        removed.update(cx, |t, cx| t.stop(cx));
        if index < self.active {
            self.active -= 1;
        }
        self.update_bar(cx);
        cx.notify();
    }
    fn switch(&mut self, index: usize, w: &Window, cx: &mut Context<Self>) {
        if index == self.active && self.tabs[index].read(cx).front {
            return;
        }
        let expanded = self.tabs[self.active].update(cx, |t, cx| {
            if matches!(t.panel, Some(Panel::Paste { .. })) {
                t.show(None, cx);
            }
            // Restore the exact field, including after a mouse-based tab switch.
            if matches!(t.panel, Some(Panel::New | Panel::Forwards))
                && let Some(index) = t
                    .fields
                    .iter()
                    .position(|field| field.focus_handle(cx).is_focused(w))
            {
                t.next_focus = index;
            }
            t.front = false;
            t.glow.clear();
            t.scroll_px = 0.;
            t.title_bar.cancel();
            t.tab_strip = Default::default();
            t.tab_menu = None;
            t.path_link.reset();
            t.selecting = None;
            t.header = Vec::new();
            t.ime.update(cx, |ime, cx| ime.clear(cx));
            t.expanded
        });
        self.active = index;
        self.tabs[index].update(cx, |t, cx| {
            t.front = true;
            t.title_dirty = true;
            t.focus_pending = true;
            t.expanded = expanded;
            t.drawer = Spring::new(if expanded { 1. } else { 0. }, 0.34);
            t.refresh_local();
            cx.notify()
        });
        self.update_bar(cx);
        cx.notify();
    }

    fn update_bar(&self, cx: &mut Context<Self>) {
        let mut headers: Vec<_> = self.tabs.iter().map(|tab| tab.read(cx).info()).collect();
        number_tabs(&mut headers);
        let current = &self.tabs[self.active];
        if current.read(cx).header != headers {
            current.update(cx, |t, cx| {
                t.header = headers;
                cx.notify();
            });
        }
    }
}
impl Render for Workspace {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.tabs[self.active].clone())
    }
}
