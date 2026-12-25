/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library.tags

/**
 * M4A: tags in `moov/udta/meta/ilst`, audio in `mdat`, chunk offsets (absolute file positions) in
 * `stco`/`co64`. Edits stay inside `moov` whenever free space allows; otherwise `moov` changes size
 * and exactly the chunk offsets that point past it move with the audio.
 */
internal object Mp4TagCodec : TagCodec {
    private const val MAX_MOOV = 64L shl 20
    private const val TEXT = 1
    private const val JPEG = 13
    private const val PNG = 14
    private const val BMP = 27
    private const val ARTISTS = "ARTISTS"
    private const val ITUNES_MEAN = "com.apple.iTunes"

    /** Picard's freeform original-release items, matched ignoring case: true for the year-only one. */
    private val ORIGINAL_NAMES = mapOf("ORIGINALYEAR" to true, "ORIGINALDATE" to false)
    private val MANAGED = setOf("©nam", "©ART", "©alb", "aART", "©gen", "gnre", "©day", "trkn", "disk", "©lyr", "covr")
    private val DRM_ENTRIES = setOf("drms", "drmi", "enca", "encv", "encs", "enct")
    /** Boxes that hold absolute file offsets the codec cannot see or move (`cmov` compresses a whole moov). */
    private val OFFSET_BOXES = setOf("saio", "iloc", "cmov")
    private val FREE = setOf("free", "skip")

    /**
     * Top-level atoms known to hold no offset into the rest of the file. Moving the audio (case C)
     * is refused when any other atom is present: it might address the bytes that move.
     */
    private val MOVABLE_TOP_LEVEL = setOf("ftyp", "moov", "mdat", "free", "skip", "wide", "uuid", "pdin")
    private const val MAX_SAMPLE_ENTRIES = 64

    /** `hdlr` payload iTunes writes for a metadata `meta` box. */
    private val MDIR_HANDLER = ByteArray(8) + "mdirappl".encodeToByteArray() + ByteArray(9)

    private class Layout(val atoms: List<Mp4Atom>, val moovAtom: Mp4Atom, val moovBytes: ByteArray, val moov: Mp4Box)

    private sealed interface Parsed {
        class Ok(val layout: Layout) : Parsed
        class Bad(val reason: TagRefusal) : Parsed
    }

    private class Tags(val meta: Mp4Box, val ilst: Mp4Box)

    /** A sink that keeps nothing: it only says whether what was written is exactly [expected]. */
    private class SameBytes(private val expected: ByteArray) : ByteSink {
        private var position = 0
        private var same = true

        val matched: Boolean get() = same && position == expected.size

        override fun write(bytes: ByteArray, offset: Int, count: Int) {
            if (!same) return
            if (count > expected.size - position) {
                same = false
                return
            }
            for (i in 0 until count) {
                if (bytes[offset + i] != expected[position + i]) {
                    same = false
                    return
                }
            }
            position += count
        }
    }

    override fun recognizes(head: ByteArray): Boolean = head.size >= 8 && Mp4Boxes.typeOf(head, 4) == "ftyp"

    /**
     * The file's `moov` as a tree. For an edit it must reproduce its own bytes exactly, and a file whose tree
     * does not is refused. [forReading] asks only that the tree can be read: the shapes that do not write back
     * byte for byte (a size of 64 bits or of 0, QuickTime's terminator in `udta`) hold lyrics and ids like any
     * other file, and a reader that changes nothing has no reason to be kept out by a check that protects a
     * write. For lyrics and ids only; the cover is read as the editor reads it ([readCover]).
     */
    private fun parse(source: RandomAccessSource, forReading: Boolean = false): Parsed {
        val atoms = Mp4Boxes.topLevel(source) ?: return Parsed.Bad(TagRefusal.MP4_MALFORMED_ATOMS)
        if (atoms.any { it.type == "moof" || it.type == "mfra" || it.type == "sidx" }) {
            return Parsed.Bad(TagRefusal.MP4_FRAGMENTED)
        }
        // A top-level ISO meta may carry an iloc that addresses items anywhere in the file.
        if (atoms.any { it.type == "meta" }) return Parsed.Bad(TagRefusal.MP4_UNKNOWN_OFFSET_BOX)
        val moovs = atoms.filter { it.type == "moov" }
        if (moovs.size != 1) return Parsed.Bad(TagRefusal.MP4_MALFORMED_ATOMS)
        val atom = moovs[0]
        if (atom.size > MAX_MOOV) return Parsed.Bad(TagRefusal.MP4_TAGS_TOO_LARGE)
        val bytes = source.read(atom.offset, atom.size.toInt()) ?: return Parsed.Bad(TagRefusal.TRUNCATED)
        val tree = Mp4Boxes.parse(bytes, forReading) ?: return Parsed.Bad(TagRefusal.MP4_MALFORMED_ATOMS)
        // Only a tree that reproduces its own bytes exactly is safe to edit and write back. Compared as
        // it is written, never serialized whole: with a cover in it that copy, and the buffer growing
        // under it, took three more times the atom's size.
        if (!forReading && !SameBytes(bytes).also(tree::write).matched) return Parsed.Bad(TagRefusal.MP4_MALFORMED_ATOMS)
        val boxes = Mp4Boxes.walk(tree).toList()
        for (stsd in boxes.filter { it.type == "stsd" }) {
            // Entries that do not add up could hide the one that marks the file protected.
            val types = sampleEntryTypes(stsd) ?: return Parsed.Bad(TagRefusal.MP4_MALFORMED_ATOMS)
            if (types.any { it in DRM_ENTRIES }) return Parsed.Bad(TagRefusal.MP4_DRM_PROTECTED)
        }
        if (boxes.any { it.type in OFFSET_BOXES }) return Parsed.Bad(TagRefusal.MP4_UNKNOWN_OFFSET_BOX)
        return Parsed.Ok(Layout(atoms, atom, bytes, tree))
    }

