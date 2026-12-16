// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// The final-sigma oracle: what String.toLowerCase(Locale.ROOT) of a JDK 21 does to a capital sigma
// (U+03A3), the only character whose lowercase depends on its neighbours (U+03C2 or U+03C3).
//
// Everything here uses the JDK as a black box through public API only (String.toLowerCase,
// java.text.BreakIterator, java.lang.Character); no JDK source, internal class or reflection was
// read or used. The Rust rule (src/kt_sigma.rs) is derived from what this program observes.
//
// Run from the crate folder with a JDK 21 (Unicode 15.0); no flags are needed:
//
//   java oracle/FinalSigma.java marks     stdin: one string per line as hex code points split by
//                                         spaces; stdout: a first line "# <vendor> <version>", then
//                                         per input line one letter per capital sigma, in order:
//                                         f when it became U+03C2, s for U+03C3 (empty: none)
//   java oracle/FinalSigma.java bounds    the same input; stdout: the word boundaries the public
//                                         BreakIterator.getWordInstance(ROOT) gives (first/next,
//                                         UTF-16 offsets), for experiments
//   java oracle/FinalSigma.java tables    derives the classes and the automaton below and writes
//                                         src/kt_sigma_table.rs (about two minutes on 16 cores)
//   java oracle/FinalSigma.java fixtures  writes tests/fixtures/jdk_sigma.txt from the table and the
//                                         JDK's answers
//
// How `tables` derives the rule, all from toLowerCase's answers:
//   1. Classes. Every code point but the surrogates (a Rust string has none) gets a signature: the
//      answers for every sigma in short strings that put it next to a sigma and next to each of
//      about 130 probe characters chosen to cover the general categories, scripts and punctuation
//      kinds. Code points with equal signatures form one class.
//   2. Automaton. Angluin's L* (with Maler and Pnueli's handling of counterexamples) learns a
//      minimal automaton over the classes plus one more symbol, "the sigma being decided": it
//      reads a whole string left to right and accepts when that sigma becomes U+03C2. Membership
//      queries run toLowerCase on strings built from one representative per class. A hypothesis is
//      tested on every word up to four symbols and on two million random words up to 30.
//   3. Refinement. Every member of every class is tried in place of its representative between
//      every state's access word and every distinguishing suffix of the table; members that answer
//      differently become a class of their own, and step 2 runs again until nothing splits.
//   4. Symbols whose columns in the minimal automaton are equal are merged (the capital sigma
//      itself turns out to be one of the cased letters).
//   5. Check before writing: twenty million random strings of 1-24 code points with random members
//      of random classes and up to several sigmas, and for one code point of every bucket of equal
//      public Character properties every string u c v with u and v any two symbols, compared sigma
//      by sigma with toLowerCase. Any difference stops the program without writing.
//
// The big differential run (Rust against this program, about 30 million strings) is an ignored
// test; from the crate folder, with JAVA_HOME pointing at a JDK 21:
//   cargo test --release --test kt_sigma_test -- --ignored --nocapture

import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.text.BreakIterator;
import java.util.*;
import java.util.regex.Matcher;
import java.util.regex.Pattern;
import java.util.stream.IntStream;

public class FinalSigma {
    static final int SIGMA = 0x3A3;

    public static void main(String[] args) throws Exception {
        String mode = args.length > 0 ? args[0] : "";
        switch (mode) {
            case "marks" -> serve(false);
            case "bounds" -> serve(true);
            case "tables" -> Tables.run();
            case "fixtures" -> Fixtures.run();
            default -> {
                System.err.println("usage: java oracle/FinalSigma.java marks|bounds|tables|fixtures");
                System.exit(2);
            }
        }
    }

    static String jdk() {
        return System.getProperty("java.vendor") + " " + System.getProperty("java.version");
    }

    // ---- the black box

    /** One letter per capital sigma of `s`: f when toLowerCase(ROOT) made it U+03C2, else s. */
    static String marks(String s) {
        String lower = s.toLowerCase(Locale.ROOT);
        StringBuilder m = new StringBuilder();
        int j = 0;
        for (int i = 0; i < s.length(); ) {
            int cp = s.codePointAt(i);
            int lc = lower.codePointAt(j);
            if (cp == SIGMA) m.append(lc == 0x3C2 ? 'f' : 's');
            i += Character.charCount(cp);
            // Every code point lowercases to one code point of the same UTF-16 length but U+0130,
            // which becomes two ("i" and U+0307).
            j += Character.charCount(lc);
            if (cp == 0x130) j++;
        }
        return m.toString();
    }

    static String marks(int[] cps) {
        return marks(text(cps));
    }

    static String text(int[] cps) {
        StringBuilder b = new StringBuilder(cps.length * 2);
        for (int c : cps) b.appendCodePoint(c);
        return b.toString();
    }

    static String hex(int[] cps) {
        StringBuilder b = new StringBuilder();
        for (int c : cps) {
            if (b.length() > 0) b.append(' ');
            b.append(Integer.toHexString(c));
        }
        return b.toString();
    }

