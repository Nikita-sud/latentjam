// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/AppSettings.kt (ThemeMode, StartPage, PageLayout, TrackColorMode, PageHeaderStyle,
// sort choices, queue length and variety rules), app/Appearance.kt, app/GroupSortOrders.kt,
// app/AlbumFolders.kt, and the settings half of app/LocalBackup.kt (LocalBackupSettings).

//! The phone's settings as a backup carries them, with every value written and read in the
//! phone's own text. The desktop applies the few it has ([`crate::DesktopSettings`]) and keeps the
//! rest beside its data, so a backup it writes gives them back to the phone unchanged.

use std::collections::BTreeSet;

use lj_library::{AlbumSort, SongSort, SongSortDirection};

use crate::eq_presets::CustomEqualizerPreset;
use crate::kt;

/// How the app picks between its light and dark palettes; written by its Kotlin name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

impl ThemeMode {
    pub const ALL: [ThemeMode; 3] = [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark];

    pub fn name(self) -> &'static str {
        match self {
            ThemeMode::System => "SYSTEM",
            ThemeMode::Light => "LIGHT",
            ThemeMode::Dark => "DARK",
        }
    }

    pub fn from_name(name: &str) -> Option<ThemeMode> {
        Self::ALL.into_iter().find(|m| m.name() == name)
    }
}

/// The browse page LatentJam opens on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StartPage {
    ForYou,
    Map,
    Playlists,
    Tracks,
    Albums,
    Artists,
    Genres,
    Folders,
    Statistics,
}

impl StartPage {
    pub const ALL: [StartPage; 9] = [
        StartPage::ForYou,
        StartPage::Map,
        StartPage::Playlists,
        StartPage::Tracks,
        StartPage::Albums,
        StartPage::Artists,
        StartPage::Genres,
        StartPage::Folders,
        StartPage::Statistics,
    ];

    pub fn persisted(self) -> &'static str {
        match self {
            StartPage::ForYou => "for_you",
            StartPage::Map => "map",
            StartPage::Playlists => "playlists",
            StartPage::Tracks => "tracks",
            StartPage::Albums => "albums",
            StartPage::Artists => "artists",
            StartPage::Genres => "genres",
            StartPage::Folders => "folders",
            StartPage::Statistics => "statistics",
        }
    }

    pub fn from_persisted(value: &str) -> Option<StartPage> {
        Self::ALL.into_iter().find(|p| p.persisted() == value)
    }

    fn bit(self) -> u16 {
        1 << (self as u16)
    }
}

/// The browse order and the pages switched off (`PageLayout`). Hidden pages keep their place.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PageLayout {
    pub order: Vec<StartPage>,
    hidden: u16,
}

impl Default for PageLayout {
    fn default() -> Self {
        PageLayout {
            order: StartPage::ALL.to_vec(),
            hidden: StartPage::Map.bit() | StartPage::Statistics.bit(),
        }
    }
}

const PAGE_LAYOUT_PREFIX: &str = "LJPL1|";
const MAX_PAGE_LAYOUT_CHARS: usize = 4_096;

impl PageLayout {
    pub fn new(order: Vec<StartPage>, hidden: &[StartPage]) -> PageLayout {
        PageLayout {
            order,
            hidden: hidden.iter().fold(0, |bits, p| bits | p.bit()),
        }
    }

    pub fn is_hidden(&self, page: StartPage) -> bool {
        self.hidden & page.bit() != 0
    }

    /// The hidden pages, in [`StartPage::ALL`] order.
    pub fn hidden_pages(&self) -> Vec<StartPage> {
        StartPage::ALL
            .into_iter()
            .filter(|p| self.is_hidden(*p))
            .collect()
    }

    /// Repairs duplicates, older partial orders, and an all-hidden layout (`normalized`).
    pub fn normalized(&self) -> PageLayout {
        let mut order: Vec<StartPage> = Vec::with_capacity(StartPage::ALL.len());
        for page in self.order.iter().chain(StartPage::ALL.iter()) {
            if !order.contains(page) {
                order.push(*page);
            }
        }
        let hidden = if order.iter().all(|p| self.is_hidden(*p)) {
            self.hidden & !StartPage::Tracks.bit()
        } else {
            self.hidden
        };
        PageLayout { order, hidden }
    }