    /** The sample entry types, or null unless exactly the declared entries tile the box. */
    private fun sampleEntryTypes(stsd: Mp4Box): List<String>? {
        val p = stsd.payload
        if (p.size < 8) return null
        val count = Mp4Boxes.be32(p, 4)
        if (count > MAX_SAMPLE_ENTRIES) return null
        val types = ArrayList<String>()
        var offset = 8
        repeat(count.toInt()) {
            if (offset + 8 > p.size) return null
            val size = Mp4Boxes.be32(p, offset)
            // Past the end also stops a 2 GiB size from wrapping the Int offset negative.
            if (size < 8 || size > p.size - offset) return null
            types += Mp4Boxes.typeOf(p, offset + 4)
            offset += size.toInt()
        }
        return types.takeIf { offset == p.size }
    }

    /**
     * The iTunes-style `meta` (handler `mdir`) — preferring one that holds an `ilst`. A QuickTime
     * `mdta` meta keys its `ilst` items by index, not by `©nam`-style types, and is left alone.
     */
    private fun tagsMeta(moov: Mp4Box): Mp4Box? {
        val candidates = listOfNotNull(moov.child("udta")?.child("meta"), moov.child("meta"))
            .filter { meta -> meta.child("hdlr")?.payload?.let { it.size >= 12 && Mp4Boxes.typeOf(it, 8) == "mdir" } == true }
        return candidates.firstOrNull { it.child("ilst") != null } ?: candidates.firstOrNull()
    }

    private fun findTags(moov: Mp4Box): Tags? {
        val meta = tagsMeta(moov) ?: return null
        val ilst = meta.child("ilst") ?: return null
        return Tags(meta, ilst)
    }

    /** Null when `udta` already holds some other kind of `meta`, next to which no tags `meta` can go. */
    private fun createTags(moov: Mp4Box): Tags? {
        val meta = tagsMeta(moov) ?: run {
            val udta = moov.child("udta") ?: Mp4Box.container("udta", emptyList()).also { moov.children!!.add(it) }
            if (udta.child("meta") != null) return null
            Mp4Box.container("meta", listOf(Mp4Box.leaf("hdlr", MDIR_HANDLER)), prefix = ByteArray(4))
                .also { udta.children!!.add(it) }
        }
        val ilst = Mp4Box.container("ilst", emptyList()).also { meta.children!!.add(it) }
        return Tags(meta, ilst)
    }

    // ------------------------------------------------------------------ items

    private fun dataBoxes(item: Mp4Box): List<Mp4Box> = item.children.orEmpty().filter { it.type == "data" }

    /**
     * True when a `data` box carries image bytes: its header is eight bytes, so a shorter payload
     * is a header with no value. [read], [readCover] and [setCover] count only these as pictures — a
     * stub box counted as the cover made them disagree about which box is the cover and which an
     * edit removes.
     */
    private fun holdsImage(data: Mp4Box): Boolean = data.payload.size >= 8

    /**
     * Every readable image of every `covr` item, in file order. The one selection rule behind
     * [read] (all of them) and [readCover] (the first), so a stub box cannot be skipped by one and
     * handed out by the other.
     */
    private fun coverImages(items: List<Mp4Box>): List<Mp4Box> =
        items.filter { it.type == "covr" }.flatMap(::dataBoxes).filter(::holdsImage)

    private fun value(data: Mp4Box): ByteArray? = data.payload.takeIf { it.size >= 8 }?.copyOfRange(8, data.payload.size)

    private fun code(data: Mp4Box): Int = if (data.payload.size >= 4) Mp4Boxes.be24(data.payload, 1) else -1

    private fun text(items: List<Mp4Box>, type: String): String? =
        items.firstOrNull { it.type == type }?.let(::dataBoxes)?.firstOrNull { code(it) == TEXT }
            ?.let(::value)?.decodeToString()?.takeIf { it.isNotEmpty() }

    /**
     * Every text value of every item of [type], in order. A list is stored as one item holding a `data` box
     * per value (or, by some tools, as one item per value).
     */
    private fun texts(items: List<Mp4Box>, type: String): List<String> = items.filter { it.type == type }
        .flatMap(::dataBoxes).filter { code(it) == TEXT }.mapNotNull(::value).map { it.decodeToString() }
        .filter { it.isNotEmpty() }

