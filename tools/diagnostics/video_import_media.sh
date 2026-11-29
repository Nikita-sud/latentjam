#!/bin/bash
# Makes the videos "Import audio from a video" (issue #44) was checked with by hand, into the folder given as the
# first argument. Needs ffmpeg with libx264. Every file carries a 330 Hz tone at 5 % volume; nothing here has to be
# listened to, and the emulators it is used with are started with -no-audio.
#
# What the import does with each, as measured on emulators (Android 17 for all, 10 and 7 for those marked *):
#
#   talk with tags.mp4           imported: title, artist and album from the video, 0:40 *
#   plain.mov                    imported: no tags, the track is titled by the file's name
#   short sound.mp4              imported, 0:10 (the sound ends 30 s before the picture)
#   fragmented.mp4               imported, 0:40 (a fragmented file declares no length for its tracks)
#   fragmented short sound.mp4   imported, 0:10
#   mkv whole.mkv                imported, 0:40
#   mkv short sound.mkv          imported, 0:10 (Matroska declares the file's length for every track) *
#   trimmed start.mp4 / .mov     imported, 0:40: a trim that hides the first 12 s leaves their sound in the track *
#   cut short.mp4                "Could not take the sound from this file." (40 % of a file; refused on 17 and 10)
#   no sound.mp4                 "This video has no sound."
#   dolby sound.mp4              "The sound of this video is in a format that cannot be saved as a track."
#   stream.ts                    the same message (AAC behind a header per frame)
#   protected.mp4                the same message (encrypted; the platform says so only in the track's format)
#   <83 x 語>.mp4                 imported under the first 66 characters (a file name holds 255 bytes)
#   day long.mp4                 with --long only: 24 h, 92 MB, about 85 s to import on an emulator; long enough to
#                                leave the page or to cancel
set -euo pipefail

out="${1:?usage: video_import_media.sh <folder> [--long]}"
mkdir -p "$out"
cd "$out"

ff=(ffmpeg -hide_banner -loglevel error -y)
picture=(-f lavfi -i "color=c=black:s=64x64:r=5:d=40")
sound40=(-f lavfi -i "sine=frequency=330:sample_rate=44100:duration=40")
sound10=(-f lavfi -i "sine=frequency=330:sample_rate=44100:duration=10")
encode=(-filter:a volume=0.05 -c:v libx264 -pix_fmt yuv420p -c:a aac -b:a 64k)

"${ff[@]}" "${picture[@]}" "${sound40[@]}" "${encode[@]}" \
    -metadata title="An evening talk" -metadata artist="The speaker" -metadata album="Evenings" "talk with tags.mp4"
"${ff[@]}" "${picture[@]}" "${sound40[@]}" "${encode[@]}" -map_metadata -1 -f mov "plain.mov"
"${ff[@]}" "${picture[@]}" "${sound10[@]}" "${encode[@]}" "short sound.mp4"
"${ff[@]}" "${picture[@]}" "${sound40[@]}" "${encode[@]}" -movflags +frag_keyframe+empty_moov+default_base_moof "fragmented.mp4"
"${ff[@]}" "${picture[@]}" "${sound10[@]}" "${encode[@]}" -movflags +frag_keyframe+empty_moov+default_base_moof "fragmented short sound.mp4"
"${ff[@]}" "${picture[@]}" "${sound40[@]}" "${encode[@]}" "mkv whole.mkv"
"${ff[@]}" "${picture[@]}" "${sound10[@]}" "${encode[@]}" "mkv short sound.mkv"

# One key frame for the whole picture: a cut at 12 s then keeps every sample and hides the start with edit lists.
"${ff[@]}" "${picture[@]}" "${sound40[@]}" "${encode[@]}" -g 1000 -keyint_min 1000 -sc_threshold 0 "one gop.mp4"
"${ff[@]}" -ss 12 -i "one gop.mp4" -c copy "trimmed start.mp4"
"${ff[@]}" -ss 12 -i "one gop.mp4" -c copy -f mov "trimmed start.mov"
rm "one gop.mp4"

# The index first, so that what is left after the cut still opens.
"${ff[@]}" "${picture[@]}" "${sound40[@]}" "${encode[@]}" -movflags +faststart "whole.mp4"
head -c $(( $(wc -c < "whole.mp4") * 4 / 10 )) "whole.mp4" > "cut short.mp4"
rm "whole.mp4"

"${ff[@]}" "${picture[@]}" -c:v libx264 -pix_fmt yuv420p "no sound.mp4"
"${ff[@]}" "${picture[@]}" "${sound40[@]}" -filter:a volume=0.05 -c:v libx264 -pix_fmt yuv420p -c:a ac3 -b:a 96k "dolby sound.mp4"
"${ff[@]}" "${picture[@]}" "${sound40[@]}" "${encode[@]}" -f mpegts "stream.ts"
"${ff[@]}" "${picture[@]}" "${sound40[@]}" "${encode[@]}" -encryption_scheme cenc-aes-ctr \
    -encryption_key 00112233445566778899aabbccddeeff -encryption_kid 0123456789abcdef0123456789abcdef "protected.mp4"
cp "talk with tags.mp4" "$(printf '語%.0s' $(seq 1 83)).mp4"

if [ "${2:-}" = "--long" ]; then
    "${ff[@]}" -f lavfi -i "color=c=black:s=16x16:r=1:d=86400" -f lavfi -i "sine=frequency=330:sample_rate=8000:duration=86400" \
        -filter:a volume=0.05 -c:v libx264 -preset ultrafast -pix_fmt yuv420p -c:a aac -b:a 8k \
        -metadata title="A day of talk" "day long.mp4"
fi

ls -l
