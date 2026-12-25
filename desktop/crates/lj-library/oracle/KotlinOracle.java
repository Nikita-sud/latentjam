// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Differential oracle: runs the app's own Kotlin library code (the JVM jar the Gradle build makes)
// on seeded random inputs and writes the inputs with every answer to
// tests/fixtures/kotlin_oracle.txt. tests/kotlin_oracle_test.rs reads the inputs back, runs the Rust
// port and compares answer by answer.
//
// Run from the crate folder (paths are the monorepo's; adjust KT to the checkout):
//   KT=../../..                         # the monorepo root holding core/
//   STD=$(find ~/.gradle -name 'kotlin-stdlib-2.3.10.jar' | head -1)
//   java -cp "$KT/core/library/build/libs/library-desktop.jar:$KT/core/smart/build/libs/smart-desktop.jar:$STD" \
//        oracle/KotlinOracle.java
//
// Text format, one record per line, fields split by one space. A string is "~" for null or "="
// followed by its UTF-8 bytes with every byte outside [A-Za-z0-9._/:-] written %XX. A list is its
// items joined by "," ("-" when empty).

import io.github.nikitasud.latentjam.library.*;
import io.github.nikitasud.latentjam.smart.TrackDescriptor;
import io.github.nikitasud.latentjam.smart.TrackTypesKt;

import java.io.PrintWriter;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.*;
import java.util.function.Function;

public class KotlinOracle {
    static final Random R = new Random(20261214L);
    static PrintWriter out;
    static Method trackIdOf;   // TrackDescriptor.getId-...: the inline class's String
    static Method boxTrackId;  // TrackId.box-impl(String)
    static Method unboxTrackId;
    static Method factory;     // TrackTypesKt.TrackDescriptor(...), name-mangled for the inline TrackId

    static final String[] WORDS = {
        "The Beatles", "beatles", "Beatles", "the the", "A", "a", "Ä", "ä", "Æther", "Élan", "elan",
        "İstanbul", "istanbul", "ΣΟΦΟΣ", "σοφος", "Ǆungla", "ß", "SS", "Ⅻ Twelve", "٣ three", "Track 01",
        "track 1", "Track 10", "Track 2", "(intro)", "#1", "¡Hola", "Ölçü", "東京", "가나", "Кино", "кино",
        "Ёлка", "Елка", "Alpha feat. Beta", "A & B", "A, B", "AC/DC", "µ-Ziq", "Ștefan", "Łódź",
        "😀 smile", "private", "�bad", " leading", "trailing ", "  ", "", "x́", "Ǳ",
        "ﬁre", "Ｆｕｌｌ", "10", "9", "09", "1.5", "Vol. 2", "Vol. 10", "​zero", "Ω", "ω", "ǅ",
        "Ἀθῆναι", "ᾳ", "ᾼ", "ﬀ", "ǰ", "ŉ", "Various Artists", "Unknown", "<unknown>", "Mötley Crüe",
        "\t tab", "Ꞵ", "Ⓐ circle", "Ⅰ", "ⅰ", "𝔄 fraktur", "Ⓩ", "ſ", "K", "Å",
    };
    static final String[] GENRES = {"Rock", "rock", "Pop; Rock", "Jazz", "Électro", "Hip-Hop/Rap",
        "Rock/Pop", "Folk, Rock", "", "  ", "Классика", "Pop;Rock", "J-Pop"};
    static final String[] FOLDERS = {"Music", "Music/A", "Music/a", "Music/A/B", "Music/A/B/C", "",
        "Download", "Music/Ä", "Music/10", "Music/9", "/Music/x/", "Music//y", "Музыка/Кино", "Music/😀",
        "Music/", "a/b/c/d"};
    static final String[] VOLUMES = {"external_primary", "1234-ABCD", "sd", "abcd-1234", "5A2B-C3D4"};

