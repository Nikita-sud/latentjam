// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TextRepairTest.kt

use lj_tags::id3_text;
use lj_tags::text_repair::TextRepair;

// ---------------------------------------------------------------- repair()

#[test]
fn repairs_latin1_decoded_mojibake() {
    assert_eq!("üß", TextRepair::repair("Ã¼ÃŸ"));
    assert_eq!("Mötley Crüe", TextRepair::repair("MÃ¶tley CrÃ¼e"));
    // 0xB6 is a plain Latin-1 char, not a cp1252 special: direct byte mapping.
    assert_eq!("ö", TextRepair::repair("Ã¶"));
    // The same target byte (0x9F) as a raw C1 control character, the way a
    // strict Latin-1 decoder (rather than cp1252) emits it — repairs the
    // same as the cp1252-special spelling exercised below.
    assert_eq!("ß", TextRepair::repair("Ã\u{9F}"));
}

#[test]
fn repairs_cp1252_special_characters() {
    assert_eq!("’", TextRepair::repair("â€™"));
    assert_eq!("Сплин", TextRepair::repair("Ð¡Ð¿Ð»Ð¸Ð½"));
}

#[test]
fn leaves_correctly_encoded_text_unchanged() {
    for text in ["Café", "Müller", "Сплин", "東京", "🎵", "Plain ASCII", ""] {
        assert_eq!(text, TextRepair::repair(text));
    }
}

#[test]
fn leaves_invalid_mojibake_candidates_unchanged() {
    assert_eq!("Ã", TextRepair::repair("Ã"));
    // A following en dash alone is not a valid UTF-8 continuation byte.
    assert_eq!("Ã©–", TextRepair::repair("Ã©–"));
    // ï's byte is a 3-byte UTF-8 lead with no continuation bytes after it.
    assert_eq!("naïve Ã", TextRepair::repair("naïve Ã"));
}

#[test]
fn repairs_double_encoded_text_in_at_most_two_passes() {
    assert_eq!("ü", TextRepair::repair("ÃƒÂ¼"));
}

#[test]
fn repairs_mojibake_emoji() {
    assert_eq!("🎵", TextRepair::repair("ðŸŽµ"));
}

#[test]
fn repairs_windows1250_decoded_mojibake() {
    // Android 16's MediaStore read these UTF-8 bytes as Windows-1250 (issue #7).
    assert_eq!("Grüße", TextRepair::repair("GrĂĽĂźe"));
    assert_eq!("Mötley Crüe", TextRepair::repair("MĂ¶tley CrĂĽe"));
    assert_eq!("Björk", TextRepair::repair("BjĂ¶rk"));
    assert_eq!("Сплин", TextRepair::repair("ĐˇĐżĐ»Đ¸Đ˝"));
    assert_eq!("東京", TextRepair::repair("ćť±äş¬"));
}

#[test]
fn repairs_windows1251_decoded_mojibake() {
    assert_eq!("Grüße", TextRepair::repair("GrГјГџe"));
    assert_eq!("Mötley Crüe", TextRepair::repair("MГ¶tley CrГјe"));
    assert_eq!("Сплин", TextRepair::repair("РЎРїР»РёРЅ"));
    assert_eq!("東京", TextRepair::repair("жќ±дє¬"));
}

#[test]
fn leaves_central_european_names_unchanged() {
    let names = [
        "Dvořák",
        "Łódź",
        "Žluťoučký kůň",
        "Kővári",
        "Cărăbuș",
        "Ștefan",
        "Ştefan",
        "Grüße",
        "Mötley Crüe",
        "Ábel Ősz",
        "Čeněk",
        "Źdźbło",
    ];
    for text in names {
        assert_eq!(text, TextRepair::repair(text));
    }
}

#[test]
fn leaves_cyrillic_names_unchanged() {
    let names = [
        "Сплин",
        "Земфира",
        "Віктор Павлік",
        "Ляпис Трубецкой",
        "Бі-2",
        "Ђорђе",
        "Љубав",
        "Їжак",
        "Ў лесе",
        "Ґалаґан",
        "Ёлка",
    ];
    for text in names {
        assert_eq!(text, TextRepair::repair(text));
    }
}

