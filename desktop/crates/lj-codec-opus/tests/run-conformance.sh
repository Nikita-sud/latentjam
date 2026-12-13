#!/bin/bash
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Conformance and bit-exactness runs for lj-codec-opus (test tooling, not part of the build).
#
#   DEMO=<this crate's examples/opus_demo binary>
#   LJ_OPUS_REF=<built libopus 1.3.1 tree: its opus_demo and .libs/libopus.a>   (see README.md)
#   LJ_OPUS_REF_DEFAULT=<optional second tree built with libopus's default flags>
#   OPUS_COMPARE=<opus_compare built from the same release's src/opus_compare.c>
#   LJ_OPUS_VECTORS=<dir1:dir2>   official vector directories (RFC 8251 set first)
#   LJ_OPUS_FIXTURES=<corpus from make-fixtures.sh>   (provides .tools/refdemo and .bit files)
#   bash run-conformance.sh OUTDIR
#
# Writes into OUTDIR:
#   conf_<set>_rust.csv, conf_<set>_ref.csv  run_vectors.sh's procedure (opus_demo -d RATE CH,
#       then opus_compare against testvectorNN.dec and testvectorNNm.dec) for 48/24/16/12/8 kHz,
#       mono and stereo. Columns: rate,channels,vector,exit(.dec),quality(.dec),exit(m.dec),
#       quality(m.dec),md5(output)
#   bitexact_vectors.csv, bitexact_corpus.csv  this crate's demo against refdemo over the same
#       reference library: output bytes (s16 or f32) and per-packet final ranges, with packet
#       loss, in-band FEC and output gain variants. SAME/DIFF per run.
#   fma_vectors.csv, fma_corpus.csv  (with LJ_OPUS_REF_DEFAULT and REFDEMO_DEFAULT, a refdemo
#       linked against that tree) f32 output difference against the default-flags build:
#       file,rate,channels,options,samples,differing,max_abs,rms
set -u
OUT=${1:?output directory}
mkdir -p "$OUT"
DEMO=${DEMO:?path to examples/opus_demo}
REF=${LJ_OPUS_REF:?}
CMP=${OPUS_COMPARE:?}
REFDEMO=${LJ_OPUS_FIXTURES:?}/.tools/refdemo
JOBS=${JOBS:-16}

conf_one() {
  DEMO=$1; VEC=$2; rate=$3; ch=$4; f=$5; CMP=$6
  T=$(mktemp)
  if ! $DEMO -d $rate $ch $VEC/testvector$f.bit $T >/dev/null 2>&1; then echo "$rate,$ch,$f,DECODE_FAIL"; rm -f $T; return; fi
  s=""; [ $ch = 2 ] && s="-s"
  q1=$($CMP $s -r $rate $VEC/testvector$f.dec $T 2>&1); r1=$?
  q1=$(echo "$q1" | grep -o "quality metric: [0-9.]*" | grep -o "[0-9.]*$")
  q2="-"; r2="-"
  if [ -e $VEC/testvector${f}m.dec ]; then
    q2=$($CMP $s -r $rate $VEC/testvector${f}m.dec $T 2>&1); r2=$?
    q2=$(echo "$q2" | grep -o "quality metric: [0-9.]*" | grep -o "[0-9.]*$")
  fi
  echo "$rate,$ch,$f,$r1,$q1,$r2,$q2,$(md5sum < $T | cut -c1-12)"
  rm -f $T
}
export -f conf_one

conf() { # conf DEMO VECDIR OUTCSV
  for rate in 48000 24000 16000 12000 8000; do for ch in 1 2; do for f in 01 02 03 04 05 06 07 08 09 10 11 12; do
    echo "$rate $ch $f"; done; done; done |
    xargs -P "$JOBS" -L1 bash -c 'conf_one '"$1 $2"' $0 $1 $2 '"$CMP" | sort -t, -k1,1nr -k2,2n -k3,3 > "$3"
}

bx_one() {
  RUST=$1; REFD=$2; f=$3; rate=$4; ch=$5; opts=$6
  t=$(mktemp -d)
  $RUST -d $rate $ch $opts -ranges $t/rr $f $t/r.out 2>$t/re; a=$?
  $REFD -d $rate $ch $opts -ranges $t/cr $f $t/c.out 2>$t/ce; b=$?
  if cmp -s $t/r.out $t/c.out && cmp -s $t/rr $t/cr && [ $a = $b ]; then res=SAME; else res=DIFF; fi
  echo "$res,$(basename $f),$rate,$ch,$opts,$(stat -c %s $t/c.out),$a/$b"
  rm -rf $t
}
export -f bx_one

