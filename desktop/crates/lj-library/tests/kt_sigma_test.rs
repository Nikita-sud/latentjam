// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// The final-sigma rule of `kt::lowercase` against what a JDK 21's `String.toLowerCase(ROOT)` did
// to every capital sigma: in the fixture (tests/fixtures/jdk_sigma.txt, written by
// oracle/FinalSigma.java: every class around a sigma in pairs and triples, a characteristic sample
// of the automaton and random strings), and, in the ignored test, live against a running JDK.

use std::io::{BufRead, BufReader, BufWriter, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;

use lj_library::kt;

const SIGMA: char = '\u{03A3}';

/// One letter per capital sigma of `input`: f when `kt::lowercase` made it U+03C2, s for U+03C3.
fn marks(input: &str) -> String {
    let lower = kt::lowercase(input);
    // Each input code point lowercases to one code point but U+0130 (two).
    let mut out = lower.chars();
    let mut seen = String::new();
    for c in input.chars() {
        let first = out.next().expect("output");
        if c == '\u{0130}' {
            out.next();
        }
        if c == SIGMA {
            seen.push(match first {
                '\u{03C2}' => 'f',
                '\u{03C3}' => 's',
                other => panic!("sigma became {other:?}"),
            });
        }
    }
    seen
}

fn parse_points(hex: &str) -> String {
    hex.split(' ')
        .map(|h| char::from_u32(u32::from_str_radix(h, 16).unwrap()).unwrap())
        .collect()
}

fn hex_points(s: &str) -> String {
    let points: Vec<String> = s.chars().map(|c| format!("{:x}", c as u32)).collect();
    points.join(" ")
}

const FIXTURE: &str = include_str!("fixtures/jdk_sigma.txt");

#[test]
fn every_capital_sigma_lowercases_as_on_the_jdk() {
    let mut checked = 0;
    let mut mismatches = Vec::new();
    for line in FIXTURE
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let (points, expected) = line.split_once(';').expect("input and marks");
        let got = marks(&parse_points(points));
        checked += expected.len();
        if got != expected {
            mismatches.push(format!("{points}: expected {expected}, got {got}"));
        }
    }
    assert!(checked > 10_000, "{checked} sigmas");
    assert!(
        mismatches.is_empty(),
        "{} of {checked} differ from the JDK:\n{}",
        mismatches.len(),
        mismatches[..mismatches.len().min(30)].join("\n")
    );
}

#[test]
fn a_sigma_ends_a_word_only_after_a_cased_letter() {
    assert_eq!("οδος", kt::lowercase("ΟΔΟΣ"));
    assert_eq!("σ", kt::lowercase("Σ"));
    assert_eq!("ας β", kt::lowercase("ΑΣ Β"));
    assert_eq!("σα", kt::lowercase("ΣΑ"));
    // Digits join the word but are not cased.
    assert_eq!("1σ", kt::lowercase("1Σ"));
    assert_eq!("a1,2ς", kt::lowercase("A1,2Σ"));
    assert_eq!("a1-2σ", kt::lowercase("A1-2Σ"));
    // One period, apostrophe or hyphen between letters keeps one word; two split it.
    assert_eq!("a.ς", kt::lowercase("A.Σ"));
    assert_eq!("a..σ", kt::lowercase("A..Σ"));
    assert_eq!("a-ς", kt::lowercase("A-Σ"));
    assert_eq!("a--σ", kt::lowercase("A--Σ"));
    assert_eq!("aσ.a", kt::lowercase("AΣ.A"));
    assert_eq!("aς..a", kt::lowercase("AΣ..A"));
    // A comma joins digits only.
    assert_eq!("a,σ", kt::lowercase("A,Σ"));
    // Roman numerals are cased; ª and U+1D62 are not, U+02B0 is.
    assert_eq!("ⅰς", kt::lowercase("ⅠΣ"));
    assert_eq!("ªσ", kt::lowercase("ªΣ"));
    assert_eq!("\u{1D62}σ", kt::lowercase("\u{1D62}Σ"));
    assert_eq!("\u{2B0}ς", kt::lowercase("\u{2B0}Σ"));
    // U+0345 counts as cased after the sigma only.
    assert_eq!("aσ\u{345}", kt::lowercase("AΣ\u{345}"));
    assert_eq!("\u{345}σ", kt::lowercase("\u{345}Σ"));
}

