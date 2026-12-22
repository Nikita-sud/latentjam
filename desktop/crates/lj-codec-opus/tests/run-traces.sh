#!/bin/bash
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Layer-by-layer comparison against the reference (test tooling, not part of the build): two
# test-only C programs, compiled here against a built libopus 1.3.1 tree, call the reference
# silk_Decode and celt_decode_with_ec directly on the SILK and CELT frames of .bit files and
# write traces (output samples, range decoder state, final range per frame); the crate's unit
# tests silk::tests::matches_reference_traces and celt::tests::matches_reference_traces replay
# them through the Rust SILK and CELT decoders and compare every value.
#
#   LJ_OPUS_REF=<built libopus 1.3.1 tree>   (the -ffp-contract=off, no-intrinsics build for
#                                              exact float equality; see README.md)
#   CRATE=<this crate's directory, inside a workspace cargo can load>
#   bash run-traces.sh WORKDIR BITFILE...     (e.g. the official testvector*.bit and corpus .bit)
# Runs every rate (48/24/16/12/8 kHz), mono and stereo, SILK loss modes 0/1/2 (none, PLC every
# 7th packet, FEC) and CELT loss patterns 0/5/-7 (none, every 5th frame, 7 of every 25).
set -eu
W=${1:?work directory}; shift
REF=${LJ_OPUS_REF:?}
CRATE=${CRATE:?}
mkdir -p "$W"
cat > "$W/silk_trace.c" <<'CEOF'
/* Test-only harness: drives the reference silk_Decode over the SILK parts of an Opus .bit
   stream (opus_demo format) and writes a trace the Rust port is compared with. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "opus_types.h"
#include "entdec.h"
#include "API.h"

static unsigned char *buf; static long nbytes;
typedef struct { long off; int len; } Pkt;
static Pkt pk[200000]; static int npk;

static int parse_frames(const unsigned char *d, int len, const unsigned char **fr, int *fl) {
  int toc, code, n, i, pad = 0, cbr;
  if (len < 1) return -1;
  toc = d[0]; code = toc & 3; d++; len--;
  if (code == 0) { fr[0] = d; fl[0] = len; return 1; }
  if (code == 1) { if (len & 1) return -1; fr[0] = d; fl[0] = len / 2; fr[1] = d + len / 2; fl[1] = len / 2; return 2; }
  if (code == 2) {
    int s; if (len < 1) return -1; s = d[0]; d++; len--;
    if (s >= 252) { if (len < 1) return -1; s += 4 * d[0]; d++; len--; }
    if (s > len) return -1; fr[0] = d; fl[0] = s; fr[1] = d + s; fl[1] = len - s; return 2;
  }
  if (len < 1) return -1;
  n = d[0] & 63; cbr = !(d[0] & 128); { int p = d[0] & 64; d++; len--;
  if (p) { int t; do { if (len < 1) return -1; t = d[0]; d++; len--; pad += t == 255 ? 254 : t; } while (t == 255); } }
  if (n < 1 || len < pad) return -1; len -= pad;
  if (cbr) { if (len % n) return -1; for (i = 0; i < n; i++) { fr[i] = d + i * (len / n); fl[i] = len / n; } return n; }
  { int tot = 0; for (i = 0; i < n - 1; i++) { int s; if (len < 1) return -1; s = d[0]; d++; len--;
      if (s >= 252) { if (len < 1) return -1; s += 4 * d[0]; d++; len--; } fl[i] = s; tot += s; }
    if (tot > len) return -1; fl[n - 1] = len - tot; for (i = 0; i < n; i++) { fr[i] = d; d += fl[i]; } return n; }
}

static FILE *out;
static void *dec;
static silk_DecControlStruct ctl;
static void put32(int v) { fwrite(&v, 4, 1, out); }

static void run_frame(const unsigned char *d, int len, int toc, int lost, int api_ch, int rate) {
  ec_dec ec; int config = toc >> 3, ms, frame_size, done = 0; opus_int16 pcm[5760 * 2];
  ec_dec_init(&ec, (unsigned char *)d, len);
  ctl.nChannelsInternal = (toc & 4) ? 2 : 1; ctl.nChannelsAPI = api_ch; ctl.API_sampleRate = rate;
  ctl.internalSampleRate = config < 4 ? 8000 : config < 8 ? 12000 : 16000;
  if (config < 12) { static const int t[4] = {10, 20, 40, 60}; ms = t[config & 3]; }
  else ms = (config & 1) ? 20 : 10;
  ctl.payloadSize_ms = ms; frame_size = ms * rate / 1000;
  do {
    opus_int32 n = 0; int ret, i;
    ret = silk_Decode(dec, &ctl, lost, done == 0, &ec, pcm, &n, 0);
    put32(ret); put32(n);
    for (i = 0; i < n * api_ch; i++) fwrite(&pcm[i], 2, 1, out);
    put32((int)ec.rng); put32(ec_tell(&ec)); put32(ctl.prevPitchLag);
    if (ret || n <= 0) break;
    done += n;
  } while (done < frame_size);
}

int main(int argc, char **argv) {
  FILE *f; int size, i, api_ch, rate, lossmode, prev_celt = 0, have_silk = 0, prev_toc = 0;
  if (argc < 6) { fprintf(stderr, "usage: in.bit out.trace rate channels lossmode(0 none,1 plc,2 fec)\n"); return 1; }
  rate = atoi(argv[3]); api_ch = atoi(argv[4]); lossmode = atoi(argv[5]);
  f = fopen(argv[1], "rb"); fseek(f, 0, SEEK_END); nbytes = ftell(f); fseek(f, 0, SEEK_SET);
  buf = malloc(nbytes); if (fread(buf, 1, nbytes, f) != (size_t)nbytes) return 1; fclose(f);
  { long o = 0; while (o + 8 <= nbytes) { int l = buf[o] << 24 | buf[o+1] << 16 | buf[o+2] << 8 | buf[o+3];
      if (l < 0 || o + 8 + l > nbytes) break; pk[npk].off = o + 8; pk[npk].len = l; npk++; o += 8 + l; } }
  silk_Get_Decoder_Size(&size); dec = calloc(1, size); silk_InitDecoder(dec);
  out = fopen(argv[2], "wb");
  for (i = 0; i < npk; i++) {
    const unsigned char *d = buf + pk[i].off; int len = pk[i].len, lost;
    const unsigned char *fr[48]; int fl[48], nf, j;
    lost = len == 0 || (lossmode && i % 7 == 3);
    if (lost) {
      int nlen = i + 1 < npk ? pk[i + 1].len : 0;
      const unsigned char *nd = i + 1 < npk ? buf + pk[i + 1].off : NULL;
      if (lossmode == 2 && nlen > 0 && (nd[0] >> 3) < 16 && !prev_celt && have_silk
          && (nf = parse_frames(nd, nlen, fr, fl)) > 0) {
        run_frame(fr[0], fl[0], nd[0], 2, api_ch, rate);
      } else if (!prev_celt && have_silk) {
        run_frame(NULL, 0, prev_toc, 1, api_ch, rate);
      }
      continue;
    }
    if ((d[0] >> 3) >= 16) { prev_celt = 1; continue; }
    if (prev_celt) { silk_InitDecoder(dec); prev_celt = 0; }
    nf = parse_frames(d, len, fr, fl);
    if (nf < 1) continue;
    for (j = 0; j < nf; j++) run_frame(fr[j], fl[j], d[0], 0, api_ch, rate);
    have_silk = 1; prev_toc = d[0];
  }
  fclose(out);
  return 0;
}
CEOF
cat > "$W/celt_trace.c" <<'CEOF'
/* Test-only harness: runs the reference CELT decoder (celt_decode_with_ec) over the CELT-only
   frames of an opus_demo .bit file and dumps output + final range per frame. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "opus.h"
#include "celt.h"
static unsigned rd32(FILE *f, int *ok){unsigned char b[4]; if(fread(b,1,4,f)!=4){*ok=0;return 0;} return (unsigned)b[0]<<24|b[1]<<16|b[2]<<8|b[3];}
int main(int argc,char**argv){
  if(argc<6){fprintf(stderr,"usage: in.bit rate channels plc_every out\n");return 1;}
  FILE *in=fopen(argv[1],"rb"), *out=fopen(argv[5],"wb");
  int rate=atoi(argv[2]), ch=atoi(argv[3]), plc=atoi(argv[4]);
  CELTDecoder *st=malloc(celt_decoder_get_size(ch));
  if(celt_decoder_init(st,rate,ch)!=OPUS_OK){fprintf(stderr,"init\n");return 1;}
  celt_decoder_ctl(st, CELT_SET_SIGNALLING(0));
  int ds=48000/rate; long nframes=0;
  static unsigned char pkt[1500*8]; static float pcm[960*2];
  for(;;){
    int ok=1; unsigned len=rd32(in,&ok); unsigned fr=rd32(in,&ok); if(!ok)break;
    if(len>sizeof(pkt))break; if(fread(pkt,1,len,in)!=len)break;
    if(len==0)continue;
    int cfg=pkt[0]>>3; if(cfg<16)continue;
    const unsigned char *frames[48]; opus_int16 sizes[48]; int off;
    int n=opus_packet_parse(pkt,len,NULL,frames,sizes,&off);
    if(n<=0)continue;
    int bw=(cfg-16)>>2; int endband= bw==0?13: bw==1?17: bw==2?19:21;
    celt_decoder_ctl(st, CELT_SET_END_BAND(endband));
    celt_decoder_ctl(st, CELT_SET_CHANNELS((pkt[0]&4)?2:1));
    celt_decoder_ctl(st, CELT_SET_START_BAND(0));
    int fs=(120<<(cfg&3))/ds;
    for(int i=0;i<n;i++){
      int lost = plc>0 ? (nframes%plc)==(plc-1) : plc<0 ? (nframes%25) < -plc : 0;
      int ret=celt_decode_with_ec(st, lost?NULL:frames[i], lost?0:sizes[i], pcm, fs, NULL, 0);
      opus_uint32 rng; celt_decoder_ctl(st, OPUS_GET_FINAL_RANGE(&rng));
      unsigned char kind=lost; fwrite(&kind,1,1,out); fwrite(&ret,4,1,out); fwrite(&rng,4,1,out); fwrite(&fr,4,1,out);
      int islast=(i==n-1); fwrite(&islast,4,1,out);
      int hdr[4]={endband,(pkt[0]&4)?2:1,fs,lost?-1:sizes[i]}; fwrite(hdr,4,4,out);
      if(!lost)fwrite(frames[i],1,sizes[i],out);
      if(ret>0)fwrite(pcm,4,ret*ch,out);
      nframes++;
    }
  }
  fclose(out); return 0;
}
CEOF
INC="-I$REF/include -I$REF/celt -I$REF/silk -I$REF/silk/float -I$REF -DHAVE_CONFIG_H"
gcc -O2 $INC -o "$W/silk_trace" "$W/silk_trace.c" "$REF/.libs/libopus.a" -lm
gcc -O2 $INC -o "$W/celt_trace" "$W/celt_trace.c" "$REF/.libs/libopus.a" -lm
cd "$CRATE"
for rate in 48000 24000 16000 12000 8000; do
  for ch in 1 2; do
    D="$W/tr"; rm -rf "$D"; mkdir -p "$D"; : > "$D/silk.list"; : > "$D/celt.list"
    for v in "$@"; do
      b=$(basename "$v" .bit)
      for l in 0 1 2; do
        "$W/silk_trace" "$v" "$D/$b.s$l.tr" $rate $ch $l && echo "$v $D/$b.s$l.tr $rate $ch $l" >> "$D/silk.list"
      done
      for p in 0 5 -7; do
        "$W/celt_trace" "$v" $rate $ch $p "$D/$b.c$p.tr" && echo "$rate $ch $D/$b.c$p.tr exact" >> "$D/celt.list"
      done
    done
    echo "== rate $rate, $ch channel(s): $(wc -l < "$D/silk.list") SILK and $(wc -l < "$D/celt.list") CELT traces"
    LJ_SILK_TRACE_LIST="$D/silk.list" LJ_CELT_TRACE_LIST="$D/celt.list" \
      cargo test --release -p lj-codec-opus --lib matches_reference_traces -- --ignored --nocapture --test-threads 2 2>&1 |
      grep -E "compared|traces|differ|panicked|test result" | head -8
  done
done
rm -rf "$W/tr"
