// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TextRepairVectorsTest.kt

// Pins the repair rule to the Python model it was measured on (audit 2026-09-29): genuine names,
// true repairs, names mangled once through each codepage, names the rule leaves as read, standalone
// short words and uppercase cp1252 mojibake. One vector, "Ні Ні", no longer follows that model.

use lj_tags::text_repair::TextRepair;

#[rustfmt::skip]
const VECTORS: &[(&str, &str)] = &[
    ("P\u{D3}\u{141}NOC", "P\u{D3}\u{141}NOC"), // genuine
    ("P\u{F3}\u{142}noc", "P\u{F3}\u{142}noc"), // genuine
    ("R\u{D3}\u{17B}NI WYKONAWCY", "R\u{D3}\u{17B}NI WYKONAWCY"), // genuine
    ("R\u{F3}\u{17C}ni wykonawcy", "R\u{F3}\u{17C}ni wykonawcy"), // genuine
    ("KSI\u{118}\u{17B}YC", "KSI\u{118}\u{17B}YC"), // genuine
    ("Ksi\u{119}\u{17C}yc", "Ksi\u{119}\u{17C}yc"), // genuine
    ("M\u{16E}\u{17D}E", "M\u{16E}\u{17D}E"), // genuine
    ("M\u{16F}\u{17E}e", "M\u{16F}\u{17E}e"), // genuine
    ("T\u{11A}\u{17D}KEJ POKONDR", "T\u{11A}\u{17D}KEJ POKONDR"), // genuine
    ("T\u{11B}\u{17E}kej Pokondr", "T\u{11B}\u{17E}kej Pokondr"), // genuine
    ("K\u{D6}\u{15E}E", "K\u{D6}\u{15E}E"), // genuine
    ("K\u{F6}\u{15F}e", "K\u{F6}\u{15F}e"), // genuine
    ("M\u{DC}\u{15E}FIK KENTER", "M\u{DC}\u{15E}FIK KENTER"), // genuine
    ("M\u{FC}\u{15F}fik Kenter", "M\u{FC}\u{15F}fik Kenter"), // genuine
    ("\u{CE}\u{15F}i face loc", "\u{CE}\u{15F}i face loc"), // genuine
    ("\u{CE}\u{15E}I FACE LOC", "\u{CE}\u{15E}I FACE LOC"), // genuine
    ("RADEK POSP\u{CD}\u{160}IL", "RADEK POSP\u{CD}\u{160}IL"), // genuine
    ("Radek Posp\u{ED}\u{161}il", "Radek Posp\u{ED}\u{161}il"), // genuine
    ("MAT\u{DA}\u{160}", "MAT\u{DA}\u{160}"), // genuine
    ("Mat\u{FA}\u{161}", "Mat\u{FA}\u{161}"), // genuine
    ("\u{DA}\u{17E}as", "\u{DA}\u{17E}as"), // genuine
    ("\u{DA}\u{17D}AS", "\u{DA}\u{17D}AS"), // genuine
    ("PETR SEP\u{C9}\u{160}I", "PETR SEP\u{C9}\u{160}I"), // genuine
    ("Petr Sep\u{E9}\u{161}i", "Petr Sep\u{E9}\u{161}i"), // genuine
    ("D\u{E9}\u{161}\u{165}", "D\u{E9}\u{161}\u{165}"), // genuine
    ("d\u{E9}\u{161}\u{165}", "d\u{E9}\u{161}\u{165}"), // genuine
    ("Bj\u{C3}\u{B6}rk", "Bj\u{F6}rk"), // repair (repaired)
    ("Coralie Cl\u{C3}\u{A9}ment", "Coralie Cl\u{E9}ment"), // repair (repaired)
    ("Ir\u{C3}\u{83}\u{C2}\u{A1}n Castillo", "Ir\u{E1}n Castillo"), // repair (repaired)
    ("Jos\u{C3}\u{A9} Gonz\u{C3}\u{A1}lez", "Jos\u{E9} Gonz\u{E1}lez"), // repair (repaired)
    ("M\u{C3}\u{BA}m", "M\u{FA}m"), // repair (repaired)
    ("R\u{C3}\u{BC}diger Hoffmann", "R\u{FC}diger Hoffmann"), // repair (repaired)
    ("Slagsm\u{C3}\u{A5}lsklubben", "Slagsm\u{E5}lsklubben"), // repair (repaired)
    ("\u{C2}\u{B5}-Ziq", "\u{B5}-Ziq"), // repair (repaired)
    ("\u{C7}\u{2020}", "\u{1C6}"), // repair (repaired)
    ("P\u{C3}\u{201C}\u{C5}\u{81}NOC", "P\u{D3}\u{141}NOC"), // moj-cp1252 (repaired)
    ("P\u{102}\u{201C}\u{139}\u{81}NOC", "P\u{D3}\u{141}NOC"), // moj-cp1250 (repaired)
    ("P\u{413}\u{201C}\u{415}\u{403}NOC", "P\u{413}\u{201C}\u{415}\u{403}NOC"), // moj-cp1251
    ("P\u{C3}\u{B3}\u{C5}\u{201A}noc", "P\u{F3}\u{142}noc"), // moj-cp1252 (repaired)
    ("P\u{102}\u{142}\u{139}\u{201A}noc", "P\u{F3}\u{142}noc"), // moj-cp1250 (repaired)
    ("P\u{413}\u{456}\u{415}\u{201A}noc", "P\u{F3}\u{142}noc"), // moj-cp1251 (repaired)
    ("R\u{C3}\u{201C}\u{C5}\u{BB}NI WYKONAWCY", "R\u{D3}\u{17B}NI WYKONAWCY"), // moj-cp1252 (repaired)
    ("R\u{102}\u{201C}\u{139}\u{BB}NI WYKONAWCY", "R\u{D3}\u{17B}NI WYKONAWCY"), // moj-cp1250 (repaired)
    ("R\u{413}\u{201C}\u{415}\u{BB}NI WYKONAWCY", "R\u{D3}\u{17B}NI WYKONAWCY"), // moj-cp1251 (repaired)
    ("R\u{C3}\u{B3}\u{C5}\u{BC}ni wykonawcy", "R\u{F3}\u{17C}ni wykonawcy"), // moj-cp1252 (repaired)
    ("R\u{102}\u{142}\u{139}\u{13D}ni wykonawcy", "R\u{F3}\u{17C}ni wykonawcy"), // moj-cp1250 (repaired)
    ("R\u{413}\u{456}\u{415}\u{458}ni wykonawcy", "R\u{F3}\u{17C}ni wykonawcy"), // moj-cp1251 (repaired)
    ("KSI\u{C4}\u{2DC}\u{C5}\u{BB}YC", "KSI\u{118}\u{17B}YC"), // moj-cp1252 (repaired)
    ("KSI\u{C4}\u{98}\u{139}\u{BB}YC", "KSI\u{118}\u{17B}YC"), // moj-cp1250 (repaired)
    ("KSI\u{414}\u{98}\u{415}\u{BB}YC", "KSI\u{118}\u{17B}YC"), // moj-cp1251 (repaired)
    ("Ksi\u{C4}\u{2122}\u{C5}\u{BC}yc", "Ksi\u{119}\u{17C}yc"), // moj-cp1252 (repaired)
    ("Ksi\u{C4}\u{2122}\u{139}\u{13D}yc", "Ksi\u{119}\u{17C}yc"), // moj-cp1250 (repaired)
    ("Ksi\u{414}\u{2122}\u{415}\u{458}yc", "Ksi\u{119}\u{17C}yc"), // moj-cp1251 (repaired)
    ("M\u{C5}\u{AE}\u{C5}\u{BD}E", "M\u{16E}\u{17D}E"), // moj-cp1252 (repaired)
    ("M\u{139}\u{AE}\u{139}\u{2DD}E", "M\u{16E}\u{17D}E"), // moj-cp1250 (repaired)
    ("M\u{415}\u{AE}\u{415}\u{405}E", "M\u{415}\u{AE}\u{415}\u{405}E"), // moj-cp1251
    ("M\u{C5}\u{AF}\u{C5}\u{BE}e", "M\u{16F}\u{17E}e"), // moj-cp1252 (repaired)
    ("M\u{139}\u{17B}\u{139}\u{13E}e", "M\u{16F}\u{17E}e"), // moj-cp1250 (repaired)
    ("M\u{415}\u{407}\u{415}\u{455}e", "M\u{16F}\u{17E}e"), // moj-cp1251 (repaired)
    ("T\u{C4}\u{161}\u{C5}\u{BD}KEJ POKONDR", "T\u{11A}\u{17D}KEJ POKONDR"), // moj-cp1252 (repaired)
    ("T\u{C4}\u{161}\u{139}\u{2DD}KEJ POKONDR", "T\u{11A}\u{17D}KEJ POKONDR"), // moj-cp1250 (repaired)
    ("T\u{414}\u{459}\u{415}\u{405}KEJ POKONDR", "T\u{11A}\u{17D}KEJ POKONDR"), // moj-cp1251 (repaired)
    ("T\u{C4}\u{203A}\u{C5}\u{BE}kej Pokondr", "T\u{11B}\u{17E}kej Pokondr"), // moj-cp1252 (repaired)
    ("T\u{C4}\u{203A}\u{139}\u{13E}kej Pokondr", "T\u{11B}\u{17E}kej Pokondr"), // moj-cp1250 (repaired)
    ("T\u{414}\u{203A}\u{415}\u{455}kej Pokondr", "T\u{11B}\u{17E}kej Pokondr"), // moj-cp1251 (repaired)
    ("K\u{C3}\u{2013}\u{C5}\u{17E}E", "K\u{D6}\u{15E}E"), // moj-cp1252 (repaired)
    ("K\u{102}\u{2013}\u{139}\u{17E}E", "K\u{D6}\u{15E}E"), // moj-cp1250 (repaired)
    ("K\u{413}\u{2013}\u{415}\u{45B}E", "K\u{D6}\u{15E}E"), // moj-cp1251 (repaired)
    ("K\u{C3}\u{B6}\u{C5}\u{178}e", "K\u{F6}\u{15F}e"), // moj-cp1252 (repaired)
    ("K\u{102}\u{B6}\u{139}\u{17A}e", "K\u{F6}\u{15F}e"), // moj-cp1250 (repaired)
    ("K\u{413}\u{B6}\u{415}\u{45F}e", "K\u{F6}\u{15F}e"), // moj-cp1251 (repaired)
    ("M\u{C3}\u{153}\u{C5}\u{17E}FIK KENTER", "M\u{DC}\u{15E}FIK KENTER"), // moj-cp1252 (repaired)
    ("M\u{102}\u{15B}\u{139}\u{17E}FIK KENTER", "M\u{DC}\u{15E}FIK KENTER"), // moj-cp1250 (repaired)
    ("M\u{413}\u{45A}\u{415}\u{45B}FIK KENTER", "M\u{DC}\u{15E}FIK KENTER"), // moj-cp1251 (repaired)
    ("M\u{C3}\u{BC}\u{C5}\u{178}fik Kenter", "M\u{FC}\u{15F}fik Kenter"), // moj-cp1252 (repaired)
    ("M\u{102}\u{13D}\u{139}\u{17A}fik Kenter", "M\u{FC}\u{15F}fik Kenter"), // moj-cp1250 (repaired)
    ("M\u{413}\u{458}\u{415}\u{45F}fik Kenter", "M\u{FC}\u{15F}fik Kenter"), // moj-cp1251 (repaired)
    ("\u{C3}\u{17D}\u{C5}\u{178}i face loc", "\u{CE}\u{15F}i face loc"), // moj-cp1252 (repaired)
    ("\u{102}\u{17D}\u{139}\u{17A}i face loc", "\u{CE}\u{15F}i face loc"), // moj-cp1250 (repaired)
    ("\u{413}\u{40B}\u{415}\u{45F}i face loc", "\u{CE}\u{15F}i face loc"), // moj-cp1251 (repaired)
    ("\u{C3}\u{17D}\u{C5}\u{17E}I FACE LOC", "\u{CE}\u{15E}I FACE LOC"), // moj-cp1252 (repaired)
    ("\u{102}\u{17D}\u{139}\u{17E}I FACE LOC", "\u{CE}\u{15E}I FACE LOC"), // moj-cp1250 (repaired)
    ("\u{413}\u{40B}\u{415}\u{45B}I FACE LOC", "\u{CE}\u{15E}I FACE LOC"), // moj-cp1251 (repaired)
    ("RADEK POSP\u{C3}\u{8D}\u{C5}\u{A0}IL", "RADEK POSP\u{CD}\u{160}IL"), // moj-cp1252 (repaired)
    ("RADEK POSP\u{102}\u{164}\u{139}\u{A0}IL", "RADEK POSP\u{102}\u{164}\u{139}\u{A0}IL"), // moj-cp1250
    ("RADEK POSP\u{413}\u{40C}\u{415}\u{A0}IL", "RADEK POSP\u{413}\u{40C}\u{415}\u{A0}IL"), // moj-cp1251
    ("Radek Posp\u{C3}\u{AD}\u{C5}\u{A1}il", "Radek Posp\u{ED}\u{161}il"), // moj-cp1252 (repaired)
    ("Radek Posp\u{102}\u{AD}\u{139}\u{2C7}il", "Radek Posp\u{ED}\u{161}il"), // moj-cp1250 (repaired)
    ("Radek Posp\u{413}\u{AD}\u{415}\u{40E}il", "Radek Posp\u{ED}\u{161}il"), // moj-cp1251 (repaired)
    ("MAT\u{C3}\u{161}\u{C5}\u{A0}", "MAT\u{DA}\u{160}"), // moj-cp1252 (repaired)
    ("MAT\u{102}\u{161}\u{139}\u{A0}", "MAT\u{DA}\u{160}"), // moj-cp1250 (repaired)
    ("MAT\u{413}\u{459}\u{415}\u{A0}", "MAT\u{DA}\u{160}"), // moj-cp1251 (repaired)
    ("Mat\u{C3}\u{BA}\u{C5}\u{A1}", "Mat\u{FA}\u{161}"), // moj-cp1252 (repaired)
    ("Mat\u{102}\u{15F}\u{139}\u{2C7}", "Mat\u{FA}\u{161}"), // moj-cp1250 (repaired)
    ("Mat\u{413}\u{454}\u{415}\u{40E}", "Mat\u{FA}\u{161}"), // moj-cp1251 (repaired)
    ("\u{C3}\u{161}\u{C5}\u{BE}as", "\u{DA}\u{17E}as"), // moj-cp1252 (repaired)
    ("\u{102}\u{161}\u{139}\u{13E}as", "\u{DA}\u{17E}as"), // moj-cp1250 (repaired)
    ("\u{413}\u{459}\u{415}\u{455}as", "\u{DA}\u{17E}as"), // moj-cp1251 (repaired)
    ("\u{C3}\u{161}\u{C5}\u{BD}AS", "\u{DA}\u{17D}AS"), // moj-cp1252 (repaired)
    ("\u{102}\u{161}\u{139}\u{2DD}AS", "\u{DA}\u{17D}AS"), // moj-cp1250 (repaired)
    ("\u{413}\u{459}\u{415}\u{405}AS", "\u{DA}\u{17D}AS"), // moj-cp1251 (repaired)
    ("PETR SEP\u{C3}\u{2030}\u{C5}\u{A0}I", "PETR SEP\u{C9}\u{160}I"), // moj-cp1252 (repaired)
    ("PETR SEP\u{102}\u{2030}\u{139}\u{A0}I", "PETR SEP\u{C9}\u{160}I"), // moj-cp1250 (repaired)
    ("PETR SEP\u{413}\u{2030}\u{415}\u{A0}I", "PETR SEP\u{C9}\u{160}I"), // moj-cp1251 (repaired)
    ("Petr Sep\u{C3}\u{A9}\u{C5}\u{A1}i", "Petr Sep\u{E9}\u{161}i"), // moj-cp1252 (repaired)
    ("Petr Sep\u{102}\u{A9}\u{139}\u{2C7}i", "Petr Sep\u{E9}\u{161}i"), // moj-cp1250 (repaired)
    ("Petr Sep\u{413}\u{A9}\u{415}\u{40E}i", "Petr Sep\u{E9}\u{161}i"), // moj-cp1251 (repaired)
    ("D\u{C3}\u{A9}\u{C5}\u{A1}\u{C5}\u{A5}", "D\u{E9}\u{161}\u{165}"), // moj-cp1252 (repaired)
    ("D\u{102}\u{A9}\u{139}\u{2C7}\u{139}\u{104}", "D\u{E9}\u{161}\u{165}"), // moj-cp1250 (repaired)
    ("D\u{413}\u{A9}\u{415}\u{40E}\u{415}\u{490}", "D\u{E9}\u{161}\u{165}"), // moj-cp1251 (repaired)
    ("d\u{C3}\u{A9}\u{C5}\u{A1}\u{C5}\u{A5}", "d\u{E9}\u{161}\u{165}"), // moj-cp1252 (repaired)
    ("d\u{102}\u{A9}\u{139}\u{2C7}\u{139}\u{104}", "d\u{E9}\u{161}\u{165}"), // moj-cp1250 (repaired)
    ("d\u{413}\u{A9}\u{415}\u{40E}\u{415}\u{490}", "d\u{E9}\u{161}\u{165}"), // moj-cp1251 (repaired)
    ("\u{C9}\u{90}\u{C9}\u{105}\u{118}\u{2021}s\u{C7}\u{165}\u{C9}\u{104}\u{C9}\u{201D}\u{118}\u{15A}o\u{C9}\u{105}d\u{C9}\u{17B}I \u{118}\u{17D}uxn\u{C9}\u{90}\u{C9}\u{17A}\u{C9}\u{17B}\u{118}\u{17D}S s,\u{C9}\u{17A}\u{C7}\u{165}\u{C4}\u{B1}\u{C9}\u{104}\u{118}\u{2021}\u{C9}\u{17B}\u{C9}\u{90}\u{C7}\u{165}\u{C9}\u{105}\u{E1}\u{2014}\u{2C7} \u{C7}\u{165}\u{C9}\u{104}\u{E2}\u{160}\u{104} \u{C7}\u{165}uoO", "\u{C9}\u{90}\u{C9}\u{105}\u{118}\u{2021}s\u{C7}\u{165}\u{C9}\u{104}\u{C9}\u{201D}\u{118}\u{15A}o\u{C9}\u{105}d\u{C9}\u{17B}I \u{118}\u{17D}uxn\u{C9}\u{90}\u{C9}\u{17A}\u{C9}\u{17B}\u{118}\u{17D}S s,\u{C9}\u{17A}\u{C7}\u{165}\u{C4}\u{B1}\u{C9}\u{104}\u{118}\u{2021}\u{C9}\u{17B}\u{C9}\u{90}\u{C7}\u{165}\u{C9}\u{105}\u{E1}\u{2014}\u{2C7} \u{C7}\u{165}\u{C9}\u{104}\u{E2}\u{160}\u{104} \u{C7}\u{165}uoO"), // lost-cp1250
    ("Ya\u{11A}\u{A7}nomam\u{102}\u{B6}", "Ya\u{11A}\u{A7}nomam\u{102}\u{B6}"), // lost-cp1250
    ("\u{E9}\u{160}\u{20AC}\u{107}\u{165}\u{179}BOYZ", "\u{E9}\u{160}\u{20AC}\u{107}\u{165}\u{179}BOYZ"), // lost-cp1250
    ("L\u{CE}\u{A9}ST", "L\u{CE}\u{A9}ST"), // lost-cp1250
    ("R\u{CE}\u{104}MD\u{CE}\u{161}R\u{CE}\u{203A}FT", "R\u{CE}\u{104}MD\u{CE}\u{161}R\u{CE}\u{203A}FT"), // lost-cp1250
    ("\u{111}\u{165}\u{201D}\u{2021}\u{111}\u{165}\u{201D}\u{164} 6YR\u{155}\u{B0}\u{104}\u{155}\u{B1}\u{164}\u{E2}\u{20AC}\u{15A}\u{16E}\u{141}\u{16E}\u{141}A \u{110}\u{2014}\u{110}\u{90}\u{110}\u{17E}", "\u{111}\u{165}\u{201D}\u{2021}\u{111}\u{165}\u{201D}\u{164} 6YR\u{155}\u{B0}\u{104}\u{155}\u{B1}\u{164}\u{E2}\u{20AC}\u{15A}\u{16E}\u{141}\u{16E}\u{141}A \u{110}\u{2014}\u{110}\u{90}\u{110}\u{17E}"), // lost-cp1250
    ("\u{10E}\u{88} Boonagh \u{10E}\u{20AC}sonne\u{E2}\u{20AC}\u{2122}s \u{10E}\u{83}phonia \u{10E}\u{2030}estra", "\u{10E}\u{88} Boonagh \u{10E}\u{20AC}sonne\u{E2}\u{20AC}\u{2122}s \u{10E}\u{83}phonia \u{10E}\u{2030}estra"), // lost-cp1250
    ("blush\u{118}\u{2022} \u{119}\u{88}\u{164}\u{E1}\u{B4}\u{104}\u{119}\u{88}\u{164}\u{118}\u{201D}", "blush\u{118}\u{2022} \u{119}\u{88}\u{164}\u{E1}\u{B4}\u{104}\u{119}\u{88}\u{164}\u{118}\u{201D}"), // lost-cp1250
    ("Ariel Ram\u{CE}\u{17B}rez", "Ariel Ram\u{CE}\u{17B}rez"), // lost-cp1250
    ("B\u{CE}\u{141}retta Crossrain", "B\u{CE}\u{141}retta Crossrain"), // lost-cp1250
    ("age\u{41A}\u{45A}a", "age\u{41A}\u{45A}a"), // lost-cp1251
    ("\u{420}\u{45A}EIKLAV", "\u{420}\u{45A}EIKLAV"), // lost-cp1251
    ("\u{422}\u{45A}\u{420}\u{98}\u{420}\u{2013}\u{420}\u{A9}L\u{41E}\u{45B}DG\u{41E}\u{45B}", "\u{422}\u{45A}\u{420}\u{98}\u{420}\u{2013}\u{420}\u{A9}L\u{41E}\u{45B}DG\u{41E}\u{45B}"), // lost-cp1251
    ("Luiza S\u{413}\u{40E}", "Luiza S\u{413}\u{40E}"), // lost-cp1251
    ("S\u{413}\u{40E} & Guarabyra", "S\u{413}\u{40E} & Guarabyra"), // lost-cp1251
    ("\u{437}\u{2014}\u{491}\u{436}\u{458}\u{45E}MrDaft\u{437}\u{2014}\u{491}\u{436}\u{458}\u{45E}", "\u{437}\u{2014}\u{491}\u{436}\u{458}\u{45E}MrDaft\u{437}\u{2014}\u{491}\u{436}\u{458}\u{45E}"), // lost-cp1251
    ("\u{432}\u{201A}\u{456}\u{412}\u{A7}\u{431}\u{2014}\u{452}M\u{41C}\u{B6}R\u{41C}\u{456}", "\u{432}\u{201A}\u{456}\u{412}\u{A7}\u{431}\u{2014}\u{452}M\u{41C}\u{B6}R\u{41C}\u{456}"), // lost-cp1251
    ("owl\u{43F}\u{458}\u{409}tree", "owl\u{43F}\u{458}\u{409}tree"), // lost-cp1251
    ("SAZANAMi \u{41E}\u{203A}ug.", "SAZANAMi \u{41E}\u{203A}ug."), // lost-cp1251
    ("Animal \u{420}\u{201D}\u{420}\u{B6}\u{420}\u{B0}Z", "Animal \u{420}\u{201D}\u{420}\u{B6}\u{420}\u{B0}Z"), // lost-cp1251
    ("B\u{CE}\u{A3}retta X' Rain", "B\u{CE}\u{A3}retta X' Rain"), // lost-cp1252
    ("\u{E3}\u{201A}\u{AB}\u{E3}\u{201A}\u{B0}\u{E3}\u{192}\u{A9}\u{E3}\u{192}\u{160}\u{E3}\u{192}\u{160}channel\u{EF}\u{BC}\u{8F}\u{E3}\u{81}\u{AA}\u{E3}\u{81}\u{AA}\u{E3}\u{81}\u{2039}\u{E3}\u{81}\u{90}\u{E3}\u{201A}\u{2030}", "\u{E3}\u{201A}\u{AB}\u{E3}\u{201A}\u{B0}\u{E3}\u{192}\u{A9}\u{E3}\u{192}\u{160}\u{E3}\u{192}\u{160}channel\u{EF}\u{BC}\u{8F}\u{E3}\u{81}\u{AA}\u{E3}\u{81}\u{AA}\u{E3}\u{81}\u{2039}\u{E3}\u{81}\u{90}\u{E3}\u{201A}\u{2030}"), // lost-cp1252
    ("FLORA\u{E3}\u{192}\u{160}\u{E3}\u{192}\u{81}\u{E3}\u{192}\u{A5}\u{E3}\u{192}\u{A9}\u{E3}\u{192}\u{AB}", "FLORA\u{E3}\u{192}\u{160}\u{E3}\u{192}\u{81}\u{E3}\u{192}\u{A5}\u{E3}\u{192}\u{A9}\u{E3}\u{192}\u{AB}"), // lost-cp1252
    ("Maria L\u{C3}\u{160} Thanh Lan", "Maria L\u{CA} Thanh Lan"), // lost-cp1252 (repaired)
    ("\u{C5}\u{152}TOMO Yoshihide", "\u{14C}TOMO Yoshihide"), // lost-cp1252 (repaired)
    ("END\u{C5}\u{152} Ky\u{C5}\u{8D}ko .", "END\u{14C} Ky\u{14D}ko ."), // lost-cp1252 (repaired)
    ("\u{CE}\u{201D}\u{CE}\u{B9}\u{CE}\u{BC}\u{CE}\u{B9}\u{CF}\u{201E}\u{CF}\u{81}\u{CE}\u{B1} \u{CE}\u{2DC}\u{CE}\u{B5}\u{CE}\u{BF}\u{CE}\u{B4}o\u{CF}\u{192}\u{CE}\u{B9}\u{CE}\u{BF}\u{CF}\u{2026}", "\u{CE}\u{201D}\u{CE}\u{B9}\u{CE}\u{BC}\u{CE}\u{B9}\u{CF}\u{201E}\u{CF}\u{81}\u{CE}\u{B1} \u{CE}\u{2DC}\u{CE}\u{B5}\u{CE}\u{BF}\u{CE}\u{B4}o\u{CF}\u{192}\u{CE}\u{B9}\u{CE}\u{BF}\u{CF}\u{2026}"), // lost-cp1252
    ("a\u{CF}\u{2030}c", "a\u{CF}\u{2030}c"), // lost-cp1252
    ("DJ \u{D0}\u{A6}\u{D0}\u{B2}\u{D0}\u{B5}\u{D1}\u{201A}\u{D0}\u{BA}\u{D0}\u{BE}ff", "DJ \u{D0}\u{A6}\u{D0}\u{B2}\u{D0}\u{B5}\u{D1}\u{201A}\u{D0}\u{BA}\u{D0}\u{BE}ff"), // lost-cp1252
    ("\u{D0}\u{2018}ALKANSKY", "\u{D0}\u{2018}ALKANSKY"), // lost-cp1252
    ("\u{41D}\u{456}", "\u{41D}\u{456}"), // lone-word
    ("\u{41D}\u{456} 2", "\u{41D}\u{456} 2"), // lone-word
    ("\u{41D}\u{456} (Live)", "\u{41D}\u{456} (Live)"), // lone-word
    ("\u{422}\u{456}", "\u{422}\u{456}"), // lone-word
    ("\u{412}\u{456}", "\u{412}\u{456}"), // lone-word
    ("\u{407}\u{457}", "\u{407}\u{457}"), // lone-word
    ("\u{41D}\u{456} \u{41D}\u{456}", "\u{41D}\u{456} \u{41D}\u{456}"), // lone-word
    ("\u{411}\u{456}-2", "\u{411}\u{456}-2"), // lone-word
    ("M\u{413}\u{458}ller", "M\u{FC}ller"), // lone-word (repaired)
    ("M\u{102}\u{13D}ller", "M\u{FC}ller"), // lone-word (repaired)
    ("Gr\u{102}\u{13D}\u{102}\u{17A}e", "Gr\u{FC}\u{DF}e"), // lone-word (repaired)
    ("Gr\u{413}\u{458}\u{413}\u{45F}e", "Gr\u{FC}\u{DF}e"), // lone-word (repaired)
    ("\u{420}\u{407} 2", "\u{420}\u{407} 2"), // lone-word
    ("\u{420}\u{407}", "\u{420}\u{407}"), // lone-word
    ("\u{107}\u{165}\u{B1}", "\u{107}\u{165}\u{B1}"), // lone-word
    ("\u{436}\u{45C}\u{B1}", "\u{436}\u{45C}\u{B1}"), // lone-word
    ("\u{107}\u{165}\u{B1}\u{E4}\u{15F}\u{AC}", "\u{6771}\u{4EAC}"), // lone-word (repaired)
    ("\u{420}\u{45C}\u{421}\u{2013}", "\u{41D}\u{456}"), // lone-word (repaired)
    ("\u{11B}\u{17C}\u{A4}", "\u{11B}\u{17C}\u{A4}"), // lost-lone-cp1250
    ("98\u{C2}\u{15F}", "98\u{C2}\u{15F}"), // lost-lone-cp1250
    ("Mads \u{102}\u{98}", "Mads \u{102}\u{98}"), // lost-lone-cp1250
    ("\u{111}\u{17A}\u{90}\u{15F}", "\u{111}\u{17A}\u{90}\u{15F}"), // lost-lone-cp1250
    ("08\u{E9}\u{2D8}\u{A8}", "08\u{E9}\u{2D8}\u{A8}"), // lost-lone-cp1250
    ("\u{436}\u{490}\u{AD}-karma-", "\u{436}\u{490}\u{AD}-karma-"), // lost-lone-cp1251
    ("The Show \u{432}\u{402}\u{201C} A Tribute to ABBA", "The Show \u{432}\u{402}\u{201C} A Tribute to ABBA"), // lost-lone-cp1251
    ("\u{435}\u{45C}\u{409}", "\u{435}\u{45C}\u{409}"), // lost-lone-cp1251
    ("\u{436}\u{407}\u{2026}", "\u{436}\u{407}\u{2026}"), // lost-lone-cp1251
    ("\u{437}\u{457}\u{A0}", "\u{437}\u{457}\u{A0}"), // lost-lone-cp1251
    ("F\u{C3}\u{160}TE", "F\u{CA}TE"), // cp1252-caps (repaired)
    ("T\u{C3}\u{160}TES", "T\u{CA}TES"), // cp1252-caps (repaired)
    ("\u{C3}\u{17D}LE", "\u{CE}LE"), // cp1252-caps (repaired)
    ("\u{C3}\u{17D}N", "\u{CE}N"), // cp1252-caps (repaired)
    ("STRA\u{C3}\u{178}E", "STRA\u{DF}E"), // cp1252-caps (repaired)
    ("\u{C4}\u{152}ESK\u{C3}\u{81}", "\u{10C}ESK\u{C1}"), // cp1252-caps (repaired)
    ("KR\u{C4}\u{2019}SLA", "KR\u{112}SLA"), // cp1252-caps (repaired)
    ("END\u{C5}\u{152}", "END\u{14C}"), // cp1252-caps (repaired)
    ("F\u{C3}\u{160}TE DE LA MUSIQUE", "F\u{CA}TE DE LA MUSIQUE"), // cp1252-caps (repaired)
    ("P\u{102}\u{15E}UNE", "P\u{102}\u{15E}UNE"), // cp1252-caps
    ("P\u{103}\u{15F}une", "P\u{103}\u{15F}une"), // cp1252-caps
];

#[test]
fn repair_matches_the_measured_rule_on_every_vector() {
    let mismatches: Vec<String> = VECTORS
        .iter()
        .filter(|(input, expected)| TextRepair::repair(input) != *expected)
        .map(|(input, expected)| {
            format!(
                "{input} -> {} (expected {expected})",
                TextRepair::repair(input)
            )
        })
        .collect();
    assert_eq!(Vec::<String>::new(), mismatches);
}