    /** [texts] as the editor shows a field of several values: joined with "; ", as in the other formats. */
    private fun joined(items: List<Mp4Box>, type: String): String? = texts(items, type).joinToString("; ").ifEmpty { null }

    private fun pair(items: List<Mp4Box>, type: String): Pair<Int?, Int?> {
        val bytes = items.firstOrNull { it.type == type }?.let(::dataBoxes)?.firstOrNull()?.let(::value)
        if (bytes == null || bytes.size < 6) return null to null
        return Mp4Boxes.be16(bytes, 2).takeIf { it > 0 } to Mp4Boxes.be16(bytes, 4).takeIf { it > 0 }
    }

    private fun freeformName(item: Mp4Box): String? =
        item.child("name")?.payload?.takeIf { it.size >= 4 }?.let { it.decodeToString(4, it.size) }

    /** Read-only evidence; never changes the codec's writable fields or verification snapshot. */
    internal fun identityComments(source: RandomAccessSource): List<Pair<String, String>>? {
        val parsed = parse(source, forReading = true) as? Parsed.Ok ?: return null
        return findTags(parsed.layout.moov)?.ilst?.children.orEmpty().flatMap { item ->
            val mean = item.child("mean")?.payload?.takeIf { it.size >= 4 }
                ?.let { it.decodeToString(4, it.size) }
            if (item.type != "----" || mean != ITUNES_MEAN) return@flatMap emptyList()
            val name = freeformName(item) ?: return@flatMap emptyList()
            dataBoxes(item).filter { code(it) == TEXT }.mapNotNull(::value)
                .map { name to it.decodeToString() }
        }
    }

    private fun isArtists(item: Mp4Box): Boolean = item.type == "----" && freeformName(item)?.equals(ARTISTS, ignoreCase = true) == true

    /** Every name the ARTISTS freeform items credit, in order: [TagSnapshot.artists]. */
    private fun creditedArtists(items: List<Mp4Box>): List<String> = items.filter(::isArtists)
        .flatMap { dataBoxes(it) }
        .mapNotNull { value(it)?.decodeToString() }
        .flatMap { TagFacts.splitArtists(it) }

    /**
     * For `----:com.apple.iTunes:ORIGINALYEAR` (true) or `ORIGINALDATE` (false), whether it is
     * year-only; null for any other item. Never written by the editor, only moved ([OriginalDates]).
     */
    private fun originalKind(item: Mp4Box): Boolean? {
        if (item.type != "----") return null
        val mean = item.child("mean")?.payload?.takeIf { it.size >= 4 }?.let { it.decodeToString(4, it.size) }
        if (mean != ITUNES_MEAN) return null
        return freeformName(item)?.uppercase()?.let(ORIGINAL_NAMES::get)
    }

    /** Every text value of every original-release item, in order: [TagSnapshot.originalDates]. */
    private fun originalDates(items: List<Mp4Box>): List<OriginalDate> = items.flatMap { item ->
        val yearOnly = originalKind(item) ?: return@flatMap emptyList()
        dataBoxes(item).filter { code(it) == TEXT }.mapNotNull(::value).map { OriginalDate(it.decodeToString(), yearOnly) }
    }

    private fun coverInfo(data: Mp4Box): CoverInfo? = coverPicture(data)?.let { CoverInfo.of(it.bytes, it.mime) }

    private fun coverPicture(data: Mp4Box): CoverPicture? {
        val bytes = value(data) ?: return null
        val mime = when (code(data)) {
            JPEG -> ImageProbe.JPEG
            PNG -> ImageProbe.PNG
            BMP -> "image/bmp"
            else -> ImageProbe.probe(bytes)?.mime ?: "application/octet-stream"
        }
        return CoverPicture(bytes, mime)
    }

    private fun dataBox(code: Int, value: ByteArray): Mp4Box =
        Mp4Box.leaf("data", byteArrayOf(0, (code ushr 16).toByte(), (code ushr 8).toByte(), code.toByte()) + ByteArray(4) + value)

    // ------------------------------------------------------------------ read

    override fun read(source: RandomAccessSource): TagSnapshot {
        val layout = when (val parsed = parse(source)) {
            is Parsed.Bad -> return TagSnapshot(TagFormat.MP4, "MP4", refusal = parsed.reason)
            is Parsed.Ok -> parsed.layout
        }
        val items = findTags(layout.moov)?.ilst?.children.orEmpty()
        // Every image of every covr item, in order: the first is the cover, the rest are kept.
        val covers = coverImages(items).mapNotNull(::coverInfo)
        val (trackNumber, trackTotal) = pair(items, "trkn")
        val (discNumber, discTotal) = pair(items, "disk")
        return TagSnapshot(
            format = TagFormat.MP4,
            version = "MP4",
            title = text(items, "©nam"),
            artist = joined(items, "©ART"),
            album = text(items, "©alb"),
            albumArtist = joined(items, "aART"),
            genre = joined(items, "©gen") ?: numericGenre(items),
            year = text(items, "©day"),
            trackNumber = trackNumber,
            trackTotal = trackTotal,
            discNumber = discNumber,
            discTotal = discTotal,
            lyrics = text(items, "©lyr")?.trim()?.ifEmpty { null },
            cover = covers.firstOrNull(),
            otherPictures = maxOf(0, covers.size - 1),
            nextCover = covers.getOrNull(1),
            pictures = covers.map { it.crc32 }.sorted(),
            artists = creditedArtists(items),
            originalDates = originalDates(items),
        )
    }