    pub fn visible_pages(&self) -> Vec<StartPage> {
        let layout = self.normalized();
        layout
            .order
            .iter()
            .copied()
            .filter(|p| !layout.is_hidden(*p))
            .collect()
    }

    /// At least one browse page stays on (`withPageEnabled`).
    pub fn with_page_enabled(&self, page: StartPage, enabled: bool) -> PageLayout {
        let mut layout = self.normalized();
        if !enabled && layout.visible_pages() == [page] {
            return layout;
        }
        if enabled {
            layout.hidden &= !page.bit();
        } else {
            layout.hidden |= page.bit();
        }
        layout
    }

    /// `movePage`: by `offset` places, kept inside the list.
    pub fn move_page(&self, page: StartPage, offset: i32) -> PageLayout {
        let mut layout = self.normalized();
        let Some(from) = layout.order.iter().position(|p| *p == page) else {
            return layout;
        };
        let last = layout.order.len() as i64 - 1;
        let to = (from as i64 + i64::from(offset)).clamp(0, last) as usize;
        if from != to {
            let moved = layout.order.remove(from);
            layout.order.insert(to, moved);
        }
        layout
    }

    /// The preferred page when it is shown, else the first shown one (`resolveStartPage`).
    pub fn resolve_start_page(&self, preferred: StartPage) -> StartPage {
        let pages = self.visible_pages();
        if pages.contains(&preferred) {
            preferred
        } else {
            pages[0]
        }
    }

    /// `encodePageLayout`.
    pub fn encode(&self) -> String {
        let layout = self.normalized();
        let order: Vec<&str> = layout.order.iter().map(|p| p.persisted()).collect();
        let hidden: Vec<&str> = layout
            .order
            .iter()
            .filter(|p| layout.is_hidden(**p))
            .map(|p| p.persisted())
            .collect();
        format!(
            "{PAGE_LAYOUT_PREFIX}{}|{}",
            order.join(","),
            hidden.join(",")
        )
    }

    /// `decodePageLayout`: unknown page names are skipped; `None` for anything else malformed.
    pub fn decode(value: &str) -> Option<PageLayout> {
        if kt::longer16(value, MAX_PAGE_LAYOUT_CHARS) {
            return None;
        }
        let body = value.strip_prefix(PAGE_LAYOUT_PREFIX)?;
        let fields: Vec<&str> = body.split('|').collect();
        if fields.len() != 2 {
            return None;
        }
        let pages = |field: &str| -> Vec<StartPage> {
            field
                .split(',')
                .filter_map(StartPage::from_persisted)
                .collect()
        };
        let mut order: Vec<StartPage> = Vec::new();
        for page in pages(fields[0]) {
            if !order.contains(&page) {
                order.push(page);
            }
        }
        if order.is_empty() {
            return None;
        }
        let mut hidden = pages(fields[1]).iter().fold(0, |bits, p| bits | p.bit());
        let defaults = PageLayout::default();
        for page in StartPage::ALL {
            if defaults.is_hidden(page) && !order.contains(&page) {
                hidden |= page.bit();
            }
        }
        Some(PageLayout { order, hidden }.normalized())
    }
}

/// Where the player takes its accent colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrackColorMode {
    Dynamic,
    Smart,
    Theme,
    Custom,
}

impl TrackColorMode {
    pub const ALL: [TrackColorMode; 4] = [
        TrackColorMode::Dynamic,
        TrackColorMode::Smart,
        TrackColorMode::Theme,
        TrackColorMode::Custom,
    ];

    pub fn persisted(self) -> &'static str {
        match self {
            TrackColorMode::Dynamic => "dynamic",
            TrackColorMode::Smart => "smart",
            TrackColorMode::Theme => "theme",
            TrackColorMode::Custom => "custom",
        }
    }

    pub fn from_persisted(value: &str) -> Option<TrackColorMode> {
        Self::ALL.into_iter().find(|m| m.persisted() == value)
    }
}