    static int[] parseHex(String line) {
        int[] out = new int[16];
        int n = 0, value = 0;
        boolean in = false;
        for (int i = 0; i < line.length(); i++) {
            char ch = line.charAt(i);
            int d = Character.digit(ch, 16);
            if (d >= 0 && ch < 0x80) {
                value = value * 16 + d;
                in = true;
            } else if (in) {
                if (n == out.length) out = Arrays.copyOf(out, n * 2);
                out[n++] = value;
                value = 0;
                in = false;
            }
        }
        if (in) {
            if (n == out.length) out = Arrays.copyOf(out, n + 1);
            out[n++] = value;
        }
        return Arrays.copyOf(out, n);
    }

    static void serve(boolean bounds) throws IOException {
        BufferedReader in = new BufferedReader(new InputStreamReader(System.in, StandardCharsets.UTF_8), 1 << 16);
        PrintWriter out = new PrintWriter(new BufferedWriter(new OutputStreamWriter(System.out, StandardCharsets.UTF_8), 1 << 16));
        out.println("# " + jdk());
        out.flush();
        BreakIterator words = BreakIterator.getWordInstance(Locale.ROOT);
        String line;
        while ((line = in.readLine()) != null) {
            String s = text(parseHex(line));
            if (!bounds) {
                out.println(marks(s));
            } else {
                words.setText(s);
                StringBuilder b = new StringBuilder();
                for (int p = words.first(); p != BreakIterator.DONE; p = words.next()) {
                    if (b.length() > 0) b.append(' ');
                    b.append(p);
                }
                out.println(b);
            }
            // Answer each line at once when the input is interactive, in blocks otherwise.
            if (!in.ready()) out.flush();
        }
        out.flush();
    }

    // ---- the derivation

    static class Tables {
        // Probe characters for the first signature: letters cased and not, of several scripts and
        // planes; digits; combining marks; format and joiner characters; spaces and line ends;
        // every kind of punctuation that might join or split a word; symbols; unassigned, private
        // use and noncharacter code points.
        static final int[] PROBES = {
            0x41, 0x61, 0x3B1, 0x3A3, 0x5D0, 0x628, 0xE01, 0xE81, 0x4E00, 0x3042, 0x30A2, 0xFF71, 0xAC00,
            0x915, 0x301, 0x93E, 0x20DD, 0x200D, 0x200C, 0x200B, 0x2060, 0xFEFF, 0xAD, 0x345, 0x37A,
            0x20, 0xA0, 0x3000, 0xA, 0xD, 0x85, 0x2028, 0x9, 0x1F600, 0x1F1E6, 0x10400, 0x10428, 0x1D400,
            0x20000, 0x1D7CE, 0xE000, 0x378, 0xFFFF, 0xFFFE, 0xFF21, 0xFF10, 0x2160, 0x24B6, 0x2170, 0xB2,
            0x3005, 0x30FC, 0x3099, 0xFF9E, 0x30, 0x660, 0x2E, 0x2C, 0x27, 0x22, 0x2D, 0x5F, 0x3A, 0x3B,
            0x2019, 0x2018, 0x2027, 0x24, 0x25, 0x26, 0x40, 0x2F, 0x23, 0xB7, 0x387, 0x5F3, 0x5F4, 0x66B,
            0x66C, 0x2E2F, 0x1BB, 0x2B0, 0x2B9, 0xAA, 0x1D62, 0x1C5, 0x10780, 0x16EE, 0x600, 0x903, 0x488,
            0xFE33, 0x2010, 0x2014, 0xFE50, 0xFE52, 0xFF0E, 0xFF0C, 0xFF07, 0xE31, 0x1000, 0x1780, 0xF40,
            0x1200, 0x13A0, 0x10A0, 0x531, 0x1E00, 0x2C00, 0xA640, 0x3131, 0x1100, 0x31F0, 0x309D, 0x3021,
            0xFF66, 0xFF70, 0x110BD, 0x13430, 0x11000, 0x104A0, 0x101FD, 0x10140, 0x964, 0x10107, 0x1F3FB,
            0xE0041, 0xE0100, 0x2066
        };

        // Symbol alphabet: classes 0..n-1, then MARK (the sigma being decided).
        static int n;
        static int[][] members;
        static int[] rep;

        static boolean isSurrogate(int c) {
            return c >= 0xD800 && c <= 0xDFFF;
        }

        static void run() throws IOException {
            long t0 = System.currentTimeMillis();
            initialClasses();
            log(t0, "probe classes: " + n);
            Learner l;
            while (true) {
                l = new Learner();
                l.learn();
                log(t0, "automaton: " + l.states + " states over " + n + " classes");
                if (!l.refine()) break;
                log(t0, "classes after refinement: " + n);
            }
            mergeEqualColumns(l);
            log(t0, "classes after merging equal columns: " + n);
            Model m = Model.of(members, l);
            long bad = verify(m);
            log(t0, "verification mismatches: " + bad);
            if (bad != 0) {
                System.err.println("the model does not reproduce toLowerCase; nothing written");
                System.exit(1);
            }
            Files.writeString(Path.of("src/kt_sigma_table.rs"), m.rust(), StandardCharsets.UTF_8);
            log(t0, "wrote src/kt_sigma_table.rs");
        }