    /** The lyrics alone, for a reader that changes nothing; null when the file has none or cannot be read. */
    internal fun readLyrics(source: RandomAccessSource): String? {
        val layout = (parse(source, forReading = true) as? Parsed.Ok)?.layout ?: return null
        return text(findTags(layout.moov)?.ilst?.children.orEmpty(), "\u00A9lyr")?.trim()?.ifEmpty { null }
    }

    // Parsed as [read] parses, not as the readers of lyrics and ids do: this and [read] must name the same picture
    // (TagCodecs.readCover), or a cover pinned from here is one the next check of the file does not find.
    override fun readCover(source: RandomAccessSource): CoverPicture? {
        val layout = (parse(source) as? Parsed.Ok)?.layout ?: return null
        val items = findTags(layout.moov)?.ilst?.children.orEmpty()
        // The first box read() would show as the cover; a stub box is no picture, so none is returned.
        return coverImages(items).firstOrNull()?.let(::coverPicture)
    }

    /** iTunes' old `gnre`: an ID3v1 genre index plus one. */
    private fun numericGenre(items: List<Mp4Box>): String? {
        val bytes = items.firstOrNull { it.type == "gnre" }?.let(::dataBoxes)?.firstOrNull()?.let(::value)
        if (bytes == null || bytes.size < 2) return null
        // The name whole, as the library reads it: one of them, "Pop/Funk", has a separator of genre lists in it.
        return GenreTags.ofNumber(Mp4Boxes.be16(bytes, 0) - 1)
    }

    // ------------------------------------------------------------------ plan

