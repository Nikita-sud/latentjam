/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.text

import java.io.File
import kotlin.test.Test

/**
 * SMART golden export helper (offline, synthetic stand libraries only): the app's own WordPiece ids for the metadata
 * strings the engine asked its text encoder for, so that a desktop pass can run the shipped text_encoder.onnx on exactly
 * what the phone's OnnxTextEncoder would feed it. Runs only when LJ_GOLDEN_TOKENIZE names a directory: every
 * `strings.txt` below it (one string per line) gets a sibling `ids.txt` (comma-separated ids per line, the same line
 * order). The tokenizer is built as OnnxTextEncoder.load builds it.
 */
class SmartGoldenTokenize {
    @Test
    fun tokenizesGoldenStrings() {
        val root = System.getenv("LJ_GOLDEN_TOKENIZE")?.let(::File) ?: return
        val ml = File(System.getenv("LJ_GOLDEN_ML") ?: "../../androidApp/src/main/assets/ml")
        val tokenizer = File(ml, "text_vocab.txt").bufferedReader(Charsets.UTF_8).useLines {
            BertWordPieceTokenizer(BertWordPieceTokenizer.parseVocab(it), maxLen = TextEncoder.MAX_TOKENS)
        }
        val files = root.walkTopDown().filter { it.isFile && it.name == "strings.txt" }.sortedBy { it.path }.toList()
        check(files.isNotEmpty()) { "no strings.txt under $root" }
        for (file in files) {
            val out = StringBuilder()
            var count = 0
            file.forEachLine(Charsets.UTF_8) { line ->
                check(line.isNotBlank()) { "blank string in $file" }
                out.append(tokenizer.encode(line).joinToString(",")).append('\n')
                count++
            }
            File(file.parentFile, "ids.txt").writeText(out.toString(), Charsets.UTF_8)
            println("golden tokenize: ${file.parentFile.parentFile?.name}/${file.parentFile.name} $count strings")
        }
    }
}