#[test]
fn characters_above_u_ffff_around_a_sigma() {
    // Before the sigma they hide the cased letters before them; a cased one counts only at the
    // start of the string or after U+FFFF.
    assert_eq!("a𐌀σ", kt::lowercase("A𐌀Σ"));
    assert_eq!("𐐨ς", kt::lowercase("𐐀Σ"));
    assert_eq!(" 𐐨σ", kt::lowercase(" 𐐀Σ"));
    assert_eq!("a\u{FFFF}𐐨ς", kt::lowercase("A\u{FFFF}𐐀Σ"));
    // After it a cased one makes it non-final; a letter or mark ends the word.
    assert_eq!("aσ𐐨", kt::lowercase("AΣ𐐀"));
    assert_eq!("aς𐌀a", kt::lowercase("AΣ𐌀A"));
    assert_eq!("aς\u{101FD}", kt::lowercase("AΣ\u{101FD}"));
}

// ---- live differential run against a JDK

/// A small deterministic generator (SplitMix64).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
}

fn any_char(rng: &mut Rng) -> char {
    loop {
        if let Some(c) = char::from_u32((rng.next() % 0x11_0000) as u32) {
            return c;
        }
    }
}

/// Members of every class, as the fixture's third header line lists them.
fn class_members() -> Vec<Vec<char>> {
    let line = FIXTURE
        .lines()
        .find_map(|l| l.strip_prefix("# classes: "))
        .expect("class line");
    line.split(" | ")
        .map(|c| parse_points(c).chars().collect())
        .collect()
}

/// Characters that join or split words, or that the rule treats on their own.
const EDGES: &[char] = &[
    '.',
    '\'',
    '"',
    ',',
    '\u{66B}',
    '\u{66C}',
    '-',
    '_',
    '\u{AD}',
    '\u{2010}',
    '\u{2013}',
    '\u{2019}',
    '\u{2018}',
    '\u{2027}',
    ':',
    ';',
    '\u{B7}',
    '\u{387}',
    '\u{5F3}',
    '\u{5F4}',
    '/',
    '@',
    ' ',
    '\t',
    '\n',
    '\r',
    '\u{85}',
    '\u{2028}',
    '\u{A0}',
    '\u{3000}',
    '\u{200B}',
    '\u{200C}',
    '\u{200D}',
    '\u{2060}',
    '\u{FEFF}',
    '\u{345}',
    '\u{37A}',
    '\u{301}',
    '\u{20DD}',
    '\u{964}',
    '\u{2160}',
    '\u{FFFF}',
    '\u{FFFE}',
    '\u{FFFD}',
    '\u{130}',
    'A',
    'a',
    '1',
    '\u{3B1}',
    '\u{5D0}',
    '\u{4E00}',
    '\u{3042}',
    '\u{30A2}',
    '\u{E01}',
    '\u{1F600}',
    '\u{1F1E6}',
    '\u{1F3FB}',
    '\u{E0041}',
    '\u{10400}',
    '\u{10428}',
    '\u{1D400}',
    '\u{1D7CE}',
    '\u{10300}',
    '\u{101FD}',
    '\u{20000}',
];