        static void log(long t0, String s) {
            System.out.printf("[%5.1fs] %s%n", (System.currentTimeMillis() - t0) / 1000.0, s);
        }

        // Step 1: signatures over the probe templates.
        static void initialClasses() {
            long[][] sig = new long[0x110000][];
            IntStream.rangeClosed(0, 0x10FFFF).parallel().forEach(c -> {
                if (!isSurrogate(c)) sig[c] = signature(c);
            });
            Map<String, List<Integer>> groups = new LinkedHashMap<>();
            for (int c = 0; c <= 0x10FFFF; c++) {
                if (isSurrogate(c)) continue;
                groups.computeIfAbsent(sig[c][0] + ":" + sig[c][1], k -> new ArrayList<>()).add(c);
            }
            setClasses(new ArrayList<>(groups.values()));
        }

        static void setClasses(List<List<Integer>> groups) {
            groups.sort(Comparator.comparingInt(g -> g.get(0)));
            n = groups.size();
            members = new int[n][];
            rep = new int[n];
            for (int i = 0; i < n; i++) {
                members[i] = groups.get(i).stream().mapToInt(Integer::intValue).sorted().toArray();
                rep[i] = members[i][0];
            }
        }

        static long[] signature(int c) {
            int s = SIGMA;
            long[] h = {1469598103934665603L, 17};
            add(h, c, s); add(h, s, c); add(h, c, c, s); add(h, s, c, c);
            for (int k : PROBES) {
                add(h, c, s, k); add(h, c, k, s); add(h, s, c, k); add(h, s, k, c); add(h, k, c, s); add(h, k, s, c);
                add(h, c, c, s, k); add(h, c, c, k, s); add(h, c, s, c, k); add(h, c, k, c, s); add(h, c, s, k, c); add(h, c, k, s, c);
                add(h, s, c, c, k); add(h, k, c, c, s); add(h, s, c, k, c); add(h, k, c, s, c); add(h, s, k, c, c); add(h, k, s, c, c);
                add(h, k, k, c, s); add(h, k, k, s, c); add(h, k, c, k, s); add(h, s, k, c, k); add(h, c, k, k, s); add(h, s, c, k, k);
                add(h, k, c, s, k); add(h, k, s, c, k); add(h, 0x41, k, c, s); add(h, 0x41, c, k, s); add(h, s, k, c, 0x41);
                add(h, s, c, k, 0x41); add(h, 0x41, c, s, k); add(h, k, c, s, 0x41); add(h, 0x41, k, s, c); add(h, c, s, k, 0x41);
            }
            return h;
        }

        static void add(long[] h, int... cps) {
            String m = marks(cps) + "|";
            for (int i = 0; i < m.length(); i++) {
                h[0] = (h[0] ^ m.charAt(i)) * 1099511628211L;
                h[1] = h[1] * 31 + m.charAt(i);
            }
        }

        static int[] codePoints(int[] word) {
            int[] cps = new int[word.length];
            for (int i = 0; i < word.length; i++) cps[i] = word[i] == n ? SIGMA : rep[word[i]];
            return cps;
        }

        static int markAt(int[] word) {
            int at = -1;
            for (int i = 0; i < word.length; i++) {
                if (word[i] != n) continue;
                if (at >= 0) return -1;
                at = i;
            }
            return at;
        }

        /** Whether the sigma at index `at` of `cps` became U+03C2. */
        static boolean finalAt(int[] cps, int at) {
            int nth = 0;
            for (int i = 0; i < at; i++) if (cps[i] == SIGMA) nth++;
            return marks(cps).charAt(nth) == 'f';
        }

        static int[] cat(int[] a, int[] b) {
            int[] r = Arrays.copyOf(a, a.length + b.length);
            System.arraycopy(b, 0, r, a.length, b.length);
            return r;
        }

        static int[] cat(int[] a, int s) {
            int[] r = Arrays.copyOf(a, a.length + 1);
            r[a.length] = s;
            return r;
        }

        // Steps 2 and 3.
        static class Learner {
            final Map<String, Boolean> cache = new HashMap<>();
            final List<int[]> prefixes = new ArrayList<>();
            final List<int[]> suffixes = new ArrayList<>();
            final Set<String> suffixKeys = new HashSet<>();
            int states;
            int[][] next;
            boolean[] accept;
            List<int[]> access;
            final Random random = new Random(20261216L);

            boolean member(int[] w) {
                int at = markAt(w);
                if (at < 0) return false;
                String key = Arrays.toString(w);
                Boolean b = cache.get(key);
                if (b == null) {
                    b = finalAt(codePoints(w), at);
                    cache.put(key, b);
                }
                return b;
            }

            String row(int[] u) {
                StringBuilder b = new StringBuilder(suffixes.size());
                for (int[] e : suffixes) b.append(member(cat(u, e)) ? '1' : '0');
                return b.toString();
            }

            void addSuffixes(int[] w) {
                for (int i = 0; i <= w.length; i++) {
                    int[] s = Arrays.copyOfRange(w, i, w.length);
                    if (suffixKeys.add(Arrays.toString(s))) suffixes.add(s);
                }
            }

