use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PcAction {
    Escape,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    Digit0,
    Slot11,
    Slot12,
    ToggleMode,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    Up,
    Down,
    Left,
    Right,
    Space,
    Enter,
    Tab,
    Backspace,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    PrintScreen,
    VolumeUp,
    VolumeDown,
    Mute,
    PlayPause,
    NextTrack,
    PreviousTrack,
    Stop,
    Play,
    Pause,
    BrightnessUp,
    BrightnessDown,
    YouTubePlayPause,
    YouTubeFullscreen,
    YouTubeTheater,
    YouTubeMiniplayer,
    YouTubeMute,
    YouTubeBack5,
    YouTubeForward5,
    YouTubeBack10,
    YouTubeForward10,
    YouTubePreviousChapter,
    YouTubeNextChapter,
    YouTubePreviousVideo,
    YouTubeNextVideo,
    YouTubeSlower,
    YouTubeFaster,
    YouTubePreviousFrame,
    YouTubeNextFrame,
    YouTubeVolumeDown,
    YouTubeVolumeUp,
    YouTubeSubtitles,
    YouTubeSubtitlesSmaller,
    YouTubeSubtitlesLarger,
    YouTubeBeginning,
    YouTubeEnd,
    YouTubeSearch,
    YouTubeHelp,
    BrowserNewTab,
    BrowserCloseTab,
    BrowserRestoreTab,
    BrowserNextTab,
    BrowserPreviousTab,
    BrowserBack,
    BrowserForward,
    BrowserRefresh,
    BrowserHardRefresh,
    BrowserAddressBar,
    BrowserFind,
    BrowserZoomIn,
    BrowserZoomOut,
    BrowserResetZoom,
    BrowserFullscreen,
    BrowserNewWindow,
    BrowserDownloads,
    BrowserHistory,
    DesktopNextWindow,
    DesktopPreviousWindow,
    DesktopCloseWindow,
    DesktopTerminal,
    DesktopLock,
    DesktopOverview,
    DesktopMaximize,
    DesktopRestore,
    DesktopTileLeft,
    DesktopTileRight,
    DesktopRun,
    DesktopFileManager,
    DesktopShowDesktop,
    EditCopy,
    EditPaste,
    EditCut,
    EditUndo,
    EditRedo,
    EditSelectAll,
    EditSave,
    EditOpen,
    EditPrint,
    LetterA,
    LetterB,
    LetterC,
    LetterD,
    LetterE,
    LetterF,
    LetterG,
    LetterH,
    LetterI,
    LetterJ,
    LetterK,
    LetterL,
    LetterM,
    LetterN,
    LetterO,
    LetterP,
    LetterQ,
    LetterR,
    LetterS,
    LetterT,
    LetterU,
    LetterV,
    LetterW,
    LetterX,
    LetterY,
    LetterZ,
    Minus,
    Equal,
    Plus,
    Comma,
    Period,
    Slash,
    Question,
}