#[test]
fn leaves_short_cyrillic_words_unchanged() {
    // Each of these is, byte for byte, a valid UTF-8 pair once mapped back through
    // Windows-1251 ("Ні" would become "ͳ", "Ві" "³", "Её" "Ÿ"); none is mojibake.
    for text in ["Ві", "Ні", "Ті", "Её", "Ёж", "ВЁ", "ВІ", "Я…", "Т»"] {
        assert_eq!(text, TextRepair::repair(text));
    }
}

#[test]
fn a_repaired_short_word_is_not_repaired_again() {
    // "Ні" read as Windows-1251 is repaired; the second pass must not then turn the
    // genuine "Ні" into "ͳ".
    assert_eq!("Ні", TextRepair::repair("РќС–"));
}

#[test]
fn a_lone_two_byte_letter_without_latin_context_stays_as_read() {
    // The accepted trade-off of the short-word guards: "Я" read as Windows-1251 is one
    // two-byte pair standing as a word of its own, the same shape as the genuine words
    // above, so it is left alone, with or without a number beside it.
    assert_eq!("РЇ", TextRepair::repair("РЇ"));
    assert_eq!("РЇ 2", TextRepair::repair("РЇ 2"));
}

#[test]
fn leaves_standalone_short_words_unchanged_whatever_surrounds_them() {
    // "Ні 2" maps back through Windows-1251 to "ͳ 2": one pair, but a word of its own.
    let words = [
        "Ні",
        "Ні 2",
        "Ні (Live)",
        "Ті",
        "Ві",
        "Її",
        "Бі-2",
        "Ві 2",
        "Ті (Remix)",
    ];
    for text in words {
        assert_eq!(text, TextRepair::repair(text));
    }
}

#[test]
fn repeated_standalone_short_words_stay_as_written() {
    // Two or three such words are no more mojibake than one: "Ні, Ні" must not read "ͳ, ͳ".
    for text in ["Ні, Ні", "Ві-Ві", "Её, Её", "Ні! Ні! Ні!"] {
        assert_eq!(text, TextRepair::repair(text));
    }
}

#[test]
fn mojibake_of_one_letter_words_each_apart_is_the_price_and_stays_as_read() {
    // "Я и Я" read as Windows-1251: every sequence stands alone, the shape of the genuine words above.
    assert_eq!("РЇ Рё РЇ", TextRepair::repair("РЇ Рё РЇ"));
}

#[test]
fn a_single_pair_inside_a_latin_word_still_repairs() {
    assert_eq!("Müller", TextRepair::repair("MГјller"));
    assert_eq!("Müller", TextRepair::repair("MĂĽller"));
    assert_eq!("Grüße", TextRepair::repair("GrĂĽĂźe"));
    assert_eq!("Grüße", TextRepair::repair("GrГјГџe"));
}

#[test]
fn leaves_all_caps_central_european_and_turkish_names_unchanged() {
    // Each maps back to valid UTF-8 through Windows-1250: a capital pair such as "ÓŁ" is the
    // bytes D3 A3, which spell "ӣ" ("PÓŁNOC" would read "PӣNOC", "KÖŞE" "K֪E").
    let names = [
        "PÓŁNOC",
        "RÓŻNI WYKONAWCY",
        "KSIĘŻYC",
        "MŮŽE",
        "TĚŽKEJ POKONDR",
        "KÖŞE",
        "MÜŞFIK KENTER",
        "ÎŞI FACE LOC",
        "Północ",
        "Różni wykonawcy",
        "Księżyc",
        "Může",
        "Těžkej Pokondr",
        "Köşe",
        "Müşfik Kenter",
        "Îşi face loc",
    ];
    for text in names {
        assert_eq!(text, TextRepair::repair(text));
    }
}

#[test]
fn leaves_caps_names_that_spell_utf8_in_cp1252_unchanged() {
    // The same shape through cp1252 itself: "ÉŠ" is C9 8A, so "SEPÉŠI" would read "SEPɊI".
    let names = [
        "RADEK POSPÍŠIL",
        "MATÚŠ",
        "ÚŽAS",
        "PETR SEPÉŠI",
        "Radek Pospíšil",
        "Matúš",
        "Úžas",
        "Petr Sepéši",
    ];
    for text in names {
        assert_eq!(text, TextRepair::repair(text));
    }
}