    override fun plan(source: RandomAccessSource, edits: TagEdits): WritePlan {
        val normalized = edits.normalized()
        if (normalized.isEmpty) return WritePlan.NoChange
        EditChecks.refusal(normalized)?.let { return WritePlan.Refused(it) }
        val layout = when (val parsed = parse(source)) {
            is Parsed.Bad -> return WritePlan.Refused(parsed.reason)
            is Parsed.Ok -> parsed.layout
        }
        val moov = layout.moov
        val existing = findTags(moov)
        val tags = existing ?: createTags(moov) ?: return WritePlan.Refused(TagRefusal.MP4_MALFORMED_ATOMS)
        val oldItems = tags.ilst.children!!.toList()
        val oldIlstSize = tags.ilst.size
        val newItems = applyEdits(oldItems, normalized)
        if (oldItems.size == newItems.size &&
            oldItems.indices.all { oldItems[it].serialize().contentEquals(newItems[it].serialize()) }
        ) {
            return WritePlan.NoChange
        }
        tags.ilst.children.clear()
        tags.ilst.children.addAll(newItems)

        val siblings = tags.meta.children!!
        val at = siblings.indexOf(tags.ilst)
        var freeEnd = at + 1
        while (freeEnd < siblings.size && siblings[freeEnd].type == "free") freeEnd++
        val innerFree = (at + 1 until freeEnd).sumOf { siblings[it].size }
        val atom = layout.moovAtom
        val length = source.length

        // A: the new ilst fits where the old one and its free space were.
        if (existing != null) {
            val left = oldIlstSize + innerFree - tags.ilst.size
            if (left == 0L || left >= 8) {
                replaceRange(siblings, at + 1, freeEnd, if (left > 0) listOf(freeBox(left)) else emptyList())
                return ByteDiff.patchOrNoChange(atom.offset, layout.moovBytes, moov.serialize(), length, length)
            }
        }

        // The tags are laid out anew: fold the old free space in and leave spare room after ilst.
        replaceRange(siblings, at + 1, freeEnd, listOf(freeBox(TagSpace.SPARE_BYTES.toLong())))
        val withSpare = moov.serialize()
        replaceRange(siblings, at + 1, at + 2, emptyList())
        val withoutSpare = moov.serialize()

        // `mvex` promises fragments and no chunk is addressed here, yet no fragment is in sight ([parse] refuses
        // those): what is called free space may hold them, all of the audio, behind a damaged size.
        if (moov.child("mvex") != null && layout.atoms.any { it.type in FREE } && chunkOffsets(moov)?.all { it.isEmpty() } == true) {
            return WritePlan.Refused(TagRefusal.MP4_FRAGMENTED)
        }

        // B1 / B2: moov keeps its offset and grows into — or shrinks away from — the free space after it.
        val index = layout.atoms.indexOf(atom)
        var topFreeEnd = index + 1
        while (topFreeEnd < layout.atoms.size && layout.atoms[topFreeEnd].type in FREE) topFreeEnd++
        // Free space too big to hold in memory (or to count in an Int) is left alone, and passed over.
        if (layout.atoms[topFreeEnd - 1].end - atom.offset > MAX_MOOV) topFreeEnd = index + 1
        val available = layout.atoms[topFreeEnd - 1].end - atom.offset
        // moov and the free space after it are overwritten: no chunk may live there.
        offsetsInside(moov, atom.offset, atom.offset + available)?.let { return WritePlan.Refused(it) }
        val region = source.read(atom.offset, available.toInt()) ?: return WritePlan.Refused(TagRefusal.TRUNCATED)
        for (candidate in listOf(withSpare, withoutSpare)) {
            val left = available - candidate.size
            if (left == 0L || left >= 8) {
                val filled = if (left > 0) candidate + freeBox(left).serialize() else candidate
                return ByteDiff.patchOrNoChange(atom.offset, region, filled, length, length)
            }
        }
        if (topFreeEnd == layout.atoms.size) {
            // Extending the final moov could turn a dangling pointer beyond EOF into a
            // pointer to newly written metadata, even though its numeric value never moves.
            val targets = OffsetTargets(layout.atoms)
            val offsets = chunkOffsets(moov) ?: return WritePlan.Refused(TagRefusal.MP4_MALFORMED_ATOMS)
            if (offsets.any { table -> table.any { !targets.canMove(it) } }) {
                return WritePlan.Refused(TagRefusal.MP4_MALFORMED_ATOMS)
            }
            return ByteDiff.patchOrNoChange(atom.offset, region, withSpare, atom.offset + withSpare.size, length)
        }

        // C: moov changes size where it is; everything after it moves, and so must its chunk offsets.
        if (layout.atoms.any { it.type !in MOVABLE_TOP_LEVEL }) return WritePlan.Refused(TagRefusal.MP4_UNKNOWN_OFFSET_BOX)
        if (hasUnexpectedChunkTable(moov)) return WritePlan.Refused(TagRefusal.MP4_UNKNOWN_OFFSET_BOX)
        if (!everySampleTableHasOneChunkTable(moov)) return WritePlan.Refused(TagRefusal.MP4_UNKNOWN_OFFSET_BOX)
        val shifted = Mp4Boxes.parse(withSpare) ?: return WritePlan.Refused(TagRefusal.MP4_MALFORMED_ATOMS)
        shiftOffsets(shifted, atom.offset, atom.end, withSpare.size - atom.size)?.let { return WritePlan.Refused(it) }
        // A malformed table can point beyond EOF or into padding. Shifting such a pointer
        // invents a new target: inventory verification would (correctly) reject it after writing.
        // Refuse before allocating/copying a replacement file instead.
        val targets = OffsetTargets(layout.atoms)
        val originalOffsets = chunkOffsets(moov) ?: return WritePlan.Refused(TagRefusal.MP4_MALFORMED_ATOMS)
        if (originalOffsets.any { table -> table.any { it >= atom.end && !targets.canMove(it) } }) {
            return WritePlan.Refused(TagRefusal.MP4_MALFORMED_ATOMS)
        }
        return WritePlan.StreamingRewrite(
            listOf(
                OutputSegment.Copy(0, atom.offset),
                OutputSegment.Bytes(shifted.serialize()),
                OutputSegment.Copy(atom.end, length - atom.end),
            ),
        )
    }

    private fun freeBox(size: Long): Mp4Box = Mp4Box.leaf("free", ByteArray((size - 8).toInt()))

    private fun replaceRange(list: MutableList<Mp4Box>, from: Int, to: Int, with: List<Mp4Box>) {
        repeat(to - from) { list.removeAt(from) }
        list.addAll(from, with)
    }

    /** Only track sample tables have a defined relocation contract. Unknown user data stays opaque. */
    private fun hasUnexpectedChunkTable(box: Mp4Box, parent: String = ""): Boolean {
        if (box.type == "stco" || box.type == "co64") return parent != "moov/trak/mdia/minf/stbl"
        val path = if (parent.isEmpty()) box.type else "$parent/${box.type}"
        return box.children?.any { hasUnexpectedChunkTable(it, path) } == true
    }

    /**
     * Moving the audio is only safe when every track's sample table says where its chunks are: exactly one
     * `stco` or `co64` in each `moov/trak/mdia/minf/stbl`. A table without one (or with an unknown kind)
     * would be moved with nothing to shift.
     */
    private fun everySampleTableHasOneChunkTable(box: Mp4Box, parent: String = ""): Boolean {
        val path = if (parent.isEmpty()) box.type else "$parent/${box.type}"
        val children = box.children ?: return true
        if (path == "moov/trak/mdia/minf/stbl" && children.count { it.type == "stco" || it.type == "co64" } != 1) return false
        return children.all { everySampleTableHasOneChunkTable(it, path) }
    }