            void hypothesis() {
                while (true) {
                    Map<String, Integer> rows = new LinkedHashMap<>();
                    List<int[]> reps = new ArrayList<>();
                    for (int[] p : prefixes) {
                        if (rows.putIfAbsent(row(p), reps.size()) == null) reps.add(p);
                    }
                    int[] open = null;
                    search:
                    for (int[] p : reps) {
                        for (int a = 0; a <= n; a++) {
                            if (!rows.containsKey(row(cat(p, a)))) {
                                open = cat(p, a);
                                break search;
                            }
                        }
                    }
                    if (open != null) {
                        prefixes.add(open);
                        continue;
                    }
                    states = reps.size();
                    next = new int[states][n + 1];
                    accept = new boolean[states];
                    for (int q = 0; q < states; q++) {
                        accept[q] = member(reps.get(q));
                        for (int a = 0; a <= n; a++) next[q][a] = rows.get(row(cat(reps.get(q), a)));
                    }
                    access = reps;
                    return;
                }
            }

            boolean accepts(int[] w) {
                int q = 0;
                for (int a : w) q = next[q][a];
                return accept[q];
            }

            int[] counterexample() {
                for (int len = 1; len <= 4; len++) {
                    int[] w = new int[len];
                    long total = 1;
                    for (int i = 0; i < len; i++) total *= n + 1;
                    for (long x = 0; x < total; x++) {
                        long y = x;
                        for (int i = 0; i < len; i++) {
                            w[i] = (int) (y % (n + 1));
                            y /= n + 1;
                        }
                        if (markAt(w) < 0) continue;
                        if (member(w) != accepts(w)) return w.clone();
                    }
                }
                for (int max : new int[] {12, 30}) {
                    for (int t = 0; t < 1_000_000; t++) {
                        int len = 1 + random.nextInt(max);
                        int[] w = new int[len];
                        for (int i = 0; i < len; i++) w[i] = random.nextInt(n);
                        w[random.nextInt(len)] = n;
                        if (member(w) != accepts(w)) return w;
                    }
                }
                return null;
            }

            void learn() {
                prefixes.add(new int[0]);
                addSuffixes(new int[0]);
                while (true) {
                    hypothesis();
                    int[] w = counterexample();
                    if (w == null) return;
                    addSuffixes(w);
                }
            }

            /** Splits classes whose members answer differently; true when any did. */
            boolean refine() {
                List<List<Integer>> groups = new ArrayList<>();
                boolean split = false;
                for (int k = 0; k < n; k++) {
                    final int cls = k;
                    int[] mm = members[k];
                    // the words u k e that hold one sigma to decide, with the place of k
                    List<int[]> contexts = new ArrayList<>();
                    List<int[]> places = new ArrayList<>();
                    for (int[] u : access) for (int[] e : suffixes) {
                        int[] w = cat(cat(u, cls), e);
                        int at = markAt(w);
                        if (at < 0) continue;
                        contexts.add(codePoints(w));
                        places.add(new int[] {u.length, at});
                    }
                    String[] sig = new String[mm.length];
                    IntStream.range(0, mm.length).parallel().forEach(i -> {
                        StringBuilder b = new StringBuilder(contexts.size());
                        for (int j = 0; j < contexts.size(); j++) {
                            int[] cps = contexts.get(j).clone();
                            cps[places.get(j)[0]] = mm[i];
                            b.append(finalAt(cps, places.get(j)[1]) ? '1' : '0');
                        }
                        sig[i] = b.toString();
                    });
                    Map<String, List<Integer>> bySig = new LinkedHashMap<>();
                    for (int i = 0; i < mm.length; i++) bySig.computeIfAbsent(sig[i], x -> new ArrayList<>()).add(mm[i]);
                    if (bySig.size() > 1) split = true;
                    groups.addAll(bySig.values());
                }
                if (split) setClasses(groups);
                return split;
            }
        }

        // Step 4: merge classes with equal columns, keeping the automaton.
        static void mergeEqualColumns(Learner l) {
            Map<String, List<Integer>> byColumn = new LinkedHashMap<>();
            for (int a = 0; a < n; a++) {
                StringBuilder b = new StringBuilder();
                for (int q = 0; q < l.states; q++) b.append(l.next[q][a]).append(',');
                byColumn.computeIfAbsent(b.toString(), x -> new ArrayList<>()).add(a);
            }
            List<List<Integer>> groups = new ArrayList<>();
            int[] oldOf = new int[byColumn.size()];
            List<List<Integer>> classLists = new ArrayList<>(byColumn.values());
            for (List<Integer> same : classLists) {
                List<Integer> g = new ArrayList<>();
                for (int a : same) for (int c : members[a]) g.add(c);
                Collections.sort(g);
                groups.add(g);
            }
            // keep, for each merged class, one old class to read its column from
            Map<Integer, Integer> firstOf = new HashMap<>();
            for (List<Integer> same : classLists) {
                int smallest = Integer.MAX_VALUE;
                for (int a : same) smallest = Math.min(smallest, members[a][0]);
                firstOf.put(smallest, same.get(0));
            }
            setClasses(groups);
            int[][] next = new int[l.states][n + 1];
            for (int k = 0; k < n; k++) oldOf[k] = firstOf.get(members[k][0]);
            int oldMark = l.next[0].length - 1;
            for (int q = 0; q < l.states; q++) {
                for (int k = 0; k < n; k++) next[q][k] = l.next[q][oldOf[k]];
                next[q][n] = l.next[q][oldMark];
            }
            l.next = next;
        }