    public static void main(String[] args) throws Exception {
        trackIdOf = TrackDescriptor.class.getMethod(idGetterName());
        for (Method m : TrackTypesKt.class.getMethods()) {
            if (m.getName().startsWith("TrackDescriptor-") && !m.getName().endsWith("$default")) factory = m;
        }
        Class<?> trackIdClass = Class.forName("io.github.nikitasud.latentjam.smart.TrackId");
        boxTrackId = trackIdClass.getMethod("box-impl", String.class);
        unboxTrackId = trackIdClass.getMethod("unbox-impl");
        try (PrintWriter w = new PrintWriter(Files.newBufferedWriter(Path.of("tests/fixtures/kotlin_oracle.txt"), StandardCharsets.UTF_8))) {
            out = w;
            out.println("# Written by oracle/KotlinOracle.java from the app's Kotlin library jar; "
                + System.getProperty("java.vendor") + " " + System.getProperty("java.version"));
            scalars();
            for (int i = 0; i < 66; i++) library(i);
            playlists();
            scanCaches();
        }
    }

    static String idGetterName() {
        for (Method m : TrackDescriptor.class.getMethods()) if (m.getName().startsWith("getId")) return m.getName();
        throw new IllegalStateException("no id getter");
    }

    // ---------------------------------------------------------------- encoding