    /** Every chunk offset of every `stco`/`co64` in [moov]; null when a table does not add up. */
    private fun chunkOffsets(moov: Mp4Box): List<LongArray>? {
        val tables = ArrayList<LongArray>()
        for (box in Mp4Boxes.walk(moov)) {
            val wide = when (box.type) {
                "stco" -> false
                "co64" -> true
                else -> continue
            }
            val p = box.payload
            if (p.size < 8) return null
            val count = Mp4Boxes.be32(p, 4)
            val width = if (wide) 8 else 4
            if (8 + count * width != p.size.toLong()) return null
            tables += LongArray(count.toInt()) { i -> if (wide) Mp4Boxes.be64(p, 8 + i * 8) else Mp4Boxes.be32(p, 8 + i * 4) }
        }
        return tables
    }

    /** A refusal when any chunk offset points into [[start], [end]), a region about to be overwritten. */
    private fun offsetsInside(moov: Mp4Box, start: Long, end: Long): TagRefusal? {
        val tables = chunkOffsets(moov) ?: return TagRefusal.MP4_MALFORMED_ATOMS
        return TagRefusal.MP4_OFFSET_INSIDE_REWRITE.takeIf { tables.any { offsets -> offsets.any { it in start until end } } }
    }

    /** Moves every chunk offset at or past [end] by [delta]; null when all of them could be moved. */
    private fun shiftOffsets(moov: Mp4Box, start: Long, end: Long, delta: Long): TagRefusal? {
        for (box in Mp4Boxes.walk(moov)) {
            val wide = when (box.type) {
                "stco" -> false
                "co64" -> true
                else -> continue
            }
            val p = box.payload
            if (p.size < 8) return TagRefusal.MP4_MALFORMED_ATOMS
            val count = Mp4Boxes.be32(p, 4)
            val width = if (wide) 8 else 4
            if (8 + count * width != p.size.toLong()) return TagRefusal.MP4_MALFORMED_ATOMS
            for (i in 0 until count.toInt()) {
                val at = 8 + i * width
                val offset = if (wide) Mp4Boxes.be64(p, at) else Mp4Boxes.be32(p, at)
                if (offset in start until end) return TagRefusal.MP4_OFFSET_INSIDE_REWRITE
                if (offset >= end) {
                    val moved = offset + delta
                    if (!wide && moved > 0xFFFFFFFFL) return TagRefusal.MP4_OFFSET_OVERFLOW
                    if (wide) Mp4Boxes.putBe64(p, at, moved) else Mp4Boxes.putBe32(p, at, moved)
                }
            }
        }
        return null
    }

    private fun applyEdits(items: List<Mp4Box>, edits: TagEdits): List<Mp4Box> {
        val out = items.toMutableList()
        setText(out, "©nam", edits.title)
        setJoined(out, "©ART", edits.artist)
        if (edits.artist != null) setArtists(out, edits.artist)
        setText(out, "©alb", edits.album)
        setJoined(out, "aART", edits.albumArtist)
        if (edits.genre != null) {
            setJoined(out, "©gen", edits.genre, separate = true)
            out.removeAll { it.type == "gnre" }
        }
        val oldYear = text(out, "©day")
        setText(out, "©day", edits.year)
        if (edits.originalFollowsYear) moveOriginalDates(out, oldYear, edits.year)
        setPair(out, "trkn", edits.trackNumber, edits.trackTotal, defaultLength = 8)
        setPair(out, "disk", edits.discNumber, edits.discTotal, defaultLength = 6)
        setText(out, "©lyr", edits.lyrics, trimmed = true)
        setCover(out, edits.cover)
        return out
    }

    /**
     * Rewrites every original-release text value that said the same year as [oldYear]
     * ([OriginalDates]), keeping each item's other boxes and each data box's header. A changed
     * item is a new box, never the old one changed in place: plan() compares the new items with the old.
     */
    private fun moveOriginalDates(items: MutableList<Mp4Box>, oldYear: String?, newYear: String?) {
        for (i in items.indices) {
            val item = items[i]
            val yearOnly = originalKind(item) ?: continue
            var changed = false
            val children = item.children.orEmpty().map { child ->
                val text = child.takeIf { it.type == "data" && code(it) == TEXT }?.let(::value)?.decodeToString()
                val moved = text?.let { OriginalDates.moved(OriginalDate(it, yearOnly), oldYear, newYear) } ?: return@map child
                changed = true
                Mp4Box.leaf("data", child.payload.copyOfRange(0, 8) + moved.encodeToByteArray())
            }
            if (changed) items[i] = Mp4Box.container("----", children)
        }
    }

    /** Null keeps; "" removes every item of [type]; a value replaces the first and drops duplicates. */
    private fun setText(items: MutableList<Mp4Box>, type: String, value: String?, trimmed: Boolean = false) {
        if (value == null) return
        // An item that already says exactly this is kept byte for byte (lyrics: as they read, trimmed).
        val current = text(items, type)?.let { if (trimmed) it.trim() else it }
        if (value.isNotEmpty() && items.count { it.type == type } == 1 && current == value) return
        replaceItem(items, type, if (value.isEmpty()) null else Mp4Box.container(type, listOf(dataBox(TEXT, value.encodeToByteArray()))))
    }

