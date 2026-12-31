//! Each tab owns its listeners. Only rule definitions are shared, keyed by account.
use super::*;
use crate::protocol::{ForwardKind, ForwardSpec};
use ForwardAction as F;
use ForwardStatus as Status;

impl Tide {
    fn reset_forward_form(&mut self, cx: &mut Context<Self>) {
        self.forwards.editing = None;
        for (i, value) in [(7, ""), (8, "127.0.0.1"), (9, "")] {
            self.fields[i].update(cx, |field, cx| field.set(value.into(), cx));
        }
        self.next_focus = 7;
        self.focus_pending = true;
    }

    fn refresh_forwards(&mut self) -> bool {
        let Some((db, profile)) = self.store.as_ref().zip(self.selected.as_ref()) else {
            return false;
        };
        let Ok(records) = db.forwards(profile) else {
            self.forwards.error = "无法读取本机转发规则".into();
            return false;
        };
        let list = &mut self.forwards;
        let mut old = std::mem::take(&mut list.rows)
            .into_iter()
            .filter(|r| r.status != Status::Off)
            .map(|r| (r.id, r))
            .collect::<std::collections::BTreeMap<_, _>>();
        list.rows = records
            .into_iter()
            .map(|(id, spec)| {
                old.remove(&id).unwrap_or(ForwardRow {
                    id,
                    spec,
                    status: Status::Off,
                    attempt: 0,
                })
            })
            .collect();
        // A sibling tab may delete a saved definition. Preserve the ability
        // to stop our running listener until the owner explicitly does so.
        list.rows.extend(old.into_values());
        list.page = list.page.min(list.last_page());
        true
    }

    pub(super) fn open_forwards(&mut self, cx: &mut Context<Self>) {
        self.forward_after_login = false;
        self.forwards.error.clear();
        if self.live {
            self.refresh_forwards();
            self.reset_forward_form(cx);
        }
        self.show(Some(Panel::Forwards), cx);
    }

    pub(super) fn forward_action(&mut self, action: F, cx: &mut Context<Self>) {
        if action == F::Open && self.panel.is_none() {
            self.open_forwards(cx);
            return;
        }
        if self.panel != Some(Panel::Forwards) {
            return;
        }
        if !self.live {
            if action == F::PickHost {
                if self.disconnected.is_some() {
                    self.show(None, cx);
                }
                self.launch(Start::PickForwardHost, false, cx);
            }
            return;
        }
        self.forwards.error.clear();
        match action {
            F::Open | F::PickHost => {}
            F::Mode(kind) => {
                self.forwards.kind = kind;
                self.next_focus = 7;
                self.focus_pending = true;
            }
            F::Page(page) => self.forwards.page = page.min(self.forwards.last_page()),
            F::Reset => self.reset_forward_form(cx),
            F::Save(start) => self.save_forward(start, cx),
            F::Start(id) => self.start_forward(id, cx),
            F::Stop(id) => {
                if let Some(index) = self
                    .forwards
                    .rows
                    .iter()
                    .position(|row| row.id == id && row.status == Status::On)
                {
                    let attempt = self.forwards.rows[index].attempt;
                    if self.enqueue_forward(Input::StopForward(attempt)) {
                        self.forwards.rows[index].status = Status::Stopping;
                    }
                }
            }
            F::Edit(id) | F::Delete(id) => {
                let Some(row) = self
                    .forwards
                    .rows
                    .iter()
                    .find(|row| row.id == id && row.status == Status::Off)
                else {
                    return;
                };
                if matches!(action, F::Edit(_)) {
                    let spec = &row.spec;
                    self.forwards.kind = spec.kind;
                    self.forwards.editing = Some(id);
                    let proxy = matches!(spec.kind, ForwardKind::Dynamic | ForwardKind::Http);
                    let vals = [
                        spec.port.to_string(),
                        if proxy {
                            "127.0.0.1".into()
                        } else {
                            spec.host.clone()
                        },
                        if proxy {
                            String::new()
                        } else {
                            spec.target.to_string()
                        },
                    ];
                    for (f, v) in self.fields[7..=9].iter().zip(vals) {
                        f.update(cx, |f, cx| f.set(v, cx));
                    }
                    self.next_focus = 7;
                    self.focus_pending = true;
                } else if let Some((db, profile)) = self.store.as_ref().zip(self.selected.as_ref())
                {
                    if db.remove_forward(profile, id).is_err() {
                        self.forwards.error = "规则已变更或无法删除".into();
                    }
                    if self.forwards.editing == Some(id) {
                        self.reset_forward_form(cx);
                    }
                    self.refresh_forwards();
                }
            }
        }
        cx.notify();
    }