        // Step 5.
        static long verify(Model m) {
            long[] bad = new long[1];
            // random strings, several sigmas, random members
            int threads = Runtime.getRuntime().availableProcessors();
            final long perThread = 20_000_000L / threads + 1;
            IntStream.range(0, threads).parallel().forEach(t -> {
                Random r = new Random(1000 + t);
                for (long i = 0; i < perThread; i++) {
                    int len = 1 + r.nextInt(24);
                    int[] cps = new int[len];
                    for (int j = 0; j < len; j++) {
                        if (r.nextInt(5) == 0) {
                            cps[j] = SIGMA;
                        } else {
                            int[] mm = members[r.nextInt(n)];
                            cps[j] = mm[r.nextInt(mm.length)];
                        }
                    }
                    if (!m.marks(cps).equals(marks(cps))) report(bad, cps, m);
                }
            });
            // u c v for one member of every bucket of equal public properties
            Map<String, Integer> buckets = new LinkedHashMap<>();
            for (int c = 0; c <= 0x10FFFF; c++) {
                if (isSurrogate(c)) continue;
                buckets.putIfAbsent(m.classOf(c) + "/" + Character.getType(c) + "/" + Character.UnicodeScript.of(c)
                    + "/" + Character.UnicodeBlock.of(c) + "/" + Character.isUpperCase(c) + Character.isLowerCase(c)
                    + Character.isTitleCase(c) + Character.isAlphabetic(c) + Character.isIdeographic(c)
                    + Character.isIdentifierIgnorable(c) + Character.isMirrored(c) + Character.isDefined(c)
                    + (Character.toLowerCase(c) != c) + (Character.toUpperCase(c) != c)
                    + "/" + Character.getNumericValue(c) + "/" + Character.getDirectionality(c), c);
            }
            int[] picks = buckets.values().stream().mapToInt(Integer::intValue).toArray();
            List<int[]> words = new ArrayList<>();
            words.add(new int[0]);
            for (int x = 0; x <= n; x++) words.add(new int[] {x});
            for (int x = 0; x <= n; x++) for (int y = 0; y <= n; y++) words.add(new int[] {x, y});
            IntStream.range(0, picks.length).parallel().forEach(i -> {
                for (int[] u : words) for (int[] v : words) {
                    int[] w = cat(cat(u, 0), v);
                    int[] cps = codePoints(w);
                    cps[u.length] = picks[i];
                    boolean anySigma = false;
                    for (int c : cps) anySigma |= c == SIGMA;
                    if (!anySigma) continue;
                    if (!m.marks(cps).equals(marks(cps))) report(bad, cps, m);
                }
            });
            System.out.println("verified 20,000,000 random strings and " + picks.length + " property buckets x "
                + words.size() * words.size() + " contexts");
            return bad[0];
        }

        static void report(long[] bad, int[] cps, Model m) {
            synchronized (bad) {
                if (bad[0]++ < 20) {
                    System.out.println("mismatch: " + hex(cps) + " jdk " + marks(cps) + " model " + m.marks(cps));
                }
            }
        }
    }

    /** Classes plus the automaton, as the Rust side runs them. */
    static class Model {
        int classes;        // symbols 0..classes-1; `classes` is the sigma being decided
        int[] runStart;     // ascending first code points of runs of one class
        int[] runClass;
        int[][] next;
        boolean[] accept;
        int[][] members;

        static Model of(int[][] members, Tables.Learner l) {
            Model m = new Model();
            m.classes = members.length;
            m.members = members;
            int[] cls = new int[0x110000];
            Arrays.fill(cls, -1);
            for (int k = 0; k < members.length; k++) for (int c : members[k]) cls[c] = k;
            List<Integer> starts = new ArrayList<>(), kinds = new ArrayList<>();
            int prev = -1;
            for (int c = 0; c <= 0x10FFFF; c++) {
                int k = cls[c];
                if (k < 0) continue; // surrogates join the run before them
                if (k != prev) {
                    starts.add(c);
                    kinds.add(k);
                    prev = k;
                }
            }
            m.runStart = starts.stream().mapToInt(Integer::intValue).toArray();
            m.runClass = kinds.stream().mapToInt(Integer::intValue).toArray();
            // states in breadth-first order from the start state
            int[] order = new int[l.states], newId = new int[l.states];
            Arrays.fill(newId, -1);
            int head = 0, tail = 0;
            order[tail++] = 0;
            newId[0] = 0;
            while (head < tail) {
                int q = order[head++];
                for (int a = 0; a <= m.classes; a++) {
                    int r = l.next[q][a];
                    if (newId[r] < 0) {
                        newId[r] = tail;
                        order[tail++] = r;
                    }
                }
            }
            m.next = new int[tail][m.classes + 1];
            m.accept = new boolean[tail];
            for (int i = 0; i < tail; i++) {
                m.accept[i] = l.accept[order[i]];
                for (int a = 0; a <= m.classes; a++) m.next[i][a] = newId[l.next[order[i]][a]];
            }
            return m;
        }

