// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The user's preferred languages, most preferred first, as the system lists them: macOS's
//! Language & Region list (`NSLocale.preferredLanguages`, BCP 47: "de-DE", "zh-Hans-CN"),
//! Windows' display languages (`GetUserPreferredUILanguages`: "pt-BR"), and on Linux gettext's
//! order: `LANGUAGE` (a colon list) before the locale of `LC_ALL`, `LC_MESSAGES` or `LANG`
//! ("pt_BR.UTF-8"), and nothing at all under the "C" or "POSIX" locale.

/// See the module text. Cheap: one system call (or a few environment variables).
pub fn preferred_languages() -> Vec<String> {
    os_languages()
}

#[cfg(target_os = "macos")]
fn os_languages() -> Vec<String> {
    let list = objc2_foundation::NSLocale::preferredLanguages();
    list.iter().map(|s| s.to_string()).collect()
}

#[cfg(windows)]
fn os_languages() -> Vec<String> {
    use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
    let (mut count, mut size) = (0u32, 0u32);
    // SAFETY: a null buffer asks for the size, written to `size`.
    let ok = unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            std::ptr::null_mut(),
            &mut size,
        )
    };
    if ok == 0 || size == 0 {
        return Vec::new();
    }
    let mut buf = vec![0u16; size as usize];
    // SAFETY: `buf` holds `size` UTF-16 units, as the first call asked.
    let ok = unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, buf.as_mut_ptr(), &mut size)
    };
    if ok == 0 {
        return Vec::new();
    }
    // NUL-separated, ending in two NULs.
    buf.split(|&c| c == 0)
        .filter(|s| !s.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

#[cfg(not(any(target_os = "macos", windows)))]
fn os_languages() -> Vec<String> {
    let var = |n: &str| std::env::var(n).ok().filter(|v| !v.is_empty());
    from_environment(
        var("LANGUAGE").as_deref(),
        var("LC_ALL").as_deref(),
        var("LC_MESSAGES").as_deref(),
        var("LANG").as_deref(),
    )
}

/// gettext's order over the four variables (see the module text).
#[cfg_attr(any(target_os = "macos", windows), allow(dead_code))]
fn from_environment(
    language: Option<&str>,
    lc_all: Option<&str>,
    lc_messages: Option<&str>,
    lang: Option<&str>,
) -> Vec<String> {
    let locale = lc_all.or(lc_messages).or(lang);
    let plain = |l: &str| {
        let base = l.split(['.', '@']).next().unwrap_or("");
        base.is_empty() || base == "C" || base == "POSIX"
    };
    match locale {
        Some(l) if plain(l) => return Vec::new(),
        None if language.is_none() => return Vec::new(),
        _ => {}
    }
    let mut out: Vec<String> = language
        .unwrap_or("")
        .split(':')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    out.extend(locale.map(str::to_string));
    out
}

#[cfg(test)]
mod tests {
    use super::from_environment;

    #[test]
    fn linux_follows_gettexts_order() {
        assert_eq!(
            from_environment(Some("pt_BR:en"), None, None, Some("de_DE.UTF-8")),
            ["pt_BR", "en", "de_DE.UTF-8"]
        );
        assert_eq!(
            from_environment(None, Some("ru_RU.UTF-8"), Some("fr_FR"), Some("de_DE")),
            ["ru_RU.UTF-8"]
        );
        assert_eq!(
            from_environment(None, None, Some("fr_FR.UTF-8"), Some("de_DE")),
            ["fr_FR.UTF-8"]
        );
        // The C locale turns LANGUAGE off.
        assert!(from_environment(Some("de"), None, None, Some("C.UTF-8")).is_empty());
        assert!(from_environment(None, None, None, None).is_empty());
    }

    #[test]
    fn this_system_answers_without_failing() {
        let list = super::preferred_languages();
        assert!(list.iter().all(|l| !l.is_empty()));
    }
}