    fn save_forward(&mut self, start: bool, cx: &mut Context<Self>) {
        let value = |i: usize| self.fields[i].read(cx).value();
        let spec = match ForwardSpec::parse(self.forwards.kind, &value(7), &value(8), &value(9)) {
            Ok(spec) => spec,
            Err(e) => {
                self.forwards.error = e.into();
                return;
            }
        };
        let Some((db, profile)) = self.store.as_ref().zip(self.selected.as_ref()) else {
            return;
        };
        let old = self.forwards.editing;
        if old.is_some()
            && !self
                .forwards
                .rows
                .iter()
                .any(|r| Some(r.id) == old && r.status == Status::Off)
        {
            self.forwards.error = "请先停止该规则再编辑".into();
            return;
        }
        if self
            .forwards
            .rows
            .iter()
            .any(|r| Some(r.id) != old && r.spec == spec)
        {
            self.forwards.error = "已有相同规则，请从列表启动".into();
            return;
        }
        let Ok(id) = db.save_forward(profile, old, &spec) else {
            self.forwards.error = "规则无法保存，请检查是否重复或已变更".into();
            self.refresh_forwards();
            return;
        };
        self.forwards.page = 0;
        self.reset_forward_form(cx);
        if start {
            self.start_forward(id, cx);
        } else {
            self.refresh_forwards();
        }
    }

    fn enqueue_forward(&mut self, cmd: Input) -> bool {
        if self
            .pipe
            .as_ref()
            .is_some_and(|p| p.tx.try_send(cmd).is_ok())
        {
            return true;
        }
        self.forwards.error = "连接忙，请稍后再试".into();
        false
    }

    fn start_forward(&mut self, id: i64, cx: &mut Context<Self>) {
        if !self.refresh_forwards() {
            return;
        }
        let Some(index) = self
            .forwards
            .rows
            .iter()
            .position(|r| r.id == id && r.status == Status::Off)
        else {
            self.forwards.error = "规则已变更，请检查列表".into();
            return;
        };
        let spec = self.forwards.rows[index].spec.clone();
        if spec.kind == ForwardKind::Remote && self.share.remote_port() == Some(spec.port) {
            self.forwards.error = "远端端口已被共享本机代理占用".into();
            return;
        }
        if self.forwards.rows.iter().any(|r| {
            r.status != Status::Off
                && r.spec.port == spec.port
                && (r.spec.kind == ForwardKind::Remote) == (spec.kind == ForwardKind::Remote)
        }) {
            self.forwards.error = "该监听端口已有转发，请先停止原规则".into();
            return;
        }
        let attempt = self.forward_seq.wrapping_add(1);
        if !self.enqueue_forward(Input::Forward(attempt, spec)) {
            return;
        }
        self.forward_seq = attempt;
        let row = &mut self.forwards.rows[index];
        row.status = Status::Starting;
        row.attempt = attempt;
        if self.forwards.editing == Some(id) {
            self.reset_forward_form(cx);
        }
    }

    pub(super) fn forward_started(&mut self, attempt: u64) {
        if let Some(row) = self
            .forwards
            .rows
            .iter_mut()
            .find(|r| r.attempt == attempt && r.status == Status::Starting)
        {
            row.status = Status::On;
        }
    }

    pub(super) fn forward_stopped(&mut self, attempt: u64, error: Option<String>) {
        let Some(row) = self
            .forwards
            .rows
            .iter_mut()
            .find(|r| r.attempt == attempt && r.status != Status::Off)
        else {
            return;
        };
        row.status = Status::Off;
        row.attempt = 0;
        if let Some(err) = error {
            if self.panel == Some(Panel::Forwards) {
                self.forwards.error = err;
            } else {
                self.notice = format!("端口转发 · {err}");
            }
        }
        self.refresh_forwards();
    }
}