        int classOf(int c) {
            int lo = 0, hi = runStart.length - 1;
            while (lo < hi) {
                int mid = (lo + hi + 1) >>> 1;
                if (runStart[mid] <= c) lo = mid; else hi = mid - 1;
            }
            return runClass[lo];
        }

        String marks(int[] cps) {
            StringBuilder b = new StringBuilder();
            for (int i = 0; i < cps.length; i++) {
                if (cps[i] != SIGMA) continue;
                int q = 0;
                for (int j = 0; j < cps.length; j++) q = next[q][j == i ? classes : classOf(cps[j])];
                b.append(accept[q] ? 'f' : 's');
            }
            return b.toString();
        }

        int sink(boolean accepting) {
            for (int q = 0; q < next.length; q++) {
                if (accept[q] != accepting) continue;
                // a second sigma to decide never comes (each run decides one), so MARK is ignored
                boolean self = true;
                for (int a = 0; a < classes; a++) self &= next[q][a] == q;
                if (self) return q;
            }
            throw new IllegalStateException("no " + (accepting ? "accepting" : "rejecting") + " sink");
        }

        String rust() {
            if (classes >= 32 || next.length > 255) throw new IllegalStateException("table layout too small");
            StringBuilder rs = new StringBuilder();
            rs.append("// Copyright (c) 2026 LatentJam Project\n");
            rs.append("// SPDX-License-Identifier: Apache-2.0\n\n");
            rs.append("// Generated by oracle/FinalSigma.java (tables) from ").append(jdk()).append("; do not edit.\n");
            rs.append("// Classes and automaton are learned from String.toLowerCase(ROOT)'s answers; see that file.\n");
            rs.append("//\n");
            for (int k = 0; k < classes; k++) {
                int[] mm = members[k];
                StringBuilder ex = new StringBuilder();
                for (int i = 0; i < Math.min(4, mm.length); i++) ex.append(String.format(" U+%04X", mm[i]));
                rs.append(String.format("// class %2d: %7d code points, from%s%n", k, mm.length, ex));
            }
            rs.append("\n/// Input symbol for the capital sigma being decided; classes are `0..MARK`.\n");
            rs.append("pub(crate) const MARK: u8 = ").append(classes).append(";\n\n");
            rs.append("/// State that has decided: the sigma becomes the final U+03C2.\n");
            rs.append("pub(crate) const SETTLED_FINAL: u8 = ").append(sink(true)).append(";\n\n");
            rs.append("/// State that has decided: the sigma becomes U+03C3.\n");
            rs.append("pub(crate) const SETTLED_NOT_FINAL: u8 = ").append(sink(false)).append(";\n\n");
            int mask = 0;
            for (int q = 0; q < next.length; q++) if (accept[q]) mask |= 1 << q;
            rs.append("/// Bit `q` is set when ending in state `q` means the final U+03C2.\n");
            rs.append(String.format("pub(crate) const FINAL_STATES: u32 = 0b%s;%n%n",
                Integer.toBinaryString(mask)));
            // States the automaton can be in before the sigma being decided; a class that sends all of
            // them to one state lets a scan start right after it.
            boolean[] before = new boolean[next.length];
            ArrayDeque<Integer> queue = new ArrayDeque<>(List.of(0));
            before[0] = true;
            while (!queue.isEmpty()) {
                int q = queue.poll();
                for (int a = 0; a < classes; a++) {
                    if (!before[next[q][a]]) {
                        before[next[q][a]] = true;
                        queue.add(next[q][a]);
                    }
                }
            }
            StringBuilder restart = new StringBuilder();
            for (int a = 0; a < classes; a++) {
                int to = -1;
                for (int q = 0; q < next.length; q++) {
                    if (!before[q]) continue;
                    if (to == -1) to = next[q][a];
                    else if (to != next[q][a]) to = -2;
                }
                if (a > 0) restart.append(", ");
                restart.append(to < 0 ? 255 : to);
            }
            rs.append("/// For each class, the state every string ending in it leaves the automaton in before the\n");
            rs.append("/// sigma being decided, whatever came earlier (255: it depends on what came earlier).\n");
            rs.append("pub(crate) static RESTART: [u8; ").append(classes).append("] = [\n    ").append(restart).append(",\n];\n\n");
            rs.append("/// `(first code point << 5) | class` of each run of code points of one class, ascending\n");
            rs.append("/// from U+0000 (surrogates, which a Rust string never holds, belong to the run before them).\n");
            rs.append("pub(crate) static CLASS_RUNS: [u32; ").append(runStart.length).append("] = [\n");
            for (int i = 0; i < runStart.length; i += 8) {
                rs.append("   ");
                for (int j = i; j < Math.min(i + 8, runStart.length); j++) {
                    rs.append(String.format(" 0x%08X,", (runStart[j] << 5) | runClass[j]));
                }
                rs.append('\n');
            }
            rs.append("];\n\n");
            rs.append("/// `NEXT[state][symbol]`; the start state is 0.\n");
            rs.append("pub(crate) static NEXT: [[u8; ").append(classes + 1).append("]; ").append(next.length).append("] = [\n");
            for (int[] row : next) {
                StringBuilder b = new StringBuilder();
                for (int a = 0; a < row.length; a++) {
                    if (a > 0) b.append(", ");
                    b.append(row[a]);
                }
                // rustfmt's layout: a row wider than 60 columns goes on a line of its own
                if (b.length() + 2 > 60) rs.append("    [\n        ").append(b).append(",\n    ],\n");
                else rs.append("    [").append(b).append("],\n");
            }
            rs.append("];\n");
            return rs.toString();
        }

