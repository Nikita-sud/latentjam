// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Which system face draws the scripts Roboto does not have: Japanese, Chinese, Korean,
//! Devanagari, Arabic and Hebrew, one family each, chosen per platform, and for Han by the
//! window's language.
//!
//! cosmic-text's own fallback (`PlatformFallback`) names one family per script and accepts a
//! face of it only at exactly the weight asked for. On macOS its Han family, PingFang SC, is a
//! download most Macs do not have, and Hiragino Sans has no face at every weight: the Han of a
//! Japanese line then came from whatever face had the glyph at that weight (Arial Unicode MS,
//! Apple SD Gothic Neo, Hiragino Sans GB), the kana beside it from Hiragino Sans, in sizes and
//! strokes that did not match. Its Arabic family there, Geeza Pro, has only Regular and Bold: a
//! label of a weight between them was drawn by some other, far thinner face. Here each script gets one installed family, registered under a
//! name of its own at every weight from 100 to 900, each weight drawn by the family's nearest
//! face (the CSS rule), so a line's ideographs and kana come from one face.

use std::borrow::Cow;
use std::sync::Mutex;

use cosmic_text::fontdb::{self, FaceInfo, Language, Stretch, Style, Weight};
use cosmic_text::{Fallback, FontSystem, PlatformFallback};
use unicode_script::Script;

use crate::i18n::Lang;

/// A script group with its own family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Japanese,
    Chinese,
    Korean,
    Devanagari,
    Arabic,
    Hebrew,
}

impl Group {
    const ALL: [Group; 6] = [
        Group::Japanese,
        Group::Chinese,
        Group::Korean,
        Group::Devanagari,
        Group::Arabic,
        Group::Hebrew,
    ];

    /// The name the chosen family is registered under.
    pub const fn alias(self) -> &'static str {
        match self {
            Group::Japanese => "LatentJam Japanese",
            Group::Chinese => "LatentJam Chinese",
            Group::Korean => "LatentJam Korean",
            Group::Devanagari => "LatentJam Devanagari",
            Group::Arabic => "LatentJam Arabic",
            Group::Hebrew => "LatentJam Hebrew",
        }
    }

    /// The families tried, first installed wins: each the platform's own interface family for
    /// the script, with every weight the window uses or a near one.
    fn candidates(self) -> &'static [&'static str] {
        #[cfg(target_os = "macos")]
        {
            match self {
                Group::Japanese => &["Hiragino Sans"],
                // PingFang SC is a download on many Macs; Hiragino Sans GB (macOS's Chinese
                // face before PingFang) and Heiti SC are installed.
                Group::Chinese => &["PingFang SC", "Hiragino Sans GB", "Heiti SC"],
                Group::Korean => &["Apple SD Gothic Neo"],
                Group::Devanagari => &["Kohinoor Devanagari"],
                // The system's own interface faces, of every weight; then what it had before.
                Group::Arabic => &[".SF Arabic", "Geeza Pro"],
                Group::Hebrew => &[".SF Hebrew", "Arial Hebrew", "Arial"],
            }
        }
        #[cfg(windows)]
        {
            match self {
                Group::Japanese => &["Yu Gothic UI"],
                Group::Chinese => &["Microsoft YaHei UI"],
                Group::Korean => &["Malgun Gothic"],
                Group::Devanagari => &["Nirmala UI"],
                Group::Arabic | Group::Hebrew => &["Segoe UI"],
            }
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            match self {
                Group::Japanese => &["Noto Sans CJK JP"],
                Group::Chinese => &["Noto Sans CJK SC"],
                Group::Korean => &["Noto Sans CJK KR"],
                Group::Devanagari => &["Noto Sans Devanagari"],
                Group::Arabic => &["Noto Sans Arabic", "DejaVu Sans"],
                Group::Hebrew => &["Noto Sans Hebrew", "DejaVu Sans"],
            }
        }
    }
}