#[test]
fn repairs_title_case_words_that_end_in_an_accented_letter_before_a_space_or_a_mark() {
    // A capital and one accented letter, then a no-break space or a closing mark, is how these everyday words
    // read when mis-decoded. A rule that took that shape for correct text left them mangled.
    assert_eq!("Là-bas", TextRepair::repair("LÃ\u{A0}-bas"));
    assert_eq!("Anh Là Của Em", TextRepair::repair("Anh LÃ\u{A0} Cá»§a Em"));
    assert_eq!("NAŠ DOM", TextRepair::repair("NAĹ\u{A0} DOM"));
    assert_eq!("JUŻ", TextRepair::repair("JUĹ»"));
}

#[test]
fn leaves_words_that_spell_a_three_byte_character_unchanged() {
    // "éšť" is the Windows-1250 bytes E9 9A 9D, which spell "隝": "Déšť" would read "D隝".
    for text in ["Déšť", "déšť", "Ještě déšť"] {
        assert_eq!(text, TextRepair::repair(text));
    }
}

#[test]
fn repairs_mojibake_of_caps_names_through_each_codepage() {
    assert_eq!("PÓŁNOC", TextRepair::repair("PÃ“Å\u{81}NOC"));
    assert_eq!("PÓŁNOC", TextRepair::repair("PĂ“Ĺ\u{81}NOC"));
    assert_eq!("KÖŞE", TextRepair::repair("KÃ–ÅžE"));
    assert_eq!("Północ", TextRepair::repair("PГіЕ‚noc"));
}

#[test]
fn repairs_uppercase_cp1252_mojibake_of_latin_letters() {
    // "Ê" is C3 8A, read through cp1252 as "Ã" + "Š": two capitals, but led by Ã, Ä or Å,
    // which is how cp1252 spells the lead byte of every Latin-1 and Latin Extended-A letter.
    assert_eq!("FÊTE", TextRepair::repair("F\u{C3}\u{160}TE"));
    assert_eq!("ÎLE", TextRepair::repair("\u{C3}\u{17D}LE"));
    assert_eq!("STRAßE", TextRepair::repair("STRA\u{C3}\u{178}E"));
    assert_eq!("ČESKÁ", TextRepair::repair("\u{C4}\u{152}ESK\u{C3}\u{81}"));
    assert_eq!("KRĒSLA", TextRepair::repair("KR\u{C4}\u{2019}SLA"));
    assert_eq!("ENDŌ", TextRepair::repair("END\u{C5}\u{152}"));
}

#[test]
fn the_latin_lead_exemption_is_cp1252_only() {
    // Through Windows-1250 "ĂŞ" is C3 AA, "ê": genuine Romanian "PĂŞUNE" must not read "PêUNE".
    for text in ["PĂŞUNE", "Păşune"] {
        assert_eq!(text, TextRepair::repair(text));
    }
}

#[test]
fn a_second_pass_uses_only_the_codepage_of_the_first() {
    // cp1252 repairs these; a second pass through another codepage would garble the result
    // again ("PӣNOC", "RӯNI WYKONAWCY", and the known short-word shape "ͳ (Live)").
    assert_eq!("PÓŁNOC", TextRepair::repair("PÃ“Å\u{81}NOC"));
    assert_eq!("RÓŻNI WYKONAWCY", TextRepair::repair("RÃ“Å»NI WYKONAWCY"));
    assert_eq!("Ні (Live)", TextRepair::repair("Ð\u{9D}Ñ– (Live)"));
}

#[test]
fn repairs_undefined_bytes_that_arrive_as_their_c1_control() {
    // Ł is C5 81, Ő C5 90 and Ř C5 98; Windows-1250 defines none of 81, 90, 98 and
    // Windows-1251 not 98, so a lenient decoder hands them over as U+0081, U+0090, U+0098.
    assert_eq!("Łódź", TextRepair::repair("Ĺ\u{81}ĂłdĹş"));
    assert_eq!("ŁÓDŹ", TextRepair::repair("Ĺ\u{81}Ă“DĹą"));
    assert_eq!("Ősz", TextRepair::repair("Ĺ\u{90}sz"));
    assert_eq!("Řeka", TextRepair::repair("Ĺ\u{98}eka"));
    assert_eq!("Řeka", TextRepair::repair("Е\u{98}eka"));
}

#[test]
fn leaves_undefined_bytes_that_arrive_as_replacement_characters_unchanged() {
    // A decoder that substitutes U+FFFD has lost the byte: nothing maps back to it.
    let texts = ["Ĺ�ĂłdĹş", "Ĺ�sz", "Ĺ�eka", "Е�eka"];
    for text in texts {
        assert_eq!(text, TextRepair::repair(text));
    }
}