/// How the browse header shows the pages around the current one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PageHeaderStyle {
    Dots,
    Neighbours,
    Tabs,
    Pills,
    Menu,
}

impl PageHeaderStyle {
    pub const ALL: [PageHeaderStyle; 5] = [
        PageHeaderStyle::Dots,
        PageHeaderStyle::Neighbours,
        PageHeaderStyle::Tabs,
        PageHeaderStyle::Pills,
        PageHeaderStyle::Menu,
    ];

    pub fn persisted(self) -> &'static str {
        match self {
            PageHeaderStyle::Dots => "dots",
            PageHeaderStyle::Neighbours => "neighbours",
            PageHeaderStyle::Tabs => "tabs",
            PageHeaderStyle::Pills => "pills",
            PageHeaderStyle::Menu => "menu",
        }
    }

    /// `pageHeaderStyleFromPersisted`: an unknown style is the default.
    pub fn from_persisted(value: &str) -> PageHeaderStyle {
        Self::ALL
            .into_iter()
            .find(|s| s.persisted() == value)
            .unwrap_or(PageHeaderStyle::Dots)
    }
}

/// How strongly the accent cloud colours the pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CloudStrength {
    Off,
    Soft,
    Normal,
    Vivid,
}

impl CloudStrength {
    pub const ALL: [CloudStrength; 4] = [
        CloudStrength::Off,
        CloudStrength::Soft,
        CloudStrength::Normal,
        CloudStrength::Vivid,
    ];

    pub fn persisted(self) -> &'static str {
        match self {
            CloudStrength::Off => "off",
            CloudStrength::Soft => "soft",
            CloudStrength::Normal => "normal",
            CloudStrength::Vivid => "vivid",
        }
    }
}

/// What fills the player behind the cover.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlayerBackground {
    Cloud,
    BlurredCover,
}

impl PlayerBackground {
    pub const ALL: [PlayerBackground; 2] =
        [PlayerBackground::Cloud, PlayerBackground::BlurredCover];

    pub fn persisted(self) -> &'static str {
        match self {
            PlayerBackground::Cloud => "cloud",
            PlayerBackground::BlurredCover => "cover",
        }
    }
}

/// One corner language for the whole app; the desktop's "round", "soft" and "sharp" shapes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShapeStyle {
    Round,
    Soft,
    Sharp,
}

impl ShapeStyle {
    pub const ALL: [ShapeStyle; 3] = [ShapeStyle::Round, ShapeStyle::Soft, ShapeStyle::Sharp];

    pub fn persisted(self) -> &'static str {
        match self {
            ShapeStyle::Round => "round",
            ShapeStyle::Soft => "soft",
            ShapeStyle::Sharp => "sharp",
        }
    }

    pub fn from_persisted(value: &str) -> Option<ShapeStyle> {
        Self::ALL.into_iter().find(|s| s.persisted() == value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MiniPlayerStyle {
    Card,
    Bar,
}

impl MiniPlayerStyle {
    pub const ALL: [MiniPlayerStyle; 2] = [MiniPlayerStyle::Card, MiniPlayerStyle::Bar];

    pub fn persisted(self) -> &'static str {
        match self {
            MiniPlayerStyle::Card => "card",
            MiniPlayerStyle::Bar => "bar",
        }
    }
}

/// The album grid's column counts besides 0 (the adaptive grid).
pub const ALBUM_COLUMN_CHOICES: [i32; 3] = [2, 3, 4];

/// The custom accent palette, as ARGB longs.
pub const CUSTOM_ACCENT_PALETTE: [i64; 10] = [
    0xFFD8343F, 0xFFE8613C, 0xFFE39B2D, 0xFFD9C23A, 0xFF5DBB63, 0xFF2FB4A6, 0xFF3E8EDE, 0xFF5B6CF0,
    0xFF8B5CF6, 0xFFD45AA8,
];

/// Everything about the look beyond theme and page layout (`Appearance`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Appearance {
    pub custom_accent: i64,
    pub pure_black: bool,
    pub cloud: CloudStrength,
    pub cloud_motion: bool,
    pub player_background: PlayerBackground,
    pub shape: ShapeStyle,
    pub mini_player: MiniPlayerStyle,
    pub left_handed: bool,
    pub album_columns: i32,
}

