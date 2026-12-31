//! A local, inert REPL for evaluating the window before connecting.
//! No shell invocation, filesystem, command substitution, account or networking.
#[derive(Clone, Debug)]
pub struct Line(pub Vec<(u32, String)>);
pub const MINT: u32 = 0x6de0c0;
pub const BLUE: u32 = 0x8db7ff;
pub const AMBER: u32 = 0xefc17e;
pub const FG: u32 = 0xdce4f2;
pub const DIM: u32 = 0x8a9ab2;
pub const LILAC: u32 = 0xc2a5ff;
pub const RED: u32 = 0xf48c9c;
const LINE_LIMIT: usize = 256;
const INPUT_LIMIT: usize = 4096;
const ROW_LIMIT: usize = 64;
pub struct Demo {
    pub buffer: Vec<Line>,
    pub input: String,
    pub art: bool,
    pub offset: usize,
    at_project: bool,
    history: Vec<String>,
    history_index: usize,
}
pub fn width(s: &str) -> usize {
    s.chars()
        .map(|c| {
            if c as u32 >= 0x2e80 && !matches!(c as u32, 0xfe00..=0xfe0f) {
                2
            } else {
                1
            }
        })
        .sum()
}
impl Demo {
    pub fn new() -> Self {
        let mut d = Self {
            buffer: vec![],
            input: String::new(),
            art: true,
            offset: 0,
            at_project: false,
            history: vec![],
            history_index: 0,
        };
        d.run("ls");
        d.run("squeue --me");
        d
    }
    pub fn prompt(&self) -> Line {
        Line(vec![
            (MINT, "guest@tide".into()),
            (
                BLUE,
                if self.at_project {
                    " ~/work/demo-app "
                } else {
                    " ~/work "
                }
                .into(),
            ),
            (LILAC, "❯ ".into()),
            (FG, self.input.clone()),
        ])
    }
    pub fn write(&mut self, s: &str) {
        let tail = self
            .input
            .rsplit_once('\n')
            .map_or(self.input.as_str(), |(_, s)| s);
        let available = LINE_LIMIT
            .saturating_sub(tail.chars().count())
            .min(INPUT_LIMIT.saturating_sub(self.input.chars().count()));
        self.input
            .extend(s.chars().filter(|c| !c.is_control()).take(available));
        self.offset = 0;
    }
    /// Stage the entire normalized clipboard block before changing the prompt.
    /// Nothing is interpreted until the user presses Enter in this offline tab.
    pub fn paste(&mut self, normalized: &str) -> Result<(), &'static str> {
        let (mut rows, mut column) = (1, 0);
        for (i, c) in self.input.chars().chain(normalized.chars()).enumerate() {
            match c {
                '\n' => {
                    rows += 1;
                    column = 0;
                }
                _ => column += 1,
            }
            if i >= INPUT_LIMIT || rows > ROW_LIMIT || column > LINE_LIMIT {
                return Err("离线输入最多 64 行、4096 个字符，每行最多 256 个字符，未粘贴");
            }
        }
        self.input.push_str(normalized);
        self.offset = 0;
        Ok(())
    }
    pub fn key(&mut self, key: &str, ctrl: bool) {
        self.offset = 0;
        match (key, ctrl) {
            ("l", true) => {
                self.art = false;
                self.buffer.clear()
            }
            ("c", true) => {
                self.input.clear();
                self.line(DIM, "^C")
            }
            ("u", true) => self.input.clear(),
            ("backspace", _) => {
                self.input.pop();
            }
            ("up", _) | ("down", _) => {
                self.history_index = if key == "up" {
                    self.history_index.saturating_sub(1)
                } else {
                    (self.history_index + 1).min(self.history.len())
                };
                self.input = self
                    .history
                    .get(self.history_index)
                    .cloned()
                    .unwrap_or_default();
            }
            ("enter" | "return", _) => {
                let block = std::mem::take(&mut self.input);
                for cmd in block.strip_suffix('\n').unwrap_or(&block).split('\n') {
                    if !cmd.trim().is_empty() {
                        self.history.push(cmd.to_owned());
                        if self.history.len() > 80 {
                            self.history.remove(0);
                        }
                    }
                    self.run(cmd);
                }
                self.history_index = self.history.len();
            }
            _ => {}
        }
    }
    fn line(&mut self, color: u32, s: &str) {
        self.buffer.push(Line(vec![(color, s.into())]));
    }
    fn run(&mut self, cmd: &str) {
        self.input = cmd.to_string();
        self.buffer.push(self.prompt());
        self.input.clear();
        match cmd.trim() {
            "" => {}
            "ls" | "ls -la" | "ll" if !self.at_project => self.buffer.push(Line(vec![
                (BLUE, "demo-app/     docs/     notebooks/     ".into()),
                (MINT, "train.py     ".into()),
                (FG, "samples.tsv".into()),
            ])),
            "ls" | "ls -la" | "ll" => self.line(FG, "config.toml    model.py    train.py"),
            "squeue" | "squeue --me" => {
                self.line(
                    DIM,
                    "JOBID    PARTITION   NAME           STATE      TIME        NODE",
                );
                self.buffer.push(Line(vec![
                    (FG, "18420    gpu         demo-app       ".into()),
                    (MINT, "RUNNING".into()),
                    (FG, "    02:14:08    gpu04".into()),
                ]));
                self.buffer.push(Line(vec![
                    (FG, "18421    cpu         lint           ".into()),
                    (AMBER, "PENDING".into()),
                    (FG, "    00:00:00    —".into()),
                ]));
            }
            "whoami" => self.line(FG, "guest"),
            "pwd" => self.line(
                FG,
                if self.at_project {
                    "/home/guest/work/demo-app"
                } else {
                    "/home/guest/work"
                },
            ),
            "cd demo-app" | "cd demo-app/" => self.at_project = true,
            "cd .." | "cd ~/work" | "cd" => self.at_project = false,
            "clear" => {
                self.art = false;
                self.buffer.clear();
                return;
            }
            "help" => {
                self.line(
                    MINT,
                    "ls   pwd   whoami   cd demo-app   cd ..   squeue --me   echo   clear",
                );
                self.line(DIM, "离线演示不会执行真实命令。按 ⌘N 新建 SSH 连接。");
            }
            s if s.starts_with("echo ") => self.line(FG, &s[5..]),
            _ => self.line(AMBER, "仅支持示例命令。输入 help 查看，或按 ⌘N 连接主机。"),
        }
        self.line(FG, "");
        if self.buffer.len() > 400 {
            self.buffer.drain(..self.buffer.len() - 400);
            self.art = false;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn simulated_only() {
        let mut d = Demo::new();
        d.run("clear");
        d.run("rm -rf --example");
        assert!(d.buffer[1].0[0].1.contains("仅支持"));
        d.write("echo 示例");
        d.key("enter", false);
        d.key("up", false);
        assert_eq!(d.input, "echo 示例");
    }
    #[test]
    fn width_and_bound() {
        let mut d = Demo::new();
        d.write(&"中".repeat(600));
        assert_eq!(width(&d.input), 512);
    }

    #[test]
    fn multiline_demo_paste_is_editable_before_simulated_submit() {
        let mut d = Demo::new();
        d.run("clear");
        d.write("cd ");
        d.paste("demo-app\n\n\tpwd\n  echo 第一行!\n").unwrap();
        d.key("backspace", false);
        d.key("backspace", false);
        assert_eq!(d.input, "cd demo-app\n\n\tpwd\n  echo 第一行");
        assert!(!d.at_project && d.buffer.is_empty());
        d.key("enter", false);
        assert!(d.input.is_empty() && d.at_project);
        assert_eq!(d.buffer[5].0[0].1, "/home/guest/work/demo-app");
        assert_eq!(d.buffer[8].0[0].1, "第一行");
        d.key("up", false);
        assert_eq!(d.input, "  echo 第一行");
    }

    #[test]
    fn demo_rejects_oversized_paste_without_partial_input() {
        let mut d = Demo::new();
        d.write("x");
        assert!(d.paste(&"文".repeat(LINE_LIMIT)).is_err());
        assert!(d.paste(&"\n".repeat(ROW_LIMIT)).is_err());
        assert!(
            d.paste(&format!("\n{}", "字".repeat(255)).repeat(16))
                .is_err()
        );
        assert_eq!(d.input, "x");
        d.paste(&"文".repeat(LINE_LIMIT - 1)).unwrap();
        d.paste("\n").unwrap();
        d.write("y");
        assert!(d.input.ends_with("\ny"));
    }
}