/// The group whose face draws Han (ideographs common to Chinese, Japanese and Korean, drawn
/// differently by each): the window's language when it writes Han, else the first of the
/// computer's languages that does (`system`: BCP 47 tags, most preferred first), else Chinese.
pub fn han_group(window: Lang, system: &[String]) -> Group {
    match window {
        Lang::Ja => return Group::Japanese,
        Lang::Zh => return Group::Chinese,
        Lang::Ko => return Group::Korean,
        _ => {}
    }
    system
        .iter()
        .find_map(|tag| {
            let primary = tag.split(['-', '_']).next().unwrap_or("");
            match primary.to_ascii_lowercase().as_str() {
                "ja" => Some(Group::Japanese),
                "zh" => Some(Group::Chinese),
                "ko" => Some(Group::Korean),
                _ => None,
            }
        })
        .unwrap_or(Group::Chinese)
}

/// The fallback order: a script of a group goes to that group's family, Han to the chosen
/// group's then the other two CJK families (a face that lacks an ideograph hands it to a face of
/// the same kind before anything else); every other script as cosmic-text has it.
struct ScriptFaces {
    han: Vec<&'static str>,
    kana: Vec<&'static str>,
    hangul: Vec<&'static str>,
    bopomofo: Vec<&'static str>,
    devanagari: Vec<&'static str>,
    arabic: Vec<&'static str>,
    hebrew: Vec<&'static str>,
}

impl Fallback for ScriptFaces {
    fn common_fallback(&self) -> &[&'static str] {
        PlatformFallback.common_fallback()
    }

    fn forbidden_fallback(&self) -> &[&'static str] {
        PlatformFallback.forbidden_fallback()
    }

    fn script_fallback(&self, script: Script, locale: &str) -> &[&'static str] {
        let ours = match script {
            Script::Han => &self.han,
            Script::Hiragana | Script::Katakana => &self.kana,
            Script::Hangul => &self.hangul,
            Script::Bopomofo => &self.bopomofo,
            Script::Devanagari => &self.devanagari,
            Script::Arabic => &self.arabic,
            Script::Hebrew => &self.hebrew,
            _ => return PlatformFallback.script_fallback(script, locale),
        };
        if ours.is_empty() {
            PlatformFallback.script_fallback(script, locale)
        } else {
            ours
        }
    }
}

/// The weight CSS picks among `available` for `want` (CSS Fonts 4, "font-weight" matching).
fn nearest_weight(want: u16, available: &[u16]) -> Option<u16> {
    if available.contains(&want) {
        return Some(want);
    }
    let mut up: Vec<u16> = available.iter().copied().filter(|&w| w > want).collect();
    let mut down: Vec<u16> = available.iter().copied().filter(|&w| w < want).collect();
    up.sort_unstable();
    down.sort_unstable_by(|a, b| b.cmp(a));
    let first = |v: &[u16]| v.first().copied();
    if (400..=500).contains(&want) {
        // Heavier up to 500, then lighter, then heavier past 500.
        up.iter()
            .copied()
            .find(|&w| w <= 500)
            .or_else(|| first(&down))
            .or_else(|| first(&up))
    } else if want < 400 {
        first(&down).or_else(|| first(&up))
    } else {
        first(&up).or_else(|| first(&down))
    }
}

/// Registers `group`'s first installed family under its alias, at every weight from 100 to
/// 900; the family's name, or `None` when none is installed. Upright faces of normal width only.
/// Registering again does nothing.
fn register(db: &mut fontdb::Database, group: Group) -> Option<&'static str> {
    let has = |f: &FaceInfo, name: &str| f.families.iter().any(|(n, _)| n == name);
    let plain = |f: &FaceInfo| f.style == Style::Normal && f.stretch == Stretch::Normal;
    let family = *group
        .candidates()
        .iter()
        .find(|name| db.faces().any(|f| has(f, name) && plain(f)))?;
    if db.faces().any(|f| has(f, group.alias())) {
        return Some(family);
    }
    let faces: Vec<FaceInfo> = db
        .faces()
        .filter(|f| has(f, family) && plain(f))
        .cloned()
        .collect();
    let weights: Vec<u16> = faces.iter().map(|f| f.weight.0).collect();
    for want in (100..=900).step_by(100) {
        let Some(w) = nearest_weight(want, &weights) else {
            continue;
        };
        let Some(face) = faces.iter().find(|f| f.weight.0 == w) else {
            continue;
        };
        let mut alias = face.clone();
        alias.families = vec![(group.alias().to_string(), Language::English_UnitedStates)];
        alias.weight = Weight(want);
        alias.monospaced = false;
        db.push_face_info(alias);
    }
    Some(family)
}