impl Default for Appearance {
    fn default() -> Self {
        Appearance {
            custom_accent: CUSTOM_ACCENT_PALETTE[0],
            pure_black: false,
            cloud: CloudStrength::Normal,
            cloud_motion: true,
            player_background: PlayerBackground::Cloud,
            shape: ShapeStyle::Round,
            mini_player: MiniPlayerStyle::Card,
            left_handed: false,
            album_columns: 0,
        }
    }
}

pub const APPEARANCE_PREFIX: &str = "LJAP1|";

impl Appearance {
    /// `encodeAppearance`.
    pub fn encode(&self) -> String {
        format!(
            "{APPEARANCE_PREFIX}accent={:x};black={};cloud={};motion={};player={};shape={};mini={};left={};albums={}",
            self.custom_accent,
            self.pure_black,
            self.cloud.persisted(),
            self.cloud_motion,
            self.player_background.persisted(),
            self.shape.persisted(),
            self.mini_player.persisted(),
            self.left_handed,
            self.album_columns,
        )
    }

    /// `decodeAppearance`: unknown keys and values fall back field by field.
    pub fn decode(value: &str) -> Appearance {
        let defaults = Appearance::default();
        let Some(body) = value.strip_prefix(APPEARANCE_PREFIX) else {
            return defaults;
        };
        // `toMap()`: a key given twice keeps its last value.
        let mut fields: Vec<(&str, &str)> = Vec::new();
        for pair in body.split(';') {
            if let Some(at) = pair.find('=').filter(|at| *at > 0) {
                let (key, value) = (&pair[..at], &pair[at + 1..]);
                fields.retain(|(k, _)| *k != key);
                fields.push((key, value));
            }
        }
        let get = |key: &str| fields.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
        let boolean =
            |key: &str, default: bool| get(key).and_then(kt::to_boolean_strict).unwrap_or(default);
        Appearance {
            custom_accent: get("accent")
                .and_then(kt::to_long_hex)
                .filter(|a| CUSTOM_ACCENT_PALETTE.contains(a))
                .unwrap_or(defaults.custom_accent),
            pure_black: boolean("black", defaults.pure_black),
            cloud: CloudStrength::ALL
                .into_iter()
                .find(|c| Some(c.persisted()) == get("cloud"))
                .unwrap_or(defaults.cloud),
            cloud_motion: boolean("motion", defaults.cloud_motion),
            player_background: PlayerBackground::ALL
                .into_iter()
                .find(|p| Some(p.persisted()) == get("player"))
                .unwrap_or(defaults.player_background),
            shape: ShapeStyle::ALL
                .into_iter()
                .find(|s| Some(s.persisted()) == get("shape"))
                .unwrap_or(defaults.shape),
            mini_player: MiniPlayerStyle::ALL
                .into_iter()
                .find(|m| Some(m.persisted()) == get("mini"))
                .unwrap_or(defaults.mini_player),
            left_handed: boolean("left", defaults.left_handed),
            album_columns: get("albums")
                .and_then(kt::to_int)
                .filter(|c| *c == 0 || ALBUM_COLUMN_CHOICES.contains(c))
                .unwrap_or(defaults.album_columns),
        }
    }

    /// What the app's own reader gives back unchanged: a palette accent and an offered column count.
    pub fn is_supported(&self) -> bool {
        Appearance::decode(&self.encode()) == *self
    }
}

/// A list's chosen order: the field and which way it runs (`SortChoice`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SortChoice<S> {
    pub sort: S,
    pub direction: SongSortDirection,
}

impl<S> SortChoice<S> {
    pub fn new(sort: S, direction: SongSortDirection) -> Self {
        SortChoice { sort, direction }
    }
}

fn direction_name(direction: SongSortDirection) -> &'static str {
    match direction {
        SongSortDirection::Ascending => "ascending",
        SongSortDirection::Descending => "descending",
    }
}