    /**
     * [setText] for a field read as its values joined with "; ": restating that text keeps every item as it is.
     * With [separate], a field that holds several values keeps one `data` box per value when its text is changed
     * ([JoinedValues]). The genre is written so; an artist goes back as the one text typed, as in [VorbisFields].
     */
    private fun setJoined(items: MutableList<Mp4Box>, type: String, value: String?, separate: Boolean = false) {
        if (value == null) return
        val stored = texts(items, type)
        if (value.isNotEmpty() && stored.joinToString("; ") == value) return
        if (value.isEmpty() || stored.size <= 1) return setText(items, type, value)
        // Never through [setText], which keeps an item whose first value is this one, the others with it.
        val values = (if (separate) JoinedValues.of(value) else null) ?: listOf(value)
        replaceItem(items, type, Mp4Box.container(type, values.map { dataBox(TEXT, it.encodeToByteArray()) }))
    }

    private fun replaceItem(items: MutableList<Mp4Box>, type: String, replacement: Mp4Box?) {
        val first = items.indexOfFirst { it.type == type }
        if (first < 0) {
            replacement?.let { items += it }
            return
        }
        if (replacement != null) items[first] = replacement
        val keep = if (replacement != null) first else -1
        val iterator = items.listIterator()
        var index = 0
        while (iterator.hasNext()) {
            val item = iterator.next()
            if (item.type == type && index != keep) iterator.remove()
            index++
        }
    }

    private fun setPair(items: MutableList<Mp4Box>, type: String, number: String?, total: String?, defaultLength: Int) {
        if (number == null && total == null) return
        val (currentNumber, currentTotal) = pair(items, type)
        val n = if (number == null) currentNumber else TagNumbers.strict(number)
        val t = if (total == null) currentTotal else TagNumbers.strict(total)
        if (n == currentNumber && t == currentTotal && items.count { it.type == type } == 1) return
        if (n == null && t == null) {
            replaceItem(items, type, null)
            return
        }
        val existingLength = items.firstOrNull { it.type == type }?.let(::dataBoxes)?.firstOrNull()?.let(::value)?.size
        val value = ByteArray(maxOf(existingLength ?: defaultLength, 6))
        value[2] = ((n ?: 0) ushr 8).toByte()
        value[3] = (n ?: 0).toByte()
        value[4] = ((t ?: 0) ushr 8).toByte()
        value[5] = (t ?: 0).toByte()
        replaceItem(items, type, Mp4Box.container(type, listOf(dataBox(0, value))))
    }

    /**
     * Rewrites the ARTISTS freeform item from a new display credit — only when the file has one that
     * credits a name, exactly when [TagSnapshot.artists] is not empty. An item that credits nobody is
     * left as it is, as [TagSnapshot.expectedAfter] predicts for a file whose list reads empty.
     */
    private fun setArtists(items: MutableList<Mp4Box>, artist: String) {
        if (creditedArtists(items).isEmpty()) return
        val first = items.indexOfFirst(::isArtists)
        if (first < 0) return
        val names = CreditedArtists.fromDisplay(artist)
        val original = items[first]
        val rebuilt = if (names.isEmpty()) {
            null
        } else {
            Mp4Box.container(
                "----",
                original.children.orEmpty().filter { it.type != "data" } + names.map { dataBox(TEXT, it.encodeToByteArray()) },
            )
        }
        var index = 0
        val iterator = items.listIterator()
        while (iterator.hasNext()) {
            val item = iterator.next()
            if (isArtists(item)) {
                if (index == first && rebuilt != null) iterator.set(rebuilt) else iterator.remove()
            }
            index++
        }
    }

    private fun setCover(items: MutableList<Mp4Box>, edit: CoverEdit) {
        if (edit == CoverEdit.Keep) return
        // The cover is the first image of the first covr item that holds one (see read()).
        val withImage = items.indexOfFirst { it.type == "covr" && dataBoxes(it).any(::holdsImage) }
        val covrIndex = if (withImage >= 0) withImage else items.indexOfFirst { it.type == "covr" }
        val covr = items.getOrNull(covrIndex)
        // A new covr box, never the old one changed in place: plan() compares the new items with the old.
        val children = covr?.children.orEmpty().toMutableList()
        // The same data box read() shows as the cover, so an edit lands on what the user saw.
        val first = children.indexOfFirst { it.type == "data" && holdsImage(it) }
        when (edit) {
            CoverEdit.Keep -> Unit
            CoverEdit.Remove -> {
                if (covr == null || first < 0) return
                children.removeAt(first)
                if (children.none { it.type == "data" }) {
                    items.removeAt(covrIndex)
                } else {
                    items[covrIndex] = Mp4Box.container("covr", children)
                }
            }
            is CoverEdit.Replace -> {
                val data = dataBox(if (edit.mime == ImageProbe.PNG) PNG else JPEG, edit.bytes)
                val target = if (first >= 0) first else children.indexOfFirst { it.type == "data" }
                if (target >= 0) children[target] = data else children.add(0, data)
                val rebuilt = Mp4Box.container("covr", children)
                if (covr == null) items += rebuilt else items[covrIndex] = rebuilt
            }
        }
    }