        /** Reads the generated Rust table back. */
        static Model read(Path path) throws IOException {
            String rs = Files.readString(path);
            Model m = new Model();
            m.classes = Integer.parseInt(find(rs, "const MARK: u8 = (\\d+);"));
            String runs = between(rs, "CLASS_RUNS: [u32;", "];");
            Matcher x = Pattern.compile("0x([0-9A-F]{8})").matcher(runs.substring(runs.indexOf('=')));
            List<Integer> packed = new ArrayList<>();
            while (x.find()) packed.add(Integer.parseInt(x.group(1), 16));
            m.runStart = packed.stream().mapToInt(v -> v >>> 5).toArray();
            m.runClass = packed.stream().mapToInt(v -> v & 31).toArray();
            String table = between(rs, "pub(crate) static NEXT:", "];\n");
            table = table.substring(table.indexOf("= [") + 3);
            List<int[]> rows = new ArrayList<>();
            Matcher r = Pattern.compile("\\[([0-9,\\s]+)\\]").matcher(table);
            while (r.find()) {
                rows.add(Arrays.stream(r.group(1).trim().split("[,\\s]+")).mapToInt(Integer::parseInt).toArray());
            }
            m.next = rows.toArray(new int[0][]);
            int mask = Integer.parseInt(find(rs, "FINAL_STATES: u32 = 0b([01]+);"), 2);
            m.accept = new boolean[m.next.length];
            for (int q = 0; q < m.next.length; q++) m.accept[q] = (mask >> q & 1) != 0;
            List<List<Integer>> mem = new ArrayList<>();
            for (int k = 0; k < m.classes; k++) mem.add(new ArrayList<>());
            for (int c = 0; c <= 0x10FFFF; c++) if (!Tables.isSurrogate(c)) mem.get(m.classOf(c)).add(c);
            m.members = new int[m.classes][];
            for (int k = 0; k < m.classes; k++) m.members[k] = mem.get(k).stream().mapToInt(Integer::intValue).toArray();
            return m;
        }

        static String find(String s, String regex) {
            Matcher x = Pattern.compile(regex).matcher(s);
            if (!x.find()) throw new IllegalStateException("not in the table: " + regex);
            return x.group(1);
        }

        static String between(String s, String from, String to) {
            int a = s.indexOf(from);
            int b = s.indexOf(to, a);
            return s.substring(a, b);
        }
    }

    // ---- the fixture

    static class Fixtures {
        static final Random R = new Random(20261216L);
        static Model m;

        static int member(int k) {
            int[] mm = m.members[k];
            // Mostly assigned characters, now and then any member (most of class 0 is unassigned).
            for (int tries = 0; tries < 8; tries++) {
                int c = mm[R.nextInt(mm.length)];
                if (Character.isDefined(c) || tries == 7) return c;
            }
            return mm[0];
        }

        /** Symbols to code points: a class gets a member, MARK the capital sigma. */
        static int[] realise(int[] word) {
            int[] cps = new int[word.length];
            for (int i = 0; i < word.length; i++) cps[i] = word[i] == m.classes ? SIGMA : member(word[i]);
            return cps;
        }