fn direction_constant(direction: SongSortDirection) -> &'static str {
    match direction {
        SongSortDirection::Ascending => "ASCENDING",
        SongSortDirection::Descending => "DESCENDING",
    }
}

pub fn song_sort_name(sort: SongSort) -> &'static str {
    match sort {
        SongSort::Title => "title",
        SongSort::Artist => "artist",
        SongSort::Recent => "recent",
        SongSort::Modified => "modified",
    }
}

pub fn album_sort_name(sort: AlbumSort) -> &'static str {
    match sort {
        AlbumSort::Title => "title",
        AlbumSort::Artist => "artist",
        AlbumSort::Year => "year",
        AlbumSort::Recent => "recent",
    }
}

/// `encodeSortChoice` for the Tracks order.
pub fn encode_song_sort(choice: SortChoice<SongSort>) -> String {
    format!(
        "{}:{}",
        song_sort_name(choice.sort),
        direction_name(choice.direction)
    )
}

/// `encodeSortChoice` for an album order.
pub fn encode_album_sort(choice: SortChoice<AlbumSort>) -> String {
    format!(
        "{}:{}",
        album_sort_name(choice.sort),
        direction_name(choice.direction)
    )
}

/// The one `field:direction` among `options` that `value` spells exactly: what the app's decoder
/// reads without repairing it. A repaired value is no value this format wrote.
fn strict_sort<S: Copy>(
    value: &str,
    options: &[S],
    encode: impl Fn(SortChoice<S>) -> String,
) -> Option<SortChoice<S>> {
    options.iter().find_map(|sort| {
        SongSortDirection::ALL.into_iter().find_map(|direction| {
            let choice = SortChoice::new(*sort, direction);
            (encode(choice) == value).then_some(choice)
        })
    })
}

pub fn strict_song_sort(value: &str) -> Option<SortChoice<SongSort>> {
    strict_sort(value, &SongSort::ALL, encode_song_sort)
}

pub fn strict_album_sort(value: &str) -> Option<SortChoice<AlbumSort>> {
    strict_sort(value, &AlbumSort::ALL, encode_album_sort)
}

pub fn strict_artist_album_sort(value: &str) -> Option<SortChoice<AlbumSort>> {
    strict_sort(value, &ARTIST_ALBUM_SORTS, encode_album_sort)
}

pub const DEFAULT_SONG_SORT: SortChoice<SongSort> = SortChoice {
    sort: SongSort::Title,
    direction: SongSortDirection::Ascending,
};
pub const DEFAULT_ALBUM_SORT: SortChoice<AlbumSort> = SortChoice {
    sort: AlbumSort::Title,
    direction: SongSortDirection::Ascending,
};
pub const DEFAULT_ARTIST_ALBUM_SORT: SortChoice<AlbumSort> = SortChoice {
    sort: AlbumSort::Year,
    direction: SongSortDirection::Descending,
};
/// What an artist's page can sort its albums by.
pub const ARTIST_ALBUM_SORTS: [AlbumSort; 2] = [AlbumSort::Year, AlbumSort::Title];

/// The Tracks order as a backup carries it (`inBackupForm`): "Date modified" is written as "Date
/// added" in the same direction, the nearest order 0.9.3 reads.
pub fn song_sort_in_backup_form(choice: SortChoice<SongSort>) -> SortChoice<SongSort> {
    if choice.sort == SongSort::Modified {
        SortChoice::new(SongSort::Recent, choice.direction)
    } else {
        choice
    }
}

/// The Artists, Genres and Folders pages' directions (`GroupSortOrders`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GroupSortOrders {
    pub artists: SongSortDirection,
    pub genres: SongSortDirection,
    pub folders: SongSortDirection,
}

impl Default for GroupSortOrders {
    fn default() -> Self {
        GroupSortOrders {
            artists: SongSortDirection::Ascending,
            genres: SongSortDirection::Ascending,
            folders: SongSortDirection::Ascending,
        }
    }
}