pub const GROUPS: &[(&str, &[(PcAction, &str)])] = &[
    (
        "PC - Escape and numbers",
        &[
            (PcAction::Escape, "Escape"),
            (PcAction::Digit1, "1"),
            (PcAction::Digit2, "2"),
            (PcAction::Digit3, "3"),
            (PcAction::Digit4, "4"),
            (PcAction::Digit5, "5"),
            (PcAction::Digit6, "6"),
            (PcAction::Digit7, "7"),
            (PcAction::Digit8, "8"),
            (PcAction::Digit9, "9"),
            (PcAction::Digit0, "0"),
            (PcAction::Slot11, "Plus / F11"),
            (PcAction::Slot12, "Return / F12"),
        ],
    ),
    (
        "PC - Number mode",
        &[(PcAction::ToggleMode, "Switch Numbers / F1-F12")],
    ),
    (
        "PC - Function keys",
        &[
            (PcAction::F1, "F1"),
            (PcAction::F2, "F2"),
            (PcAction::F3, "F3"),
            (PcAction::F4, "F4"),
            (PcAction::F5, "F5"),
            (PcAction::F6, "F6"),
            (PcAction::F7, "F7"),
            (PcAction::F8, "F8"),
            (PcAction::F9, "F9"),
            (PcAction::F10, "F10"),
            (PcAction::F11, "F11"),
            (PcAction::F12, "F12"),
        ],
    ),
    (
        "PC - Navigation",
        &[
            (PcAction::Up, "Up"),
            (PcAction::Down, "Down"),
            (PcAction::Left, "Left"),
            (PcAction::Right, "Right"),
        ],
    ),
    (
        "PC - Basic keys",
        &[
            (PcAction::Space, "Space"),
            (PcAction::Enter, "Enter"),
            (PcAction::Tab, "Tab"),
            (PcAction::Backspace, "Backspace"),
            (PcAction::Delete, "Delete"),
            (PcAction::Insert, "Insert"),
            (PcAction::Home, "Home"),
            (PcAction::End, "End"),
            (PcAction::PageUp, "Page Up"),
            (PcAction::PageDown, "Page Down"),
            (PcAction::PrintScreen, "Print Screen"),
        ],
    ),
    (
        "PC - Media",
        &[
            (PcAction::VolumeUp, "Volume Up"),
            (PcAction::VolumeDown, "Volume Down"),
            (PcAction::Mute, "Mute"),
            (PcAction::PlayPause, "Play / Pause"),
            (PcAction::NextTrack, "Next Track"),
            (PcAction::PreviousTrack, "Previous Track"),
            (PcAction::Stop, "Stop"),
            (PcAction::Play, "Play"),
            (PcAction::Pause, "Pause"),
            (PcAction::BrightnessUp, "Display Brightness Up"),
            (PcAction::BrightnessDown, "Display Brightness Down"),
        ],
    ),
    (
        "PC - YouTube",
        &[
            (PcAction::YouTubePlayPause, "YouTube: Play / Pause"),
            (PcAction::YouTubeFullscreen, "YouTube: Fullscreen"),
            (PcAction::YouTubeTheater, "YouTube: Theater mode"),
            (PcAction::YouTubeMiniplayer, "YouTube: Miniplayer"),
            (PcAction::YouTubeMute, "YouTube: Mute"),
            (PcAction::YouTubeBack5, "YouTube: Backward 5 seconds"),
            (PcAction::YouTubeForward5, "YouTube: Forward 5 seconds"),
            (PcAction::YouTubeBack10, "YouTube: Backward 10 seconds"),
            (PcAction::YouTubeForward10, "YouTube: Forward 10 seconds"),
            (
                PcAction::YouTubePreviousChapter,
                "YouTube: Previous chapter",
            ),
            (PcAction::YouTubeNextChapter, "YouTube: Next chapter"),
            (PcAction::YouTubePreviousVideo, "YouTube: Previous video"),
            (PcAction::YouTubeNextVideo, "YouTube: Next video"),
            (PcAction::YouTubeSlower, "YouTube: Slower playback"),
            (PcAction::YouTubeFaster, "YouTube: Faster playback"),
            (PcAction::YouTubePreviousFrame, "YouTube: Previous frame"),
            (PcAction::YouTubeNextFrame, "YouTube: Next frame"),
            (PcAction::YouTubeVolumeDown, "YouTube: Volume Down"),
            (PcAction::YouTubeVolumeUp, "YouTube: Volume Up"),
            (PcAction::YouTubeSubtitles, "YouTube: Toggle subtitles"),
            (
                PcAction::YouTubeSubtitlesSmaller,
                "YouTube: Smaller subtitles",
            ),
            (
                PcAction::YouTubeSubtitlesLarger,
                "YouTube: Larger subtitles",
            ),
            (PcAction::YouTubeBeginning, "YouTube: Beginning"),
            (PcAction::YouTubeEnd, "YouTube: End"),
            (PcAction::YouTubeSearch, "YouTube: Search"),
            (PcAction::YouTubeHelp, "YouTube: Show shortcuts"),
        ],
    ),
    (
        "PC - Browser",
        &[
            (PcAction::BrowserNewTab, "Browser: New tab"),
            (PcAction::BrowserCloseTab, "Browser: Close tab"),
            (PcAction::BrowserRestoreTab, "Browser: Restore tab"),
            (PcAction::BrowserNextTab, "Browser: Next tab"),
            (PcAction::BrowserPreviousTab, "Browser: Previous tab"),
            (PcAction::BrowserBack, "Browser: Back"),
            (PcAction::BrowserForward, "Browser: Forward"),
            (PcAction::BrowserRefresh, "Browser: Refresh"),
            (PcAction::BrowserHardRefresh, "Browser: Hard refresh"),
            (PcAction::BrowserAddressBar, "Browser: Address bar"),
            (PcAction::BrowserFind, "Browser: Find"),
            (PcAction::BrowserZoomIn, "Browser: Zoom in"),
            (PcAction::BrowserZoomOut, "Browser: Zoom out"),
            (PcAction::BrowserResetZoom, "Browser: Reset zoom"),
            (PcAction::BrowserFullscreen, "Browser: Fullscreen"),
            (PcAction::BrowserNewWindow, "Browser: New window"),
            (PcAction::BrowserDownloads, "Browser: Downloads"),
            (PcAction::BrowserHistory, "Browser: History"),
        ],
    ),
    (
        "PC - Desktop",
        &[
            (PcAction::DesktopNextWindow, "Desktop: Alt+Tab"),
            (PcAction::DesktopPreviousWindow, "Desktop: Alt+Shift+Tab"),
            (PcAction::DesktopCloseWindow, "Desktop: Alt+F4"),
            (PcAction::DesktopTerminal, "Desktop: Ctrl+Alt+T"),
            (PcAction::DesktopLock, "Desktop: Super+L"),
            (PcAction::DesktopOverview, "Desktop: Super"),
            (PcAction::DesktopMaximize, "Desktop: Super+Up"),
            (PcAction::DesktopRestore, "Desktop: Super+Down"),
            (PcAction::DesktopTileLeft, "Desktop: Super+Left"),
            (PcAction::DesktopTileRight, "Desktop: Super+Right"),
            (PcAction::DesktopRun, "Desktop: Alt+F2"),
            (PcAction::DesktopFileManager, "Desktop: Super+E"),
            (PcAction::DesktopShowDesktop, "Desktop: Super+D"),
        ],
    ),
    (
        "PC - Editing",
        &[
            (PcAction::EditCopy, "Editing: Copy"),
            (PcAction::EditPaste, "Editing: Paste"),
            (PcAction::EditCut, "Editing: Cut"),
            (PcAction::EditUndo, "Editing: Undo"),
            (PcAction::EditRedo, "Editing: Redo"),
            (PcAction::EditSelectAll, "Editing: Select all"),
            (PcAction::EditSave, "Editing: Save"),
            (PcAction::EditOpen, "Editing: Open"),
            (PcAction::EditPrint, "Editing: Print"),
        ],
    ),
    (
        "PC - Letters and symbols",
        &[
            (PcAction::LetterA, "A"),
            (PcAction::LetterB, "B"),
            (PcAction::LetterC, "C"),
            (PcAction::LetterD, "D"),
            (PcAction::LetterE, "E"),
            (PcAction::LetterF, "F"),
            (PcAction::LetterG, "G"),
            (PcAction::LetterH, "H"),
            (PcAction::LetterI, "I"),
            (PcAction::LetterJ, "J"),
            (PcAction::LetterK, "K"),
            (PcAction::LetterL, "L"),
            (PcAction::LetterM, "M"),
            (PcAction::LetterN, "N"),
            (PcAction::LetterO, "O"),
            (PcAction::LetterP, "P"),
            (PcAction::LetterQ, "Q"),
            (PcAction::LetterR, "R"),
            (PcAction::LetterS, "S"),
            (PcAction::LetterT, "T"),
            (PcAction::LetterU, "U"),
            (PcAction::LetterV, "V"),
            (PcAction::LetterW, "W"),
            (PcAction::LetterX, "X"),
            (PcAction::LetterY, "Y"),
            (PcAction::LetterZ, "Z"),
            (PcAction::Minus, "Minus"),
            (PcAction::Equal, "Equal"),
            (PcAction::Plus, "Plus"),
            (PcAction::Comma, "Comma"),
            (PcAction::Period, "Period"),
            (PcAction::Slash, "Slash"),
            (PcAction::Question, "Question mark"),
        ],
    ),
];