        static void run() throws IOException {
            m = Model.read(Path.of("src/kt_sigma_table.rs"));
            int c = m.classes, s = m.classes;
            List<int[]> words = new ArrayList<>();
            // every ordered pair of classes around a sigma
            for (int x = 0; x < c; x++) for (int y = 0; y < c; y++) {
                words.add(new int[] {x, s, y});
                words.add(new int[] {x, y, s});
                words.add(new int[] {s, x, y});
            }
            // every class before a sigma with every two after it
            for (int x = 0; x < c; x++) for (int y = 0; y < c; y++) for (int z = 0; z < c; z++) {
                words.add(new int[] {x, s, y, z});
            }
            // a characteristic sample of the automaton: every state's access word, every symbol,
            // then each of a set of suffixes that tells every two states apart
            List<int[]> access = accessWords();
            for (int[] u : access) for (int a = 0; a <= c; a++) for (int[] e : separatingSuffixes()) {
                int[] w = Tables.cat(Tables.cat(u, a), e);
                int marks = 0;
                for (int v : w) if (v == s) marks++;
                if (marks >= 1) words.add(w);
            }
            // random strings of 1-24 code points with several sigmas
            for (int i = 0; i < 1500; i++) {
                int len = 1 + R.nextInt(24);
                int[] w = new int[len];
                for (int j = 0; j < len; j++) w[j] = R.nextInt(4) == 0 ? s : R.nextInt(c);
                w[R.nextInt(len)] = s;
                words.add(w);
            }
            StringBuilder out = new StringBuilder();
            out.append("# input as hex code points; for each U+03A3 in it, f when String.toLowerCase(ROOT) gave U+03C2, s for U+03C3\n");
            out.append("# ").append(jdk()).append("; written by oracle/FinalSigma.java fixtures\n");
            // members of each class for the differential test: the first of each general category, and
            // four assigned ones spread over the class
            out.append("# classes:");
            for (int k = 0; k < c; k++) {
                out.append(k == 0 ? " " : " | ");
                int[] mm = Arrays.stream(m.members[k]).filter(Character::isDefined).toArray();
                if (mm.length == 0) mm = m.members[k];
                List<Integer> picked = new ArrayList<>();
                Set<Integer> types = new HashSet<>();
                for (int c2 : m.members[k]) if (types.add(Character.getType(c2))) picked.add(c2);
                for (int q = 0; q < 4; q++) {
                    int pick = mm[(int) ((long) mm.length * q / 4)];
                    if (!picked.contains(pick)) picked.add(pick);
                }
                StringBuilder b = new StringBuilder();
                for (int p : picked) b.append(b.length() > 0 ? " " : "").append(Integer.toHexString(p));
                out.append(b);
            }
            out.append('\n');
            Set<String> seen = new HashSet<>();
            int lines = 0, disagree = 0;
            for (int[] w : words) {
                int[] cps = realise(w);
                String key = hex(cps);
                if (!seen.add(key)) continue;
                String jdk = marks(cps);
                if (!jdk.equals(m.marks(cps))) disagree++;
                out.append(key).append(';').append(jdk).append('\n');
                lines++;
            }
            Files.writeString(Path.of("tests/fixtures/jdk_sigma.txt"), out.toString(), StandardCharsets.UTF_8);
            System.out.println("wrote " + lines + " strings, " + out.length() + " bytes; the table disagrees on " + disagree);
        }

        static List<int[]> accessWords() {
            int states = m.next.length;
            int[][] word = new int[states][];
            word[0] = new int[0];
            ArrayDeque<Integer> queue = new ArrayDeque<>(List.of(0));
            while (!queue.isEmpty()) {
                int q = queue.poll();
                for (int a = 0; a <= m.classes; a++) {
                    int r = m.next[q][a];
                    if (word[r] == null) {
                        word[r] = Tables.cat(word[q], a);
                        queue.add(r);
                    }
                }
            }
            return Arrays.asList(word);
        }

        static List<int[]> separating;

        /** Shortest words telling states apart, greedily reduced to a set that separates every pair. */
        static List<int[]> separatingSuffixes() {
            if (separating != null) return separating;
            int states = m.next.length;
            List<int[]> candidates = new ArrayList<>();
            for (int p = 0; p < states; p++) for (int q = p + 1; q < states; q++) {
                int[] w = shortestSeparating(p, q);
                if (w != null) candidates.add(w);
            }
            List<int[]> chosen = new ArrayList<>();
            boolean[][] apart = new boolean[states][states];
            while (true) {
                int[] best = null;
                int bestGain = 0;
                for (int[] w : candidates) {
                    int gain = 0;
                    for (int p = 0; p < states; p++) for (int q = p + 1; q < states; q++) {
                        if (!apart[p][q] && run(p, w) != run(q, w)) gain++;
                    }
                    if (gain > bestGain) { bestGain = gain; best = w; }
                }
                if (best == null) break;
                chosen.add(best);
                for (int p = 0; p < states; p++) for (int q = p + 1; q < states; q++) {
                    if (run(p, best) != run(q, best)) apart[p][q] = true;
                }
            }
            separating = chosen;
            return chosen;
        }

        static boolean run(int q, int[] w) {
            for (int a : w) q = m.next[q][a];
            return m.accept[q];
        }

        static int[] shortestSeparating(int p, int q) {
            int states = m.next.length;
            int[][][] word = new int[states][states][];
            ArrayDeque<int[]> queue = new ArrayDeque<>();
            word[p][q] = new int[0];
            queue.add(new int[] {p, q});
            while (!queue.isEmpty()) {
                int[] pq = queue.poll();
                int[] w = word[pq[0]][pq[1]];
                if (m.accept[pq[0]] != m.accept[pq[1]]) return w;
                for (int a = 0; a <= m.classes; a++) {
                    int x = m.next[pq[0]][a], y = m.next[pq[1]][a];
                    if (word[x][y] == null) {
                        word[x][y] = Tables.cat(w, a);
                        queue.add(new int[] {x, y});
                    }
                }
            }
            return null;
        }
    }
}