impl GroupSortOrders {
    /// `encodeGroupSortOrders`.
    pub fn encode(&self) -> String {
        [self.artists, self.genres, self.folders]
            .map(direction_constant)
            .join(",")
    }

    /// The value `encode` writes, and nothing else.
    pub fn strict(value: &str) -> Option<GroupSortOrders> {
        let parts: Vec<&str> = value.split(',').collect();
        if parts.len() != 3 {
            return None;
        }
        let direction = |name: &str| {
            SongSortDirection::ALL
                .into_iter()
                .find(|d| direction_constant(*d) == name)
        };
        Some(GroupSortOrders {
            artists: direction(parts[0])?,
            genres: direction(parts[1])?,
            folders: direction(parts[2])?,
        })
    }
}

pub const DEFAULT_SMART_QUEUE_LENGTH: i32 = 20;
pub const SMART_QUEUE_LENGTH_OPTIONS: [i32; 3] = [10, DEFAULT_SMART_QUEUE_LENGTH, 40];
/// Artist variety levels are indices 0..=4 (`ARTIST_VARIETY_PENALTIES`).
pub const ARTIST_VARIETY_LEVELS: i32 = 5;
pub const DEFAULT_ARTIST_VARIETY: i32 = 2;
/// `MAX_CROSSFADE_SECONDS` of the phone's playback core.
pub const MAX_CROSSFADE_SECONDS: i32 = 12;

/// `sanitizeSmartQueueLength`: the nearest option; between two, the default, then the smaller.
pub fn sanitize_smart_queue_length(value: i32) -> i32 {
    let mut options = SMART_QUEUE_LENGTH_OPTIONS;
    options.sort_by_key(|option| {
        (
            (i64::from(value) - i64::from(*option)).abs(),
            (option - DEFAULT_SMART_QUEUE_LENGTH).abs(),
            *option,
        )
    });
    options[0]
}

/// `sanitizeArtistVariety`.
pub fn sanitize_artist_variety(level: i32) -> i32 {
    level.clamp(0, ARTIST_VARIETY_LEVELS - 1)
}

/// The folders marked as albums, as one text of hex and commas (`AlbumFolders`).
pub mod album_folders {
    use std::collections::BTreeSet;

    use crate::kt;

    /// Some 2,000 folders at 60 characters of path.
    pub const MAX_STORED_CHARS: usize = 256 * 1024;

    /// `AlbumFolders.encode`: name order (UTF-16), and past `MAX_STORED_CHARS` the rest left out.
    pub fn encode(folders: &BTreeSet<String>) -> String {
        let mut sorted: Vec<&String> = folders.iter().collect();
        sorted.sort_by(|a, b| lj_library::kt::compare_utf16(a, b));
        let mut out = String::new();
        for folder in sorted {
            let encoded = kt::hex(folder);
            if out.len() + encoded.len() + 1 > MAX_STORED_CHARS {
                break;
            }
            if !out.is_empty() {
                out.push(',');
            }
            out.push_str(&encoded);
        }
        out
    }

    /// `AlbumFolders.decode`: a damaged entry, or one naming no volume and path, is left out alone.
    pub fn decode(value: &str) -> BTreeSet<String> {
        let mut folders = BTreeSet::new();
        for entry in value.split(',') {
            if entry.is_empty() {
                continue;
            }
            let Some(folder) = kt::payload_hex_decode(entry) else {
                continue;
            };
            if folder.contains(':') {
                folders.insert(folder);
            }
        }
        folders
    }
}