impl PcAction {
    pub fn from_label(label: &str) -> Option<Self> {
        GROUPS
            .iter()
            .flat_map(|(_, items)| items.iter())
            .find_map(|(action, name)| (*name == label).then_some(*action))
    }

    pub fn index(self) -> i32 {
        for (group, (_, items)) in GROUPS.iter().enumerate() {
            if let Some(index) = items.iter().position(|(a, _)| *a == self) {
                return ((group + 1) * 1000 + index) as i32;
            }
        }

        unreachable!()
    }

    pub fn command(self, function_mode: bool) -> Option<&'static str> {
        match self {
            Self::Escape => Some("HID KEY 00 29"),
            Self::Digit1 => Some(if function_mode {
                "HID KEY 00 3A"
            } else {
                "HID KEY 00 1E"
            }),
            Self::Digit2 => Some(if function_mode {
                "HID KEY 00 3B"
            } else {
                "HID KEY 00 1F"
            }),
            Self::Digit3 => Some(if function_mode {
                "HID KEY 00 3C"
            } else {
                "HID KEY 00 20"
            }),
            Self::Digit4 => Some(if function_mode {
                "HID KEY 00 3D"
            } else {
                "HID KEY 00 21"
            }),
            Self::Digit5 => Some(if function_mode {
                "HID KEY 00 3E"
            } else {
                "HID KEY 00 22"
            }),
            Self::Digit6 => Some(if function_mode {
                "HID KEY 00 3F"
            } else {
                "HID KEY 00 23"
            }),
            Self::Digit7 => Some(if function_mode {
                "HID KEY 00 40"
            } else {
                "HID KEY 00 24"
            }),
            Self::Digit8 => Some(if function_mode {
                "HID KEY 00 41"
            } else {
                "HID KEY 00 25"
            }),
            Self::Digit9 => Some(if function_mode {
                "HID KEY 00 42"
            } else {
                "HID KEY 00 26"
            }),
            Self::Digit0 => Some(if function_mode {
                "HID KEY 00 43"
            } else {
                "HID KEY 00 27"
            }),
            Self::Slot11 => Some(if function_mode {
                "HID KEY 00 44"
            } else {
                "HID KEY 00 57"
            }),
            Self::Slot12 => Some(if function_mode {
                "HID KEY 00 45"
            } else {
                "HID KEY 00 28"
            }),
            Self::ToggleMode => None,
            Self::F1 => Some("HID KEY 00 3A"),
            Self::F2 => Some("HID KEY 00 3B"),
            Self::F3 => Some("HID KEY 00 3C"),
            Self::F4 => Some("HID KEY 00 3D"),
            Self::F5 => Some("HID KEY 00 3E"),
            Self::F6 => Some("HID KEY 00 3F"),
            Self::F7 => Some("HID KEY 00 40"),
            Self::F8 => Some("HID KEY 00 41"),
            Self::F9 => Some("HID KEY 00 42"),
            Self::F10 => Some("HID KEY 00 43"),
            Self::F11 => Some("HID KEY 00 44"),
            Self::F12 => Some("HID KEY 00 45"),
            Self::Up => Some("HID KEY 00 52"),
            Self::Down => Some("HID KEY 00 51"),
            Self::Left => Some("HID KEY 00 50"),
            Self::Right => Some("HID KEY 00 4F"),
            Self::Space => Some("HID KEY 00 2C"),
            Self::Enter => Some("HID KEY 00 28"),
            Self::Tab => Some("HID KEY 00 2B"),
            Self::Backspace => Some("HID KEY 00 2A"),
            Self::Delete => Some("HID KEY 00 4C"),
            Self::Insert => Some("HID KEY 00 49"),
            Self::Home => Some("HID KEY 00 4A"),
            Self::End => Some("HID KEY 00 4D"),
            Self::PageUp => Some("HID KEY 00 4B"),
            Self::PageDown => Some("HID KEY 00 4E"),
            Self::PrintScreen => Some("HID KEY 00 46"),
            Self::VolumeUp => Some("HID MEDIA 00E9"),
            Self::VolumeDown => Some("HID MEDIA 00EA"),
            Self::Mute => Some("HID MEDIA 00E2"),
            Self::PlayPause => Some("HID MEDIA 00CD"),
            Self::NextTrack => Some("HID MEDIA 00B5"),
            Self::PreviousTrack => Some("HID MEDIA 00B6"),
            Self::Stop => Some("HID MEDIA 00B7"),
            Self::Play => Some("HID MEDIA 00B0"),
            Self::Pause => Some("HID MEDIA 00B1"),
            Self::BrightnessUp => Some("HID MEDIA 006F"),
            Self::BrightnessDown => Some("HID MEDIA 0070"),
            Self::YouTubePlayPause => Some("HID KEY 00 0E"),
            Self::YouTubeFullscreen => Some("HID KEY 00 09"),
            Self::YouTubeTheater => Some("HID KEY 00 17"),
            Self::YouTubeMiniplayer => Some("HID KEY 00 0C"),
            Self::YouTubeMute => Some("HID KEY 00 10"),
            Self::YouTubeBack5 => Some("HID KEY 00 50"),
            Self::YouTubeForward5 => Some("HID KEY 00 4F"),
            Self::YouTubeBack10 => Some("HID KEY 00 0D"),
            Self::YouTubeForward10 => Some("HID KEY 00 0F"),
            Self::YouTubePreviousChapter => Some("HID KEY 01 50"),
            Self::YouTubeNextChapter => Some("HID KEY 01 4F"),
            Self::YouTubePreviousVideo => Some("HID KEY 02 13"),
            Self::YouTubeNextVideo => Some("HID KEY 02 11"),
            Self::YouTubeSlower => Some("HID KEY 02 36"),
            Self::YouTubeFaster => Some("HID KEY 02 37"),
            Self::YouTubePreviousFrame => Some("HID KEY 00 36"),
            Self::YouTubeNextFrame => Some("HID KEY 00 37"),
            Self::YouTubeVolumeDown => Some("HID KEY 00 51"),
            Self::YouTubeVolumeUp => Some("HID KEY 00 52"),
            Self::YouTubeSubtitles => Some("HID KEY 00 06"),
            Self::YouTubeSubtitlesSmaller => Some("HID KEY 00 2D"),
            Self::YouTubeSubtitlesLarger => Some("HID KEY 02 2E"),
            Self::YouTubeBeginning => Some("HID KEY 00 4A"),
            Self::YouTubeEnd => Some("HID KEY 00 4D"),
            Self::YouTubeSearch => Some("HID KEY 00 38"),
            Self::YouTubeHelp => Some("HID KEY 02 38"),
            Self::BrowserNewTab => Some("HID KEY 01 17"),
            Self::BrowserCloseTab => Some("HID KEY 01 1A"),
            Self::BrowserRestoreTab => Some("HID KEY 03 17"),
            Self::BrowserNextTab => Some("HID KEY 01 2B"),
            Self::BrowserPreviousTab => Some("HID KEY 03 2B"),
            Self::BrowserBack => Some("HID KEY 04 50"),
            Self::BrowserForward => Some("HID KEY 04 4F"),
            Self::BrowserRefresh => Some("HID KEY 00 3E"),
            Self::BrowserHardRefresh => Some("HID KEY 03 15"),
            Self::BrowserAddressBar => Some("HID KEY 01 0F"),
            Self::BrowserFind => Some("HID KEY 01 09"),
            Self::BrowserZoomIn => Some("HID KEY 01 2E"),
            Self::BrowserZoomOut => Some("HID KEY 01 2D"),
            Self::BrowserResetZoom => Some("HID KEY 01 27"),
            Self::BrowserFullscreen => Some("HID KEY 00 44"),
            Self::BrowserNewWindow => Some("HID KEY 01 11"),
            Self::BrowserDownloads => Some("HID KEY 01 0D"),
            Self::BrowserHistory => Some("HID KEY 01 0B"),
            Self::DesktopNextWindow => Some("HID KEY 04 2B"),
            Self::DesktopPreviousWindow => Some("HID KEY 06 2B"),
            Self::DesktopCloseWindow => Some("HID KEY 04 3D"),
            Self::DesktopTerminal => Some("HID KEY 05 17"),
            Self::DesktopLock => Some("HID KEY 08 0F"),
            Self::DesktopOverview => Some("HID KEY 08 00"),
            Self::DesktopMaximize => Some("HID KEY 08 52"),
            Self::DesktopRestore => Some("HID KEY 08 51"),
            Self::DesktopTileLeft => Some("HID KEY 08 50"),
            Self::DesktopTileRight => Some("HID KEY 08 4F"),
            Self::DesktopRun => Some("HID KEY 04 3B"),
            Self::DesktopFileManager => Some("HID KEY 08 08"),
            Self::DesktopShowDesktop => Some("HID KEY 08 07"),
            Self::EditCopy => Some("HID KEY 01 06"),
            Self::EditPaste => Some("HID KEY 01 19"),
            Self::EditCut => Some("HID KEY 01 1B"),
            Self::EditUndo => Some("HID KEY 01 1D"),
            Self::EditRedo => Some("HID KEY 03 1D"),
            Self::EditSelectAll => Some("HID KEY 01 04"),
            Self::EditSave => Some("HID KEY 01 16"),
            Self::EditOpen => Some("HID KEY 01 12"),
            Self::EditPrint => Some("HID KEY 01 13"),
            Self::LetterA => Some("HID KEY 00 04"),
            Self::LetterB => Some("HID KEY 00 05"),
            Self::LetterC => Some("HID KEY 00 06"),
            Self::LetterD => Some("HID KEY 00 07"),
            Self::LetterE => Some("HID KEY 00 08"),
            Self::LetterF => Some("HID KEY 00 09"),
            Self::LetterG => Some("HID KEY 00 0A"),
            Self::LetterH => Some("HID KEY 00 0B"),
            Self::LetterI => Some("HID KEY 00 0C"),
            Self::LetterJ => Some("HID KEY 00 0D"),
            Self::LetterK => Some("HID KEY 00 0E"),
            Self::LetterL => Some("HID KEY 00 0F"),
            Self::LetterM => Some("HID KEY 00 10"),
            Self::LetterN => Some("HID KEY 00 11"),
            Self::LetterO => Some("HID KEY 00 12"),
            Self::LetterP => Some("HID KEY 00 13"),
            Self::LetterQ => Some("HID KEY 00 14"),
            Self::LetterR => Some("HID KEY 00 15"),
            Self::LetterS => Some("HID KEY 00 16"),
            Self::LetterT => Some("HID KEY 00 17"),
            Self::LetterU => Some("HID KEY 00 18"),
            Self::LetterV => Some("HID KEY 00 19"),
            Self::LetterW => Some("HID KEY 00 1A"),
            Self::LetterX => Some("HID KEY 00 1B"),
            Self::LetterY => Some("HID KEY 00 1C"),
            Self::LetterZ => Some("HID KEY 00 1D"),
            Self::Minus => Some("HID KEY 00 2D"),
            Self::Equal => Some("HID KEY 00 2E"),
            Self::Plus => Some("HID KEY 02 2E"),
            Self::Comma => Some("HID KEY 00 36"),
            Self::Period => Some("HID KEY 00 37"),
            Self::Slash => Some("HID KEY 00 38"),
            Self::Question => Some("HID KEY 02 38"),
        }
    }
}

