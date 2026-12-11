import numpy as np, wave, sys
def make(path, rate, channels, seconds=8, seed=1):
    rng = np.random.default_rng(seed); n = rate*seconds; t = np.arange(n)/rate
    f = 60*(2**(t/seconds*7.5))                       # sweep
    x = 0.25*np.sin(2*np.pi*np.cumsum(f)/rate)
    x += 0.15*np.sin(2*np.pi*440*t)*(np.sin(2*np.pi*0.7*t)>0)
    x += 0.05*rng.standard_normal(n)*(np.sin(2*np.pi*0.31*t)>0.5)   # noise bursts
    for c in range(0, n - 64, rate//3):                    # clicks force short windows
        x[c:c+40] += 0.6*np.hanning(40)*rng.choice([-1,1])
    y = np.roll(x, 37)*0.8 + 0.1*np.sin(2*np.pi*1234*t)             # a different right channel
    y += 0.04*rng.standard_normal(n)
    data = np.stack([x, y][:channels], axis=1)
    data = np.clip(data, -0.98, 0.98)
    with wave.open(path, 'wb') as w:
        w.setnchannels(channels); w.setsampwidth(2); w.setframerate(rate)
        w.writeframes((data*32767).astype('<i2').tobytes())
for rate in (44100, 48000, 22050, 32000):
    for ch in (1, 2): make(f'corpus/src_{rate}_{ch}.wav', rate, ch, seed=rate+ch)
