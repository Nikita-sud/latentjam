// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Test tooling for make-fixtures.sh (not part of the build): what the script needs of oggenc and
// oggdec, over the system's libvorbisenc and libvorbisfile, for machines without vorbis-tools.
//   vorbisref enc IN.wav OUT.ogg quality Q          Q = -1..10, as oggenc -q
//   vorbisref enc IN.wav OUT.ogg managed MIN NOM MAX   bit/s, -1 = unset, as oggenc -m -b -M
//   vorbisref dec IN.ogg OUT.s16                    raw s16le, stream channel order, as oggdec -R
// IN.wav: 16-bit PCM, little-endian machine assumed.
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <vorbis/vorbisenc.h>
#include <vorbis/vorbisfile.h>

static void die(const char *what) {
    fprintf(stderr, "vorbisref: %s\n", what);
    exit(1);
}

static void put(FILE *out, const ogg_page *page) {
    fwrite(page->header, 1, (size_t)page->header_len, out);
    fwrite(page->body, 1, (size_t)page->body_len, out);
}

static int16_t *read_wav(const char *path, int *channels, long *rate, long *frames) {
    FILE *in = fopen(path, "rb");
    unsigned char head[12], chunk[8], fmt[40];
    if (!in || fread(head, 1, 12, in) != 12 || memcmp(head + 8, "WAVE", 4)) die("not a WAV file");
    *channels = 0;
    while (fread(chunk, 1, 8, in) == 8) {
        uint32_t size;
        memcpy(&size, chunk + 4, 4);
        if (!memcmp(chunk, "fmt ", 4)) {
            if (size < 16 || size > sizeof fmt || fread(fmt, 1, size, in) != size) die("fmt chunk");
            uint16_t ch, bits;
            uint32_t sr;
            memcpy(&ch, fmt + 2, 2);
            memcpy(&sr, fmt + 4, 4);
            memcpy(&bits, fmt + 14, 2);
            if (bits != 16) die("16-bit WAV expected");
            *channels = ch;
            *rate = (long)sr;
        } else if (!memcmp(chunk, "data", 4)) {
            if (!*channels) die("data before fmt");
            int16_t *pcm = malloc(size + 1);
            *frames = (long)(fread(pcm, 1, size, in) / (size_t)(2 * *channels));
            fclose(in);
            return pcm;
        } else {
            fseek(in, (long)(size + (size & 1)), SEEK_CUR);
        }
    }
    die("no data chunk");
    return NULL;
}

static void encode(int argc, char **argv) {
    int channels;
    long rate, frames;
    int16_t *pcm = read_wav(argv[2], &channels, &rate, &frames);
    FILE *out = fopen(argv[3], "wb");
    if (!out) die("cannot write");
    vorbis_info info;
    vorbis_info_init(&info);
    if (argc == 6 && !strcmp(argv[4], "quality")) {
        if (vorbis_encode_init_vbr(&info, channels, rate, (float)(atof(argv[5]) / 10))) die("mode");
    } else if (argc == 8 && !strcmp(argv[4], "managed")) {
        if (vorbis_encode_init(&info, channels, rate, atol(argv[7]), atol(argv[6]), atol(argv[5])))
            die("mode");
    } else {
        die("usage");
    }
    vorbis_comment comment;
    vorbis_comment_init(&comment);
    vorbis_dsp_state dsp;
    vorbis_block block;
    vorbis_analysis_init(&dsp, &info);
    vorbis_block_init(&dsp, &block);
    ogg_stream_state stream;
    ogg_stream_init(&stream, 0x4c4a);
    ogg_packet a, b, c;
    ogg_page page;
    vorbis_analysis_headerout(&dsp, &comment, &a, &b, &c);
    ogg_stream_packetin(&stream, &a);
    ogg_stream_packetin(&stream, &b);
    ogg_stream_packetin(&stream, &c);
    while (ogg_stream_flush(&stream, &page)) put(out, &page);
    for (long at = 0;; ) {
        long n = frames - at < 1024 ? frames - at : 1024;
        if (n > 0) {
            float **buffer = vorbis_analysis_buffer(&dsp, (int)n);
            for (long i = 0; i < n; i++)
                for (int ch = 0; ch < channels; ch++)
                    buffer[ch][i] = pcm[(at + i) * channels + ch] / 32768.f;
        }
        vorbis_analysis_wrote(&dsp, (int)n);  // 0 marks the end
        while (vorbis_analysis_blockout(&dsp, &block) == 1) {
            ogg_packet packet;
            vorbis_analysis(&block, NULL);
            vorbis_bitrate_addblock(&block);
            while (vorbis_bitrate_flushpacket(&dsp, &packet)) {
                ogg_stream_packetin(&stream, &packet);
                while (ogg_stream_pageout(&stream, &page)) put(out, &page);
            }
        }
        if (n == 0) break;
        at += n;
    }
    while (ogg_stream_flush(&stream, &page)) put(out, &page);
    if (fclose(out)) die("write failed");
}

static void decode(char **argv) {
    OggVorbis_File file;
    if (ov_fopen(argv[2], &file)) die("not an Ogg Vorbis file");
    FILE *out = fopen(argv[3], "wb");
    if (!out) die("cannot write");
    char buffer[8192];
    int link;
    for (;;) {
        long n = ov_read(&file, buffer, sizeof buffer, 0, 2, 1, &link);
        if (n == OV_HOLE) continue;
        if (n < 0) die("decode error");
        if (n == 0) break;
        fwrite(buffer, 1, (size_t)n, out);
    }
    ov_clear(&file);
    if (fclose(out)) die("write failed");
}

int main(int argc, char **argv) {
    if (argc >= 6 && !strcmp(argv[1], "enc")) encode(argc, argv);
    else if (argc == 4 && !strcmp(argv[1], "dec")) decode(argv);
    else die("usage");
    return 0;
}