/// Every string the differential run sends, in order.
fn inputs(random: usize, mut emit: impl FnMut(String)) {
    let classes = class_members();
    let reps: Vec<char> = classes.iter().flatten().copied().collect();
    let first: Vec<char> = classes.iter().map(|c| c[0]).collect();
    // every code point next to a sigma, alone and after a cased letter
    let alpha = '\u{391}';
    for c in (0..=0x10_FFFF).filter_map(char::from_u32) {
        emit([c, SIGMA].iter().collect());
        emit([SIGMA, c].iter().collect());
        emit([alpha, c, SIGMA].iter().collect());
        emit([alpha, SIGMA, c].iter().collect());
    }
    // members of every class in short contexts
    for &x in &reps {
        for &y in &reps {
            emit([x, SIGMA, y].iter().collect());
            emit([x, y, SIGMA].iter().collect());
            emit([SIGMA, x, y].iter().collect());
            for &z in &reps {
                emit([x, SIGMA, y, z].iter().collect());
            }
        }
    }
    for &x in &first {
        for &y in &first {
            for &z in &first {
                emit([x, y, SIGMA, z].iter().collect());
                emit([SIGMA, x, y, z].iter().collect());
                emit([x, y, z, SIGMA].iter().collect());
            }
        }
    }
    // text as titles and names have it
    let words = [
        "ΟΔΟΣ",
        "ΣΟΦΟΣ",
        "ΚΟΣΜΟΣ",
        "ΑΣ",
        "ΣΤΟ",
        "ΧΡΟΝΟΣ",
        "ΕΡΩΣ",
        "ΣΙΣΥΦΟΣ",
        "ΘΕΟΣ",
        "ΝΟΣΤΟΣ",
        "Σ",
        "ΣΣ",
        "ΌΣΟΣ",
        "ἈΣ",
        "Ἀχιλλεύς",
        "Ελληνικός",
        "ΜΙΣΟΣ",
        "ΑΒΓ.ΔΕΣ",
        "ΤΡΙΣ-ΤΑΝ",
        "ΒΑΣ'ΣΟΣ",
        "ΑΣ_Β",
        "ΣΑΣ",
        "Μῦθος",
        "ΣΤ'",
        "Σ\u{301}",
        "ΑΣ\u{301}",
        "ΑΣ\u{345}",
    ];
    let around = [
        "",
        " ",
        "-",
        "–",
        "'",
        "’",
        ".",
        "...",
        ",",
        ", ",
        " (",
        ")",
        " feat. ",
        " & ",
        "/",
        "2004",
        "1",
        "Live",
        "remix",
        "ROCK",
        "ΑΒΓ",
        "東京",
        "ロック",
        "😀",
        "\u{200D}",
        "\u{FEFF}",
        "\u{2160}",
        "𝐀",
        "𐐀",
        "\u{FFFF}",
        "İ",
        "ǅ",
        "ª",
        "_",
        "\u{AD}",
        "Ⓐ",
        "١٢",
        "ك",
        "\u{301}",
        ":",
        "?",
    ];
    for a in around {
        for w in words {
            for b in around {
                emit(format!("{a}{w}{b}"));
                for v in ["ΟΔΟΣ", "ΣΑ", "Σ"] {
                    emit(format!("{a}{w}{b}{v}"));
                }
            }
        }
    }
    // random strings, weighted towards the class members, the edge characters, characters above
    // U+FFFF and several sigmas
    let wide: Vec<char> = reps
        .iter()
        .copied()
        .filter(|&c| c as u32 > 0xFFFF)
        .collect();
    let mut rng = Rng(0x2026_1216);
    for _ in 0..random {
        let len = 1 + rng.below(24);
        let mut s = String::with_capacity(len * 3);
        for _ in 0..len {
            s.push(match rng.below(20) {
                0..=5 => rng.pick(&reps),
                6..=8 => SIGMA,
                9..=12 => rng.pick(EDGES),
                13..=14 => rng.pick(&wide),
                15 => char::from_u32(0x1_0000 + (rng.next() % 0x10_0000) as u32).unwrap(),
                16..=17 => rng.pick(&first),
                _ => any_char(&mut rng),
            });
        }
        if !s.contains(SIGMA) {
            let at = s.char_indices().nth(rng.below(len)).unwrap().0;
            s.insert(at, SIGMA);
        }
        emit(s);
    }
}

/// Sends every input to `java oracle/FinalSigma.java marks` and compares sigma by sigma.
/// JAVA_HOME picks the JDK (default: `java` on the PATH); SIGMA_RANDOM the number of random
/// strings (default 25 million).
#[test]
#[ignore = "needs a JDK 21 and a few minutes; see oracle/FinalSigma.java"]
fn every_sigma_lowercases_as_a_running_jdk_says() {
    let java = std::env::var_os("JAVA_HOME")
        .map(|home| std::path::PathBuf::from(home).join("bin").join("java"))
        .unwrap_or_else(|| "java".into());
    let random: usize = std::env::var("SIGMA_RANDOM")
        .ok()
        .map(|v| v.parse().expect("SIGMA_RANDOM"))
        .unwrap_or(25_000_000);
    let mut child = Command::new(java)
        .args(["oracle/FinalSigma.java", "marks"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("java");
    let mut stdin = BufWriter::with_capacity(1 << 16, child.stdin.take().unwrap());
    let mut stdout = BufReader::with_capacity(1 << 16, child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    println!("oracle: {}", line.trim_start_matches("# ").trim_end());

    let (sent, queue) = mpsc::sync_channel::<String>(1 << 16);
    let writer = std::thread::spawn(move || {
        inputs(random, |s| {
            writeln!(stdin, "{}", hex_points(&s)).unwrap();
            sent.send(s).unwrap();
        });
        stdin.flush().unwrap();
    });
    let (mut strings, mut sigmas, mut mismatches) = (0u64, 0u64, Vec::new());
    for s in queue {
        line.clear();
        stdout.read_line(&mut line).unwrap();
        let expected = line.trim_end_matches(['\n', '\r']);
        let got = marks(&s);
        strings += 1;
        sigmas += got.len() as u64;
        if got != expected {
            mismatches.push(format!("{}: jdk {expected}, rust {got}", hex_points(&s)));
        }
    }
    writer.join().unwrap();
    child.wait().unwrap();
    println!(
        "{strings} strings, {sigmas} sigmas, {} mismatches",
        mismatches.len()
    );
    assert!(
        mismatches.is_empty(),
        "{} strings differ from the JDK:\n{}",
        mismatches.len(),
        mismatches[..mismatches.len().min(40)].join("\n")
    );
}