#[test]
fn leaves_fallback_repairs_that_would_yield_control_characters_unchanged() {
    // Maps back through Windows-1251 to C2 80 C2 80: valid UTF-8, but two C1 controls.
    assert_eq!("ВЂВЂ", TextRepair::repair("ВЂВЂ"));
}

// ---------------------------------------------------------- decodeUtf8Strict()

#[test]
fn decode_utf8_strict_rejects_overlong_encoding() {
    assert_eq!(None, TextRepair::decode_utf8_strict(&[0xC0, 0xAF]));
}

#[test]
fn decode_utf8_strict_rejects_encoded_surrogates() {
    assert_eq!(None, TextRepair::decode_utf8_strict(&[0xED, 0xA0, 0x80]));
}

#[test]
fn decode_utf8_strict_rejects_code_points_above_max() {
    assert_eq!(
        None,
        TextRepair::decode_utf8_strict(&[0xF4, 0x90, 0x80, 0x80])
    );
}

#[test]
fn decode_utf8_strict_rejects_truncated_sequences() {
    assert_eq!(None, TextRepair::decode_utf8_strict(&[0xE2, 0x82]));
}

// ---------------------------------------------------------------- Id3Text

#[test]
fn id3_encoding_zero_decodes_utf8_bytes_mislabelled_as_latin1() {
    let utf8_bytes = "Grüße".as_bytes();
    assert_eq!(
        Some("Grüße"),
        id3_text::decode(id3_text::ISO_8859_1, utf8_bytes, 0, utf8_bytes.len()).as_deref()
    );
}

#[test]
fn id3_encoding_zero_takes_adjacent_latin1_letters_that_form_utf8_as_utf8() {
    // The accepted trade-off of the heuristic: genuine Latin-1 "É" followed by a no-break
    // space is the bytes C9 A0, which are also well-formed UTF-8 for "ɠ", so an existing
    // frame like this now reads as UTF-8. LatentJam's own writer never produces such a frame
    // (see Id3TagsTest.latin1TextWhoseBytesAlsoReadAsUtf8GoesOutAsUnicode).
    let bytes = [0x4C, 0xC9, 0xA0, 0x21];
    assert_eq!(
        Some("L\u{260}!"),
        id3_text::decode(id3_text::ISO_8859_1, &bytes, 0, bytes.len()).as_deref()
    );
    // One accented letter followed by an ASCII one is not UTF-8 and stays Latin-1.
    let cafe = [0x43, 0x61, 0x66, 0xE9, 0x21];
    assert_eq!(
        Some("Café!"),
        id3_text::decode(id3_text::ISO_8859_1, &cafe, 0, cafe.len()).as_deref()
    );
}

#[test]
fn id3_encoding_zero_still_decodes_genuine_latin1_bytes() {
    let text = "Grüße";
    let latin1_bytes: Vec<u8> = text.chars().map(|c| c as u32 as u8).collect();
    assert_eq!(
        Some("Grüße"),
        id3_text::decode(id3_text::ISO_8859_1, &latin1_bytes, 0, latin1_bytes.len()).as_deref()
    );
}

#[test]
fn a_known_clean_value_tells_its_manglings_even_where_repair_must_guess() {
    // Short text through a fallback codepage: repair refuses it, since it reads like a real word.
    assert_eq!("\u{102}\u{A9}", TextRepair::repair("\u{102}\u{A9}"));
    assert!(
        TextRepair::is_mangling("\u{102}\u{A9}", "é"),
        "é through Windows-1250"
    );
    assert!(
        TextRepair::is_mangling("\u{413}\u{A9}", "é"),
        "é through Windows-1251"
    );
    assert!(TextRepair::is_mangling(
        "BeyoncÃ© LumiÃ¨re",
        "Beyoncé Lumière"
    ));
    assert!(
        TextRepair::is_mangling("BeyoncÃ\u{83}Â© LumiÃ\u{83}Â¨re", "Beyoncé Lumière"),
        "twice"
    );
}

#[test]
fn a_different_value_or_the_same_one_is_no_mangling() {
    assert!(!TextRepair::is_mangling(
        "Beyoncé Lumière",
        "Beyoncé Lumière"
    ));
    assert!(!TextRepair::is_mangling("Beyonce", "Beyoncé"));
    assert!(!TextRepair::is_mangling("Mötley Crüe", "Motley Crue"));
    assert!(!TextRepair::is_mangling("", "é"));
}