pub struct Modes {
    path: PathBuf,
    values: BTreeMap<String, bool>,
    writable: bool,
}

impl Modes {
    pub fn load(path: PathBuf) -> Self {
        let (values, writable) = match fs::read(&path) {
            Ok(data) => match serde_json::from_slice(&data) {
                Ok(values) => (values, true),
                Err(e) => {
                    eprintln!("Invalid key modes: {e}");
                    (BTreeMap::new(), false)
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (BTreeMap::new(), true),
            Err(e) => {
                eprintln!("Cannot read key modes: {e}");
                (BTreeMap::new(), false)
            }
        };

        Self {
            path,
            values,
            writable,
        }
    }

    pub fn get(&self, uid: &str) -> bool {
        self.values.get(uid).copied().unwrap_or(false)
    }

    pub fn toggle(&mut self, uid: &str) -> Result<bool, String> {
        if !self.writable {
            return Err("Key modes file cannot be updated".into());
        }

        if !crate::actions::valid_uid(uid) {
            return Err("Invalid controller UID".into());
        }

        let value = !self.get(uid);
        let mut next = self.values.clone();
        next.insert(uid.to_owned(), value);

        let temporary = self.path.with_extension("tmp");

        fs::write(
            &temporary,
            serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;

        fs::rename(&temporary, &self.path).map_err(|e| e.to_string())?;

        self.values = next;
        Ok(value)
    }
}
