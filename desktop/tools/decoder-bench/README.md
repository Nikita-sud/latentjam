# The decoders against an earlier commit

Shows whether a change of the audio decoders kept every sample to the bit, and what it did to the
time of a song's analysis. Synthetic sound only.

- `song.py` writes a made-up stereo piece of four minutes as WAV; make the other formats of it with
  ffmpeg.
- `compare.py` runs `decode_digest` and `path_bench` (examples of `lj-analysis`) of two builds in
  turns over a folder of songs.

The workflow "Desktop inference speed" does this on two x86-64 machines for the commit named in its
`DECODER_BASE`.