    // ------------------------------------------------------------------ verification

    override fun audioRanges(source: RandomAccessSource): List<LongRange>? =
        Mp4Boxes.topLevel(source)?.filter { it.type == "mdat" }?.map { it.offset until it.end }

    override fun audioDigest(source: RandomAccessSource): Long? {
        val atoms = Mp4Boxes.topLevel(source) ?: return null
        val crc = Crc32()
        for (atom in atoms.filter { it.type == "mdat" }) {
            var position = atom.offset + atom.headerSize
            while (position < atom.end) {
                val count = minOf(WritePlans.COPY_CHUNK.toLong(), atom.end - position).toInt()
                crc.update(source.read(position, count) ?: return null)
                position += count
            }
        }
        return crc.value
    }

    override fun inventory(source: RandomAccessSource): List<String> {
        val layout = (parse(source) as? Parsed.Ok)?.layout ?: return emptyList()
        val out = ArrayList<String>()
        for (atom in layout.atoms) {
            if (atom.type == "moov" || atom.type == "mdat" || atom.type in FREE) continue
            val bytes = if (atom.size <= (1 shl 20)) source.read(atom.offset, atom.size.toInt()) else null
            out += "top:${atom.type}:${atom.size}:${bytes?.let { Crc32.of(it) } ?: "-"}"
        }
        val meta = tagsMeta(layout.moov)
        val targets = OffsetTargets(layout.atoms)
        fun visit(box: Mp4Box, path: String) {
            when {
                // moov/udta is listed item by item below; a udta anywhere deeper is pinned like the rest.
                (box.type == "udta" && path == "moov") || box === meta || box.type in FREE -> Unit
                box.children == null -> out += if (box.type == "stco" || box.type == "co64") {
                    "$path/${box.type}:${targets.identity(box)}"
                } else {
                    "$path/${box.type}:${Crc32.of(box.payload)}"
                }
                else -> box.children.forEach { visit(it, "$path/${box.type}") }
            }
        }
        layout.moov.children!!.forEach { visit(it, "moov") }
        layout.moov.child("udta")?.children
            ?.filter { it !== meta && it.type !in FREE }
            ?.forEach { out += "udta/${it.type}:${Crc32.of(it.serialize())}" }
        meta?.children
            ?.filter { it.type != "ilst" && it.type != "hdlr" && it.type !in FREE }
            ?.forEach { out += "meta/${it.type}:${Crc32.of(it.serialize())}" }
        // Pictures are pinned by TagSnapshot.pictures, which also knows which one an edit changes.
        meta?.child("ilst")?.children
            ?.filterNot { it.type in MANAGED || isArtists(it) }
            ?.forEach { out += (if (originalKind(it) != null) TagVerification.ORIGINAL_ENTRY else "") + "item:${Crc32.of(it.serialize())}" }
        return out
    }

    /**
     * Where chunk offsets point, in terms a correct edit never changes: the containing top-level
     * atom (counted without `free`/`skip`, which edits may merge or drop) and the distance into it.
     * An offset into free space or past every atom keeps its absolute value, so moving it shows.
     */
    private class OffsetTargets(private val atoms: List<Mp4Atom>) {
        private val ordinals = HashMap<Mp4Atom, Int>().also { map ->
            atoms.filter { it.type !in FREE }.forEachIndexed { i, atom -> map[atom] = i }
        }

        fun canMove(offset: Long): Boolean = containing(offset)?.type?.let { it !in FREE } == true

        fun identity(table: Mp4Box): String {
            val p = table.payload
            val wide = table.type == "co64"
            val width = if (wide) 8 else 4
            val count = if (p.size >= 8) Mp4Boxes.be32(p, 4) else -1L
            if (count < 0 || 8 + count * width != p.size.toLong()) return "raw:${Crc32.of(p)}"
            val crc = Crc32()
            val pair = ByteArray(12)
            for (i in 0 until count.toInt()) {
                val offset = if (wide) Mp4Boxes.be64(p, 8 + i * 8) else Mp4Boxes.be32(p, 8 + i * 4)
                val atom = containing(offset)
                val ordinal = atom?.let { ordinals[it] }
                Mp4Boxes.putBe32(pair, 0, (ordinal ?: -1).toLong())
                Mp4Boxes.putBe64(pair, 4, if (ordinal != null) offset - atom.offset else offset)
                crc.update(pair)
            }
            return "$count:${crc.value}"
        }

        private fun containing(offset: Long): Mp4Atom? {
            var low = 0
            var high = atoms.size - 1
            while (low <= high) {
                val mid = (low + high) ushr 1
                val atom = atoms[mid]
                when {
                    offset < atom.offset -> high = mid - 1
                    offset >= atom.end -> low = mid + 1
                    else -> return atom
                }
            }
            return null
        }
    }
}
