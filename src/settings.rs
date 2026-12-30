//! Preferences shared by the native app and the dependency-free renderer.
//! The explicit numeric IDs are persisted in SQLite. Keep them stable across
//! translations, display order changes and new releases.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Theme {
    #[default]
    Tide = 0,
    Graphite = 1,
    Daylight = 2,
}

impl Theme {
    pub const ALL: [Self; 3] = [Self::Tide, Self::Graphite, Self::Daylight];

    pub fn name(self) -> &'static str {
        match self {
            Self::Tide => "潮汐",
            Self::Graphite => "石墨",
            Self::Daylight => "晴昼",
        }
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FontChoice {
    #[default]
    Menlo = 0,
    Monaco = 1,
    CourierNew = 2,
    JetBrainsMono = 3,
    JetBrainsNerd = 4,
    SFMono = 5,
    FiraCode = 6,
    SourceCodePro = 7,
}

impl FontChoice {
    pub const ALL: [Self; 8] = [
        Self::Menlo,
        Self::Monaco,
        Self::CourierNew,
        Self::JetBrainsMono,
        Self::JetBrainsNerd,
        Self::SFMono,
        Self::FiraCode,
        Self::SourceCodePro,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Menlo => "Menlo",
            Self::Monaco => "Monaco",
            Self::CourierNew => "Courier New",
            Self::JetBrainsMono => "JetBrains Mono",
            Self::JetBrainsNerd => "JetBrainsMono Nerd Font Mono",
            Self::SFMono => "SF Mono",
            Self::FiraCode => "Fira Code",
            Self::SourceCodePro => "Source Code Pro",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub motion: bool,
    pub start_hosts: bool,
    pub show_recent: bool,
    pub sidebar: bool,
    pub copy_on_select: bool,
    pub right_click_paste: bool,
    pub theme: Theme,
    pub font: FontChoice,
    pub size: u8,
}

impl Settings {
    pub const MIN_SIZE: u8 = 11;
    pub const MAX_SIZE: u8 = 24;
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            motion: true,
            start_hosts: false,
            show_recent: true,
            sidebar: true,
            copy_on_select: true,
            right_click_paste: true,
            theme: Theme::default(),
            font: FontChoice::default(),
            size: 15,
        }
    }
}
