/* Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 *
 * How long libavcodec takes for whole files, opening included, on one thread: a measure to compare
 * the app's own decoders with. It calls the library a system has installed; nothing of FFmpeg is in
 * the app, its packages or its dependencies.
 *
 *   cc -O2 reference.c -o reference $(pkg-config --cflags --libs libavformat libavcodec libavutil)
 *   reference <runs> <decoder or -> <file>...     per file a line `name frames median-ms`
 */
#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1e3 + t.tv_nsec / 1e6;
}

static long decode_all(const char *path, const char *want) {
    AVFormatContext *file = NULL;
    AVCodecContext *ctx = NULL;
    AVPacket *packet = av_packet_alloc();
    AVFrame *frame = av_frame_alloc();
    long frames = -1;
    if (avformat_open_input(&file, path, NULL, NULL) < 0) goto end;
    if (avformat_find_stream_info(file, NULL) < 0) goto end;
    int stream = av_find_best_stream(file, AVMEDIA_TYPE_AUDIO, -1, -1, NULL, 0);
    if (stream < 0) goto end;
    AVCodecParameters *par = file->streams[stream]->codecpar;
    const AVCodec *codec =
        strcmp(want, "-") ? avcodec_find_decoder_by_name(want) : avcodec_find_decoder(par->codec_id);
    if (!codec || codec->id != par->codec_id) goto end;
    ctx = avcodec_alloc_context3(codec);
    avcodec_parameters_to_context(ctx, par);
    ctx->thread_count = 1;
    if (avcodec_open2(ctx, codec, NULL) < 0) goto end;
    frames = 0;
    for (int more = 1; more;) {
        more = av_read_frame(file, packet) >= 0;
        if (more && packet->stream_index != stream) {
            av_packet_unref(packet);
            continue;
        }
        avcodec_send_packet(ctx, more ? packet : NULL);
        av_packet_unref(packet);
        while (avcodec_receive_frame(ctx, frame) >= 0) frames += frame->nb_samples;
    }
end:
    avcodec_free_context(&ctx);
    avformat_close_input(&file);
    av_packet_free(&packet);
    av_frame_free(&frame);
    return frames;
}

static int by_size(const void *a, const void *b) {
    double x = *(const double *)a, y = *(const double *)b;
    return (x > y) - (x < y);
}

int main(int argc, char **argv) {
    if (argc < 4) return 2;
    int runs = atoi(argv[1]);
    if (runs < 1) runs = 1;
    double *ms = malloc(sizeof *ms * runs);
    av_log_set_level(AV_LOG_QUIET);
    for (int i = 3; i < argc; i++) {
        const char *slash = strrchr(argv[i], '/');
        const char *name = slash ? slash + 1 : argv[i];
        long frames = decode_all(argv[i], argv[2]);
        if (frames < 0) {
            printf("%s - -\n", name);
            continue;
        }
        for (int r = 0; r < runs; r++) {
            double started = now();
            decode_all(argv[i], argv[2]);
            ms[r] = now() - started;
        }
        qsort(ms, runs, sizeof *ms, by_size);
        printf("%s %ld %.3f\n", name, frames, ms[runs / 2]);
    }
    free(ms);
    return 0;
}
