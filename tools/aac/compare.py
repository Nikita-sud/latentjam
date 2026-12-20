#!/usr/bin/env python3
"""Decodes each ADTS file with the tool and with ffmpeg, and prints how close the two are."""
import subprocess, sys, numpy as np, pathlib, tempfile
tool = sys.argv[1]; worst = 1e9
for path in sys.argv[2:]:
    with tempfile.TemporaryDirectory() as d:
        mine = pathlib.Path(d) / 'mine.f32'; ref = pathlib.Path(d) / 'ref.f32'
        r = subprocess.run([tool, path, str(mine)], capture_output=True, text=True)
        if r.returncode: print(f'{pathlib.Path(path).name:34s} TOOL FAILED {r.stderr.strip()}'); worst = -1; continue
        rate, ch, frames, errors = r.stdout.split()
        dec = ['ffmpeg', '-hide_banner', '-loglevel', 'error', '-y', '-c:a', 'aac', '-i', path, '-f', 'f32le', str(ref)]
        subprocess.run(dec, check=True)
        a = np.fromfile(mine, '<f4'); b = np.fromfile(ref, '<f4')
        n = min(len(a), len(b))
        if n == 0: print(f'{pathlib.Path(path).name:34s} empty'); worst = -1; continue
        err = a[:n].astype(np.float64) - b[:n]
        snr = 10*np.log10(max(np.sum(b[:n].astype(np.float64)**2), 1e-30) / max(np.sum(err**2), 1e-30))
        print(f'{pathlib.Path(path).name:34s} {rate:>6s} Hz {ch} ch frames {frames:>5s} errors {errors:>3s} '
              f'len {len(a)}/{len(b)}  SNR {snr:7.2f} dB  max err {np.max(np.abs(err)):.2e}')
        worst = min(worst, snr)
print('worst SNR', round(worst, 2))
