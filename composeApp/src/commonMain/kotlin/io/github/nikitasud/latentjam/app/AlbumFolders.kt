/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.FolderTree
import io.github.nikitasud.latentjam.smart.PayloadHex

/**
 * The folders the listener marked "this folder is an album" ([AppSettings.albumFolders]).
 *
 * Android's scanner files a song whose file names no album under its folder's name, and since 0.9.6 the library
 * shows such a song without an album (issue #39): right for a folder of loose downloads, wrong for a folder that
 * is one album of untagged files. In a marked folder those songs keep the folder's name as their album and make
 * one tile on the Albums tab, as they did up to 0.9.5, and fall back to the album's cover as a song that names its
 * album does ([GenreEnrichment]): the image lying in the folder, or else the cover of a song beside it. Every other
 * folder stays as 0.9.6 left it.
 *
 * A mark names one folder, by its storage volume and its path ([keyOf]): the files directly in it. A folder of the
 * same name on a card, and a folder inside a marked one, are other folders.
 */
internal object AlbumFolders {
    /**
     * The mark's name for the folder at [folderPath] on [volume]: the key the folder tree gives that folder
     * ([io.github.nikitasud.latentjam.library.FolderNode.key]), so a path that still names its mount point is the
     * same folder.
     */
    fun keyOf(volume: String?, folderPath: String?): String =
        FolderTree.locate(volume, folderPath).let { FolderTree.keyOf(it.volume, it.path) }

    /**
     * [folders] as one text of hex digits and commas, in name order: what a preference keeps and what a backup
     * carries as one value of its key list. Folders past [maxChars] are left out rather than fail the write.
     */
    fun encode(folders: Set<String>, maxChars: Int = MAX_STORED_CHARS): String {
        val out = StringBuilder()
        for (folder in folders.sorted()) {
            val encoded = PayloadHex.encode(folder)
            if (out.length + encoded.length + 1 > maxChars) break
            if (out.isNotEmpty()) out.append(SEPARATOR)
            out.append(encoded)
        }
        return out.toString()
    }

    /** The folders [value] holds; an entry that is damaged, or names no volume and path, is left out alone. */
    fun decode(value: String?): Set<String> {
        if (value.isNullOrEmpty()) return emptySet()
        val folders = LinkedHashSet<String>()
        for (entry in value.split(SEPARATOR)) {
            if (entry.isEmpty()) continue
            val folder = PayloadHex.decode(entry) ?: continue
            if (KEY_SEPARATOR in folder) folders += folder
        }
        return folders
    }

    private const val SEPARATOR = ','

    /** Between the volume and the path of a [keyOf] name, as [FolderTree.keyOf] writes it. */
    private const val KEY_SEPARATOR = ':'

    /**
     * The longest text [encode] writes: some 2,000 folders at 60 characters of path. A backup hex-encodes it once
     * more inside a field that takes a million characters, the look's keys beside it.
     */
    const val MAX_STORED_CHARS = 256 * 1024
}