bitexact() { # bitexact LISTFILE OUTCSV
  for f in $(cat "$1"); do for rate in 48000 24000 16000 12000 8000; do for ch in 1 2; do
    for opts in "" "-f32" "-f32 -lossevery 5" "-f32 -inbandfec -lossburst 9 3" "-inbandfec -lossevery 4" \
                "-f32 -gain -1500" "-f32 -gain 700 -lossevery 7" "-f32 -lossburst 20 6"; do
      echo "$f|$rate|$ch|$opts"; done; done; done; done |
    xargs -P "$JOBS" -I{} bash -c 'IFS="|" read f r c o <<< "{}"; bx_one '"$DEMO $REFDEMO"' "$f" "$r" "$c" "$o"' > "$2"
  echo "$(basename "$2"): $(grep -c ^SAME "$2") SAME, $(grep -c ^DIFF "$2") DIFF"
}

fdiff_src='#include <stdio.h>
#include <math.h>
int main(int c,char**v){FILE*a=fopen(v[1],"rb"),*b=fopen(v[2],"rb");float x,y;long n=0,d=0;double m=0,s=0;
while(fread(&x,4,1,a)==1&&fread(&y,4,1,b)==1){double e=fabs((double)x-(double)y);n++;if(x!=y)d++;if(e>m)m=e;s+=e*e;}
printf("%ld,%ld,%.3e,%.3e\n",n,d,m,n?sqrt(s/n):0);return 0;}'
echo "$fdiff_src" > "$OUT/fdiff.c" && gcc -O2 -o "$OUT/fdiff" "$OUT/fdiff.c" -lm
export FDIFF="$OUT/fdiff"

fma_one() {
  RUST=$1; REFD=$2; f=$3; rate=$4; ch=$5; opts=$6
  t=$(mktemp -d)
  $RUST -d $rate $ch -f32 $opts $f $t/r.out 2>/dev/null
  $REFD -d $rate $ch -f32 $opts $f $t/c.out 2>/dev/null
  echo "$(basename $f),$rate,$ch,$opts,$($FDIFF $t/r.out $t/c.out)"
  rm -rf $t
}
export -f fma_one

fma() { # fma LISTFILE OUTCSV
  for f in $(cat "$1"); do for rate in 48000 16000; do for ch in 1 2; do
    for opts in "" "-lossevery 5" "-inbandfec -lossburst 9 3"; do echo "$f|$rate|$ch|$opts"; done; done; done; done |
    xargs -P "$JOBS" -I{} bash -c 'IFS="|" read f r c o <<< "{}"; fma_one '"$DEMO $REFDEMO_DEFAULT"' "$f" "$r" "$c" "$o"' > "$2"
}

IFS=: read -r -a VDIRS <<< "${LJ_OPUS_VECTORS:?}"
for v in "${VDIRS[@]}"; do
  set_name=$(basename "$v")
  conf "$DEMO" "$v" "$OUT/conf_${set_name}_rust.csv"
  conf "$REF/opus_demo" "$v" "$OUT/conf_${set_name}_ref.csv"
  if [ -n "${LJ_OPUS_REF_DEFAULT:-}" ]; then conf "$LJ_OPUS_REF_DEFAULT/opus_demo" "$v" "$OUT/conf_${set_name}_refdefault.csv"; fi
  for side in rust ref; do
    awk -F, -v s="$set_name" -v d="$side" '{ if ($4==0 || $6==0) p++; n++ } END { print s, d ": " p "/" n " pass" }' "$OUT/conf_${set_name}_${side}.csv"
  done
done
ls "${VDIRS[0]}"/*.bit > "$OUT/vectors.list"
bitexact "$OUT/vectors.list" "$OUT/bitexact_vectors.csv"
ls "$LJ_OPUS_FIXTURES"/*.opus.bit "$LJ_OPUS_FIXTURES"/*.lost.bit 2>/dev/null | grep -v speed_ > "$OUT/corpus.list"
bitexact "$OUT/corpus.list" "$OUT/bitexact_corpus.csv"
if [ -n "${REFDEMO_DEFAULT:-}" ]; then
  fma "$OUT/vectors.list" "$OUT/fma_vectors.csv"
  fma "$OUT/corpus.list" "$OUT/fma_corpus.csv"
fi