/// The settings a backup carries (`LocalBackupSettings`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupSettings {
    pub theme_mode: ThemeMode,
    pub start_page: StartPage,
    pub track_color_mode: TrackColorMode,
    pub smart_queue_length: i32,
    pub save_listening_history: bool,
    pub remember_searches: bool,
    /// v3 on.
    pub include_novelty_mixes: bool,
    /// v3 on.
    pub normalize_volume: bool,
    /// v3 on.
    pub crossfade_seconds: i32,
    /// v4 on.
    pub page_layout: PageLayout,
    /// v6 on.
    pub artist_variety: i32,
    /// v7 on (an interim v6 file may carry it).
    pub song_sort: SortChoice<SongSort>,
    pub album_sort: SortChoice<AlbumSort>,
    pub artist_album_sort: SortChoice<AlbumSort>,
    /// v8 on.
    pub group_sort_orders: GroupSortOrders,
    /// v11 on, with the "K" record.
    pub appearance: Appearance,
    pub page_header_style: PageHeaderStyle,
    /// One more key of the "K" record's list; `None` when the file does not say.
    pub smart_enabled: Option<bool>,
    pub learn_from_habits: Option<bool>,
    pub adaptive_crossfade: Option<bool>,
    /// The folders marked as albums; `None` when the file does not say.
    pub album_folders: Option<BTreeSet<String>>,
    /// The hand-set output levels, the player's own line; `None` when the file does not say.
    pub output_levels: Option<String>,
    /// The equalizer curves saved under the listener's names; `None` when the file does not say.
    pub custom_equalizer_presets: Option<Vec<CustomEqualizerPreset>>,
    /// How each playlist's page is ordered, by the playlist's id; `None` when the file does not
    /// say (a phone's up to 0.9.9).
    pub playlist_orders: Option<lj_library::PlaylistSortOrders>,
    /// The "K" record's `key=value` pairs this build does not know (a later phone's settings), as
    /// they were read: written back after the known ones, so a backup restored here and exported
    /// again gives them back. The phone skips a key it does not know.
    pub other_look_pairs: Vec<String>,
}

impl BackupSettings {
    /// The settings of a phone that was never changed: what the desktop writes for every value it
    /// has no state for until a phone's backup was restored here.
    pub fn phone_defaults() -> BackupSettings {
        BackupSettings {
            theme_mode: ThemeMode::System,
            start_page: StartPage::Tracks,
            track_color_mode: TrackColorMode::Dynamic,
            smart_queue_length: DEFAULT_SMART_QUEUE_LENGTH,
            save_listening_history: true,
            remember_searches: true,
            include_novelty_mixes: false,
            normalize_volume: false,
            crossfade_seconds: 0,
            page_layout: PageLayout::default(),
            artist_variety: DEFAULT_ARTIST_VARIETY,
            song_sort: DEFAULT_SONG_SORT,
            album_sort: DEFAULT_ALBUM_SORT,
            artist_album_sort: DEFAULT_ARTIST_ALBUM_SORT,
            group_sort_orders: GroupSortOrders::default(),
            appearance: Appearance::default(),
            page_header_style: PageHeaderStyle::Dots,
            smart_enabled: None,
            learn_from_habits: None,
            adaptive_crossfade: None,
            album_folders: None,
            output_levels: None,
            custom_equalizer_presets: None,
            playlist_orders: None,
            other_look_pairs: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_lengths_snap_to_the_nearest_option() {
        assert_eq!(sanitize_smart_queue_length(15), 20);
        assert_eq!(sanitize_smart_queue_length(30), 20);
        assert_eq!(sanitize_smart_queue_length(i32::MIN), 10);
        assert_eq!(sanitize_smart_queue_length(i32::MAX), 40);
        assert_eq!(sanitize_smart_queue_length(41), 40);
    }

    #[test]
    fn the_default_layout_round_trips() {
        let layout = PageLayout::default();
        assert_eq!(
            layout.encode(),
            "LJPL1|for_you,map,playlists,tracks,albums,artists,genres,folders,statistics|map,statistics"
        );
        assert_eq!(PageLayout::decode(&layout.encode()), Some(layout));
        assert_eq!(PageLayout::decode("LJPL1|tracks"), None);
        assert_eq!(PageLayout::decode("LJPL1|nope|"), None);
    }

    #[test]
    fn the_default_look_encodes_as_the_phone_writes_it() {
        assert_eq!(
            Appearance::default().encode(),
            "LJAP1|accent=ffd8343f;black=false;cloud=normal;motion=true;player=cloud;shape=round;mini=card;left=false;albums=0"
        );
        assert!(!Appearance {
            album_columns: 7,
            ..Appearance::default()
        }
        .is_supported());
    }
}