    static String e(String s) {
        if (s == null) return "~";
        StringBuilder b = new StringBuilder("=");
        for (byte x : s.getBytes(StandardCharsets.UTF_8)) {
            int c = x & 0xFF;
            if ((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '.' || c == '_' || c == '/' || c == ':' || c == '-') {
                b.append((char) c);
            } else {
                b.append('%').append(String.format("%02X", c));
            }
        }
        return b.toString();
    }

    static String n(Object o) { return o == null ? "~" : o.toString(); }

    static String list(List<String> items) {
        if (items.isEmpty()) return "-";
        StringBuilder b = new StringBuilder();
        for (String s : items) { if (b.length() > 0) b.append(','); b.append(e(s)); }
        return b.toString();
    }

    static String id(TrackDescriptor t) {
        try { return (String) trackIdOf.invoke(t); } catch (Exception x) { throw new RuntimeException(x); }
    }

    static Object boxed(String id) {
        try { return boxTrackId.invoke(null, id); } catch (Exception x) { throw new RuntimeException(x); }
    }

    static String unboxed(Object id) {
        try { return (String) unboxTrackId.invoke(id); } catch (Exception x) { throw new RuntimeException(x); }
    }

    static String ids(List<? extends TrackDescriptor> tracks) {
        List<String> l = new ArrayList<>();
        for (TrackDescriptor t : tracks) l.add(id(t));
        return list(l);
    }

    // ---------------------------------------------------------------- random values

    static <T> T pick(T[] a) { return a[R.nextInt(a.length)]; }
    static boolean p(double chance) { return R.nextDouble() < chance; }

    static String word() {
        if (p(0.08)) return null;
        String w = pick(WORDS);
        if (p(0.25)) w = w + " " + pick(WORDS);
        if (p(0.1)) w = w + " " + R.nextInt(30);
        return w;
    }

    static String text() {
        // Random code units from tricky ranges, surrogate pairs kept whole.
        int len = R.nextInt(7);
        StringBuilder b = new StringBuilder();
        for (int i = 0; i < len; i++) {
            switch (R.nextInt(9)) {
                case 0 -> b.append((char) ('0' + R.nextInt(10)));
                case 1 -> b.append((char) ('a' + R.nextInt(4)));
                case 2 -> b.append((char) ('A' + R.nextInt(4)));
                case 3 -> b.appendCodePoint(0xC0 + R.nextInt(0x180));
                case 4 -> b.appendCodePoint(new int[]{0x0660, 0x0663, 0x06F5, 0x0966, 0xFF11, 0x1D7CE, 0x2160, 0x00B2, 0x00BD}[R.nextInt(9)]);
                case 5 -> b.appendCodePoint(new int[]{0x1F600, 0x10400, 0xE000, 0xFFFD, 0xFFFF, 0x20000, 0x1D400}[R.nextInt(7)]);
                case 6 -> b.append(new String[]{" ", "  ", ".", "-", "_", "(", "#", "'", "\t"}[R.nextInt(9)]);
                case 7 -> b.appendCodePoint(0x0300 + R.nextInt(0x70));
                default -> b.append(pick(WORDS));
            }
        }
        return b.toString();
    }

    static Integer smallInt(int bound, double nullChance) { return p(nullChance) ? null : R.nextInt(bound); }
    static Long time() { return p(0.15) ? null : 1_700_000_000_000L + R.nextInt(40) * 86_400_000L; }

    // ---------------------------------------------------------------- tracks

    record T(String id, String title, String artist, String album, String genre, Long durationMs,
             String artworkUri, Long addedAtMs, String folderPath, Integer year, List<String> artists,
             Integer originalYear, Long sizeBytes, String fileName, Integer trackNumber, Integer discNumber,
             String albumArtist, String albumArtworkUri, String storageVolume, Long modifiedAtMs,
             String scannerAlbum) {
        TrackDescriptor build() {
            try {
                return (TrackDescriptor) factory.invoke(null, id, title, artist, album, genre, durationMs, null,
                artworkUri, addedAtMs, folderPath, year, null, null, artists, originalYear, sizeBytes,
                fileName, null, trackNumber, discNumber, albumArtist, albumArtworkUri, storageVolume,
                modifiedAtMs, scannerAlbum);
            } catch (Exception x) {
                throw new RuntimeException(x);
            }
        }

        String line() {
            return String.join(" ", "T", e(id), e(title), e(artist), e(album), e(genre), n(durationMs),
                e(artworkUri), n(addedAtMs), e(folderPath), n(year), list(artists), n(originalYear), n(sizeBytes),
                e(fileName), n(trackNumber), n(discNumber), e(albumArtist), e(albumArtworkUri), e(storageVolume),
                n(modifiedAtMs), e(scannerAlbum));
        }
    }

    static T randomTrack(int index, List<T> before, String[] albums, String[] artists) {
        String id = (!before.isEmpty() && p(0.03)) ? before.get(R.nextInt(before.size())).id() : "t" + index;
        String album = p(0.1) ? null : pick(albums);
        String artist = p(0.1) ? null : pick(artists);
        List<String> credited = new ArrayList<>();
        if (p(0.3)) { credited.add(pick(artists)); if (p(0.5)) credited.add(pick(artists)); }
        String folder = p(0.08) ? null : pick(FOLDERS);
        String volume = p(0.5) ? null : pick(VOLUMES);
        return new T(id, word(), artist, album, p(0.15) ? null : pick(GENRES),
            p(0.1) ? null : (long) R.nextInt(400_000), p(0.3) ? null : "art:" + R.nextInt(4),
            time(), folder, p(0.25) ? null : 1990 + R.nextInt(6), credited, p(0.8) ? null : 1980 + R.nextInt(10),
            p(0.2) ? null : (long) R.nextInt(1000), p(0.2) ? null : (R.nextInt(20) + " " + pick(WORDS) + ".flac"),
            smallInt(14, 0.3), smallInt(3, 0.6), p(0.7) ? null : pick(artists), p(0.8) ? null : "cover:" + R.nextInt(3),
            volume, time(), p(0.9) ? null : pick(albums));
    }

    // ---------------------------------------------------------------- scalar functions

    static void scalars() {
        for (int i = 0; i < 4000; i++) {
            String a = p(0.5) ? text() : nz(word());
            String b = p(0.3) ? a + text() : (p(0.5) ? text() : nz(word()));
            out.println("nat " + e(a) + " " + e(b) + " " + Integer.signum(NaturalOrderKt.compareNatural(a, b))
                + " " + Integer.signum(a.compareTo(b)));
        }
        for (int i = 0; i < 3000; i++) {
            String s = p(0.5) ? text() : word();
            String sortKey = SongSorting.INSTANCE.sortKey(s);
            String bucket = SongSorting.INSTANCE.bucket(s);
            String shelved = SongSorting.INSTANCE.shelvedName$library(s);
            String fold = s == null ? null : AlphabetFold.INSTANCE.fold(s);
            out.println("key " + e(s) + " " + e(sortKey) + " " + e(bucket) + " " + e(shelved) + " " + e(fold));
        }
        for (int i = 0; i < 1500; i++) {
            String a = p(0.5) ? text() : nz(word());
            String b = p(0.5) ? text() : nz(word());
            out.println("follows " + e(a) + " " + e(b) + " " + SongSorting.INSTANCE.followsInTitleOrder(a, b));
        }
        for (int i = 0; i < 800; i++) {
            String volume = p(0.3) ? null : (p(0.3) ? text() : pick(VOLUMES));
            String folder = p(0.15) ? null : (p(0.4) ? text().replace(' ', '/') : pick(FOLDERS));
            FolderPlace place = FolderTree.Companion.locate(volume, folder);
            out.println("locate " + e(volume) + " " + e(folder) + " " + e(place.getVolume()) + " " + e(place.getPath())
                + " " + e(FolderTree.Companion.keyOf(volume, folder == null ? "" : folder)));
        }
        String[] pool = {"a", "b", "c", "d", "x"};
        for (int i = 0; i < 500; i++) {
            List<String> added = new ArrayList<>(), tracks = new ArrayList<>();
            for (int k = R.nextInt(6); k > 0; k--) added.add(pick(pool));
            for (int k = R.nextInt(6); k > 0; k--) tracks.add(pick(pool));
            out.println("reconcile " + list(added) + " " + list(tracks) + " "
                + list(PlaylistKt.reconcilePlaylistAddedOrder(added, tracks)));
        }
    }

    static String nz(String s) { return s == null ? "" : s; }

    // ---------------------------------------------------------------- one library

    static void library(int index) throws Exception {
        int size = index < 5 ? index : 5 + R.nextInt(index < 62 ? 40 : 160);
        String[] albums = new String[1 + R.nextInt(6)];
        for (int i = 0; i < albums.length; i++) albums[i] = nz(word());
        String[] artists = new String[1 + R.nextInt(6)];
        for (int i = 0; i < artists.length; i++) artists[i] = nz(word());
        List<T> raw = new ArrayList<>();
        for (int i = 0; i < size; i++) raw.add(randomTrack(i, raw, albums, artists));
        List<TrackDescriptor> tracks = new ArrayList<>();
        out.println("L " + index + " " + size);
        for (T t : raw) { out.println(t.line()); tracks.add(t.build()); }

        Set<String> known = new HashSet<>();
        for (String a : artists) if (p(0.5)) known.add(a);
        out.println("known " + list(new ArrayList<>(new TreeSet<>(known))));
        catalog("cat", LibraryCatalog.Companion.build(tracks, null));
        LibraryCatalog catalog = LibraryCatalog.Companion.build(tracks, known::contains);
        catalog("catk", catalog);

        for (SongSort by : SongSort.values()) for (SongSortDirection d : SongSortDirection.values()) {
            out.println("songs " + by + " " + d + " " + ids(SongSorting.INSTANCE.sort(tracks, by, d)));
            StringBuilder b = new StringBuilder("songsec " + by + " " + d);
            for (SongSection s : SongSorting.INSTANCE.sections(tracks, by, d)) b.append(' ').append(e(s.getBucket())).append('|').append(ids(s.getTracks()));
            out.println(b);
        }
        for (AlbumSort by : AlbumSort.values()) for (SongSortDirection d : SongSortDirection.values()) {
            // Albums by their place in the "catk" list.
            List<String> keys = new ArrayList<>();
            for (AlbumGroup a : AlbumSorting.INSTANCE.sort(catalog.getAlbums(), by, d)) keys.add(Integer.toString(catalog.getAlbums().indexOf(a)));
            out.println("albums " + by + " " + d + " " + String.join(",", keys));
            StringBuilder b = new StringBuilder("albumsec " + by + " " + d);
            for (AlbumSection s : AlbumSorting.INSTANCE.sections(catalog.getAlbums(), by, d)) {
                List<String> k = new ArrayList<>();
                for (AlbumGroup a : s.getAlbums()) k.add(Integer.toString(catalog.getAlbums().indexOf(a)));
                b.append(' ').append(e(s.getBucket())).append('|').append(String.join(",", k));
            }
            out.println(b);
        }

        // Plays: a stable function of the id, given as a map in track order.
        LinkedHashMap<Object, Integer> plays = new LinkedHashMap<>();
        LinkedHashMap<Object, Long> lastPlayed = new LinkedHashMap<>();
        List<Object> favorites = new ArrayList<>();
        StringBuilder playLine = new StringBuilder("plays");
        StringBuilder lastLine = new StringBuilder("lastplayed");
        StringBuilder favLine = new StringBuilder("favorites");
        for (T t : raw) {
            if (p(0.6)) { int c = R.nextInt(5); plays.put(boxed(t.id()), c); playLine.append(' ').append(e(t.id())).append(':').append(c); }
            if (p(0.5)) { long at = 1000L * R.nextInt(5); lastPlayed.put(boxed(t.id()), at); lastLine.append(' ').append(e(t.id())).append(':').append(at); }
            if (p(0.2)) { favorites.add(boxed(t.id())); favLine.append(' ').append(e(t.id())); }
        }
        if (p(0.3)) { favorites.add(boxed("gone")); favLine.append(' ').append(e("gone")); }
        out.println(playLine);
        out.println(lastLine);
        out.println(favLine);
        @SuppressWarnings("unchecked")
        Map<io.github.nikitasud.latentjam.smart.TrackId, Integer> playsMap = (Map) plays;
        @SuppressWarnings("unchecked")
        Map<io.github.nikitasud.latentjam.smart.TrackId, Long> lastMap = (Map) lastPlayed;
        @SuppressWarnings("unchecked")
        List<io.github.nikitasud.latentjam.smart.TrackId> favList = (List) favorites;
        kotlin.jvm.functions.Function1<io.github.nikitasud.latentjam.smart.TrackId, Integer> playsOf =
            tid -> plays.getOrDefault(tid, 0);
        for (PlaylistSort by : PlaylistSort.values()) for (SongSortDirection d : SongSortDirection.values()) for (boolean newest : new boolean[]{false, true}) {
            out.println("plsort " + by + " " + d + " " + newest + " "
                + ids(PlaylistSorting.INSTANCE.sort(tracks, by, d, newest, playsOf)));
        }
        StringBuilder auto = new StringBuilder("auto");
        for (AutoPlaylist a : AutoPlaylists.INSTANCE.build(tracks, playsMap, lastMap, favList, List.of())) auto.append(' ').append(a.getKind()).append('|').append(ids(a.getTracks()));
        out.println(auto);

        out.println("albumorder " + ids(LibraryCatalog.Companion.inAlbumOrder(tracks)));
        out.println("folderorder " + ids(LibraryCatalog.Companion.inFolderOrder(tracks)));
        out.println("year " + n(LibraryCatalog.Companion.releaseYear(tracks)));
        StringBuilder keys = new StringBuilder("albumkeys");
        Map<io.github.nikitasud.latentjam.smart.TrackId, String> albumKeys = LibraryCatalog.Companion.albumKeys(tracks);
        TreeMap<String, String> sortedKeys = new TreeMap<>();
        for (Map.Entry<?, String> en : albumKeys.entrySet()) sortedKeys.put(unboxed(en.getKey()), en.getValue());
        for (Map.Entry<String, String> en : sortedKeys.entrySet()) keys.append(' ').append(e(en.getKey())).append('|').append(e(en.getValue()));
        out.println(keys);
        StringBuilder titleKeys = new StringBuilder("titlekeys");
        for (TrackDescriptor t : tracks) titleKeys.append(' ').append(e(LibraryCatalog.Companion.albumTitleKey(t)));
        out.println(titleKeys);
        StringBuilder releases = new StringBuilder("releases");
        for (List<TrackDescriptor> r : LibraryCatalog.Companion.separateReleases(tracks)) releases.append(' ').append(ids(r));
        out.println(releases);

        // Folder tree: default build, dumped node by node, then every FolderSort's orders.
        FolderTree tree = FolderTree.Companion.build(tracks, LibraryCatalog.Companion.getFOLDER_TRACK_ORDER());
        out.println("spans " + tree.getSpansVolumes());
        dumpNode(tree, tree.getRoot());
        for (FolderSort by : FolderSort.values()) for (SongSortDirection d : SongSortDirection.values()) {
            java.util.Comparator<TrackDescriptor> order = FolderSortingKt.trackOrder(by, d);
            FolderTree sorted = FolderTree.Companion.build(tracks, order);
            out.println("treeorder " + by + " " + d + " " + ids(sorted.getRoot().allTracks(SongSortDirection.ASCENDING))
                + " " + ids(sorted.getRoot().allTracks(SongSortDirection.DESCENDING)));
            out.println("playorder " + by + " " + d + " " + ids(FolderTree.Companion.inPlayOrder(tracks, d, order)));
        }
        List<String> probes = new ArrayList<>();
        for (int i = 0; i < 6; i++) {
            String v = p(0.5) ? null : pick(VOLUMES);
            String f = p(0.2) ? "" : pick(FOLDERS);
            probes.add(FolderTree.Companion.keyOf(v, f));
            if (p(0.3)) probes.add(FolderTree.Companion.keyOf(v, f) + "/zz");
        }
        probes.add("");
        probes.add(null);
        for (String key : probes) {
            out.println("probe " + e(key) + " " + e(tree.nearest(key).getKey())
                + (key == null ? "" : " " + FolderTreeLookupKt.holdsFolder(FolderTree.Companion, tracks, key)
                    + " " + FolderTreeLookupKt.holdsTracksIn(FolderTree.Companion, tracks, key)));
        }
    }

    static void catalog(String tag, LibraryCatalog c) {
        out.println(tag + " songs " + ids(c.getSongs()));
        for (AlbumGroup a : c.getAlbums()) out.println(tag + " album " + e(a.getKey()) + " " + e(a.getTitle()) + " " + e(a.getArtist()) + " " + e(a.getArtworkUri()) + " " + ids(a.getTracks()));
        for (ArtistGroup a : c.getArtists()) out.println(tag + " artist " + e(a.getName()) + " " + a.getAlbumCount() + " " + ids(a.getTracks()));
        for (GenreGroup g : c.getGenres()) out.println(tag + " genre " + e(g.getName()) + " " + ids(g.getTracks()));
        for (FolderGroup f : c.getFolders()) out.println(tag + " folder " + e(f.getPath()) + " " + e(f.getName()) + " " + ids(f.getTracks()));
        out.println(tag + " end");
    }

    static void dumpNode(FolderTree tree, FolderNode node) {
        List<String> trail = new ArrayList<>();
        for (FolderNode t : tree.trail(node)) trail.add(t.getKey());
        List<String> asc = new ArrayList<>(), desc = new ArrayList<>();
        for (FolderNode c : node.folders(SongSortDirection.ASCENDING)) asc.add(c.getKey());
        for (FolderNode c : node.folders(SongSortDirection.DESCENDING)) desc.add(c.getKey());
        out.println("node " + e(node.getKey()) + " " + e(node.getVolume()) + " " + e(node.getPath()) + " " + e(node.getName())
            + " " + node.isVolumeRoot() + " " + node.isLibraryRoot() + " " + node.getTrackCount() + " " + ids(node.getTracks())
            + " " + list(asc) + " " + list(desc) + " " + list(trail) + " " + (tree.node(node.getKey()) == node));
        for (FolderNode c : node.getFolders()) dumpNode(tree, c);
    }

    // ---------------------------------------------------------------- playlists

    static void playlists() {
        String[] idPool = {"a", "b", "c", "Кино", "b,\u001f", "", " ", "😀", "x y"};
        for (int i = 0; i < 400; i++) {
            List<String> tracks = new ArrayList<>(), added = new ArrayList<>();
            for (int k = R.nextInt(5); k > 0; k--) tracks.add(pick(idPool));
            for (int k = R.nextInt(5); k > 0; k--) added.add(pick(idPool));
            Playlist pl = new Playlist(p(0.1) ? "" : "p" + R.nextInt(5) + (p(0.2) ? pick(idPool) : ""),
                p(0.5) ? text() : nz(word()), tracks, p(0.1) ? -R.nextInt(5) : R.nextInt(1_000_000),
                p(0.5), p(0.5) ? null : (p(0.2) ? " " : text()), added);
            String line = PlaylistSerializer.INSTANCE.serialize(pl);
            out.println("plser " + e(pl.getId()) + " " + e(pl.getName()) + " " + list(pl.getTrackIds()) + " "
                + pl.getCreatedAtMs() + " " + pl.getIncludeInSmart() + " " + e(pl.getCustomArtworkRef()) + " "
                + list(pl.getAddedTrackIds()) + " " + e(line));
            parseCase(line);
            parseCase(mutate(line));
            parseCase(mutate(mutate(line)));
        }
        String[] legacy = {"legacy\u001fOld Mix\u001f7\u001fa,b", "v2\u001f6c6567616379\u001f4f6c64204d6978\u001f7\u001f61,62",
            "v3\u001f6c\u001f4f\u001f7\u001f61\u001f1", "v3\u001f6c\u001f4f\u001f7\u001f61\u001fyes", "\u001f\u001f\u001f",
            "v2\u001f\u001f4f\u001f7\u001f", "v5\u001f6c\u001f\u001f-1\u001f\u001f0\u001f\u001f", "v4\u001f6C\u001f4F\u001f7\u001f61\u001f1\u001f",
            "v5\u001f6c\u001f4f\u001f7\u001f61\u001f1\u001fzz\u001f62", "v1\u001fname\u001f7\u001f", "a\u001fb\u001f+7\u001fc",
            "v2\u001f6\u001f4f\u001f7\u001f61", "v5\u001f6c\u001f4f\u001f7\u001f61,,62\u001f0\u001f\u001f61,62,63"};
        for (String l : legacy) parseCase(l);
    }

    static String mutate(String line) {
        String[] parts = line.split("\u001f", -1);
        int at = R.nextInt(parts.length);
        switch (R.nextInt(7)) {
            case 0 -> parts[at] = "";
            case 1 -> parts[at] = parts[at] + "0";
            case 2 -> parts[at] = parts[at].toUpperCase(Locale.ROOT);
            case 3 -> parts[at] = "zz";
            case 4 -> { return String.join("\u001f", Arrays.copyOf(parts, Math.max(1, parts.length - 1))); }
            case 5 -> { return line + "\u001f"; }
            default -> parts[at] = parts[at].replace(",", ",,");
        }
        return String.join("\u001f", parts);
    }

    static void parseCase(String line) {
        Playlist pl = PlaylistSerializer.INSTANCE.parse(line);
        if (pl == null) { out.println("plparse " + e(line) + " ~"); return; }
        out.println("plparse " + e(line) + " " + e(pl.getId()) + " " + e(pl.getName()) + " " + list(pl.getTrackIds()) + " "
            + pl.getCreatedAtMs() + " " + pl.getIncludeInSmart() + " " + e(pl.getCustomArtworkRef()) + " " + list(pl.getAddedTrackIds()));
    }

    // ---------------------------------------------------------------- import scan cache

    static void scanCaches() {
        for (int i = 0; i < 120; i++) {
            List<ImportScanEntry> entries = new ArrayList<>();
            StringBuilder b = new StringBuilder();
            for (int k = R.nextInt(5); k > 0; k--) {
                ImportedFileTags tags = new ImportedFileTags(p(0.3) ? null : text(), p(0.3) ? null : word(), p(0.3) ? null : text(),
                    p(0.3) ? null : pick(GENRES), p(0.3) ? null : (long) R.nextInt(1 << 30) * (p(0.1) ? -1 : 1),
                    p(0.3) ? null : R.nextInt(3000) - 5, p(0.3) ? null : R.nextInt(99), p(0.3) ? null : R.nextInt(9),
                    p(0.3) ? null : word(), p(0.3) ? null : "c" + R.nextInt(9) + ".jpg");
                ImportScanEntry entry = new ImportScanEntry(text() + ".mp3", R.nextLong(), R.nextLong(),
                    p(0.3) ? null : R.nextLong(), tags);
                entries.add(entry);
                b.append(' ').append(String.join("|", e(entry.getRelativePath()), Long.toString(entry.getSizeBytes()),
                    Long.toString(entry.getModifiedAtMs()), n(entry.getAddedAtMs()), e(tags.getTitle()), e(tags.getArtist()),
                    e(tags.getAlbum()), e(tags.getGenre()), n(tags.getDurationMs()), n(tags.getYear()), n(tags.getTrackNumber()),
                    n(tags.getDiscNumber()), e(tags.getAlbumArtist()), e(tags.getCoverFile())));
            }
            String build = p(0.2) ? "" : "build-" + R.nextInt(3) + (p(0.2) ? "Ä" : "");
            byte[] bytes = ImportScanCache.INSTANCE.encode(build, entries);
            out.println("scan " + e(build) + " " + hex(bytes) + (b.length() == 0 ? " -" : b.toString()));
            byte[] broken = bytes.clone();
            broken[R.nextInt(broken.length)] ^= (byte) (1 + R.nextInt(255));
            List<ImportScanEntry> decoded = ImportScanCache.INSTANCE.decode(build, broken);
            out.println("scanbad " + e(build) + " " + hex(broken) + " " + (decoded == null ? "~" : decoded.size()));
            out.println("scanother " + e(build + "x") + " " + (ImportScanCache.INSTANCE.decode(build + "x", bytes) == null ? "~" : "ok"));
        }
    }

    static String hex(byte[] bytes) {
        StringBuilder b = new StringBuilder();
        for (byte x : bytes) b.append(String.format("%02x", x & 0xFF));
        return b.toString();
    }
}