/// `system` rebuilt over the same faces (and so the same face ids) with the script families,
/// Han drawn by `han`'s first. The chosen family per group, `None` where none is installed.
pub fn with_script_faces(
    system: FontSystem,
    han: Group,
) -> (FontSystem, [Option<&'static str>; 6]) {
    let (locale, mut db) = system.into_locale_and_db();
    let chosen = Group::ALL.map(|g| register(&mut db, g));
    let alias = |g: Group| {
        let i = Group::ALL.iter().position(|&x| x == g).unwrap_or(0);
        chosen[i].map(|_| g.alias())
    };
    let mut order = vec![han];
    order.extend(
        [Group::Japanese, Group::Chinese, Group::Korean]
            .into_iter()
            .filter(|&g| g != han),
    );
    let faces = ScriptFaces {
        han: order.into_iter().filter_map(alias).collect(),
        kana: alias(Group::Japanese).into_iter().collect(),
        hangul: alias(Group::Korean).into_iter().collect(),
        bopomofo: alias(Group::Chinese).into_iter().collect(),
        devanagari: alias(Group::Devanagari).into_iter().collect(),
        arabic: alias(Group::Arabic).into_iter().collect(),
        hebrew: alias(Group::Hebrew).into_iter().collect(),
    };
    (
        FontSystem::new_with_locale_and_db_and_fallback(locale, db, faces),
        chosen,
    )
}

/// The Han group the shared font system was last set up for.
static INSTALLED: Mutex<Option<Group>> = Mutex::new(None);

/// Sets iced's font system up for the window's language (at start and whenever the language
/// changes): the script families, Han by [`han_group`]. Nothing to do when Han's group is
/// unchanged. Text already laid out is laid out again in the next view.
pub fn install(window: Lang, system_languages: &[String]) {
    let han = han_group(window, system_languages);
    let mut installed = INSTALLED.lock().unwrap_or_else(|e| e.into_inner());
    if *installed == Some(han) {
        return;
    }
    let mut shared = iced::advanced::graphics::text::font_system()
        .write()
        .expect("font system");
    let raw = shared.raw();
    let placeholder = FontSystem::new_with_locale_and_db_and_fallback(
        String::new(),
        fontdb::Database::new(),
        PlatformFallback,
    );
    let (rebuilt, _) = with_script_faces(std::mem::replace(raw, placeholder), han);
    *raw = rebuilt;
    // The faces are others, which only a loaded font tells iced: an empty one adds no face.
    shared.load_font(Cow::Owned(Vec::new()));
    *installed = Some(han);
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmic_text::{Attrs, Buffer, Family, Metrics, Shaping};

    #[test]
    fn weights_are_matched_as_css_matches_them() {
        // Hiragino Sans GB on macOS: W3 and W6.
        assert_eq!(nearest_weight(400, &[300, 600]), Some(300));
        assert_eq!(nearest_weight(500, &[300, 600]), Some(300));
        assert_eq!(nearest_weight(600, &[300, 600]), Some(600));
        assert_eq!(nearest_weight(700, &[300, 600]), Some(600));
        assert_eq!(nearest_weight(200, &[300, 600]), Some(300));
        // Yu Gothic UI on Windows: 300, 350, 400, 600, 700.
        assert_eq!(nearest_weight(500, &[300, 350, 400, 600, 700]), Some(400));
        assert_eq!(nearest_weight(400, &[500, 700]), Some(500));
        assert_eq!(nearest_weight(450, &[400, 500]), Some(500));
        assert_eq!(nearest_weight(400, &[]), None);
    }

    #[test]
    fn han_follows_the_window_then_the_computer() {
        let none: Vec<String> = Vec::new();
        assert_eq!(han_group(Lang::Ja, &none), Group::Japanese);
        assert_eq!(han_group(Lang::Ko, &["zh-Hans".into()]), Group::Korean);
        assert_eq!(han_group(Lang::En, &none), Group::Chinese);
        let langs: Vec<String> = vec!["en-NL".into(), "ja-JP".into(), "zh-Hans".into()];
        assert_eq!(han_group(Lang::De, &langs), Group::Japanese);
        assert_eq!(han_group(Lang::En, &["ko_KR".into()]), Group::Korean);
    }

    #[test]
    fn text_is_laid_out_again_when_han_gets_another_face() {
        let version = || {
            let shared = iced::advanced::graphics::text::font_system();
            shared.read().expect("font system").version()
        };
        // One of the two is not what was installed before.
        let before = version();
        install(Lang::Ja, &[]);
        install(Lang::Zh, &[]);
        assert_ne!(version(), before);
    }

    /// The faces each glyph of `text` is drawn with, by script of the glyph's first character.
    fn faces_of(system: &mut FontSystem, text: &str, weight: u16) -> Vec<(char, String)> {
        let mut buffer = Buffer::new(system, Metrics::new(14.0, 20.0));
        let attrs = Attrs::new()
            .family(Family::Name(crate::theme::FAMILY))
            .weight(Weight(weight));
        buffer.set_text(system, text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(system, false);
        let mut out = Vec::new();
        for run in buffer.layout_runs() {
            for g in run.glyphs {
                let c = run.text[g.start..g.end].chars().next().unwrap_or(' ');
                let face = system.db().face(g.font_id).expect("face");
                out.push((c, face.families[0].0.clone()));
            }
        }
        out
    }

    #[test]
    fn a_line_in_each_script_is_drawn_with_one_face() {
        let mut system = FontSystem::new();
        system.db_mut().load_font_data(crate::ROBOTO.to_vec());
        let lines: [(Group, Lang, &[&str]); 6] = [
            (
                Group::Japanese,
                Lang::Ja,
                &[
                    "続きから再生",
                    "しばらく聴いていない曲",
                    "最近よく聴く：夜の電車",
                ],
            ),
            (
                Group::Chinese,
                Lang::Zh,
                &["继续播放", "最近常听的歌曲", "音乐库"],
            ),
            (Group::Korean, Lang::Ko, &["음악 라이브러리", "다시 듣기"]),
            (Group::Devanagari, Lang::Hi, &["हाल ही में सुना", "लाइब्रेरी"]),
            (
                Group::Arabic,
                Lang::Ar,
                &["الخصوصية والبيانات", "مسح", "لم تُشغَّل قط", "الاستماع"],
            ),
            (Group::Hebrew, Lang::He, &["ספרייה", "רשימות השמעה"]),
        ];
        let mut checked = 0;
        for (group, lang, texts) in lines {
            let han = han_group(lang, &[]);
            let (rebuilt, chosen) = with_script_faces(system, han);
            system = rebuilt;
            let i = Group::ALL.iter().position(|&g| g == group).unwrap();
            if chosen[i].is_none() {
                // This computer has none of the group's families (a bare Linux runner).
                continue;
            }
            for text in texts {
                for weight in [400, 500, 600] {
                    let faces = faces_of(&mut system, text, weight);
                    let script_faces: Vec<&String> = faces
                        .iter()
                        .filter(|(c, _)| !c.is_ascii() && !c.is_whitespace())
                        .map(|(_, f)| f)
                        .collect();
                    assert!(!script_faces.is_empty(), "{text}");
                    assert!(
                        script_faces.iter().all(|f| *f == group.alias()),
                        "{text} at {weight}: {faces:?}"
                    );
                    checked += 1;
                }
            }
        }
        // A Latin title keeps Roboto, and Han in an English window still comes from a CJK face.
        let (mut system, chosen) = with_script_faces(system, Group::Chinese);
        let faces = faces_of(&mut system, "Night Train 夜の電車", 400);
        assert!(faces
            .iter()
            .filter(|(c, _)| c.is_ascii_alphabetic())
            .all(|(_, f)| f == crate::theme::FAMILY));
        if chosen.iter().take(3).any(Option::is_some) {
            assert!(faces
                .iter()
                .filter(|(c, _)| !c.is_ascii())
                .all(|(_, f)| f.starts_with("LatentJam ")));
        }
        eprintln!("{checked} lines checked; families {chosen:?}");
    }
}
