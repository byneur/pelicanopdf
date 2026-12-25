"""Música y efectos del tráiler, sintetizados desde cero con numpy: python3 musica.py salida.wav"""
import sys
import wave

import numpy as np

SR, DUR = 44100, 50.0
N = int(SR * DUR)
azar = np.random.default_rng(1940)
seco, mojado = np.zeros((2, N)), np.zeros((2, N))
hz = lambda midi: 440 * 2 ** ((midi - 69) / 12)


def poner(x, t, vol=1.0, pan=0.0, sala=0.35):
    x = np.atleast_2d(x)
    if len(x) == 1:
        x = np.vstack([x * np.sqrt(0.5 * (1 - pan)), x * np.sqrt(0.5 * (1 + pan))]) * 1.2
    i = int(t * SR)
    n = min(x.shape[1], N - i)
    seco[:, i:i + n] += vol * x[:, :n]
    mojado[:, i:i + n] += vol * sala * x[:, :n]


def banda(x, bajo, alto, orden=2):
    """Pasa banda en frecuencia, sin escalones."""
    f = np.fft.rfftfreq(x.shape[-1], 1 / SR) + 1e-6
    g = 1 / np.sqrt(1 + (f / alto) ** (2 * orden)) / np.sqrt(1 + (bajo / f) ** (2 * orden))
    return np.fft.irfft(np.fft.rfft(x) * g, x.shape[-1])


def rampa(n, sube, baja):
    t = np.arange(n) / SR
    return np.clip(t / sube, 0, 1) * np.clip((n / SR - t) / baja, 0, 1)


def armonicos(f, dur, corte, voces=5, desafina=0.006, vibrato=0.0, tope=60):
    """Sierra aditiva cuyo brillo `corte(t)` (en armónicos) cambia con el tiempo. En estéreo."""
    t = np.arange(int(dur * SR)) / SR
    c = corte(t)
    out = np.zeros((2, len(t)))
    for v in range(voces):
        d = 1 + desafina * (v - (voces - 1) / 2) / max(1, voces - 1) * 2
        fase = 2 * np.pi * (f * d * t + azar.random()) + vibrato * np.sin(2 * np.pi * (4.7 + 0.3 * v) * t + v)
        s = np.zeros(len(t))
        for k in range(1, min(tope, int(9000 / f)) + 1):
            s += np.sin(k * fase) / k * np.exp(-k / c)
        p = v / max(1, voces - 1)
        out += np.vstack([s * (1 - 0.7 * p), s * (0.3 + 0.7 * p)])
    return out / voces


def bramido(t0, notas, dur=3.2, vol=0.5, brillo=16):
    """El «BRAAAM» de los metales."""
    n = int(dur * SR)
    t = np.arange(n) / SR
    env = np.minimum(t / 0.05, 1) * np.exp(-t * 2.2 / dur) * np.clip((dur - t) / 0.4, 0, 1)
    corte = lambda t: 1.5 + brillo * np.minimum(t / 0.12, 1) * np.exp(-t * 2.6 / dur)
    s = sum(armonicos(hz(m), dur, corte, desafina=0.009) for m in notas) / np.sqrt(len(notas))
    poner(np.tanh(2.6 * s * env), t0, vol, sala=0.5)


def tambor(t0, vol=0.8, f=52, pan=0.0):
    t = np.arange(int(1.6 * SR)) / SR
    s = np.sin(2 * np.pi * (f * t + 1.9 * (1 - np.exp(-t * 26)))) * np.exp(-t * 4.2)
    piel = banda(azar.normal(size=len(t)), 90, 900) * np.exp(-t * 34) * 2.2
    poner(np.tanh(1.5 * (s + piel)), t0, vol, pan, 0.45)


def golpe(t0, vol=1.0):
    """Impacto de tráiler: subgrave que cae, tambor y polvo."""
    t = np.arange(int(3.5 * SR)) / SR
    sub = np.sin(2 * np.pi * (30 * t + 5.5 * (1 - np.exp(-t * 7)))) * np.exp(-t * 1.25)
    ruido = banda(azar.normal(size=(2, len(t))), 40, 2600, 1) * np.exp(-t * 7) * 0.9
    poner(np.tanh(1.7 * sub), t0, 0.75 * vol, sala=0.2)
    poner(ruido, t0, 0.5 * vol, sala=0.9)
    tambor(t0, 0.8 * vol, 44)


def plato(t0, vol=0.3, dur=4.0):
    t = np.arange(int(dur * SR)) / SR
    poner(banda(azar.normal(size=(2, len(t))), 3500, 14000) * np.exp(-t * 4.5 / dur), t0, vol, sala=0.6)


def subida(t0, dur, vol=0.35):
    t = np.arange(int(dur * SR)) / SR
    u = t / dur
    r = azar.normal(size=(2, len(t)))
    ruido = banda(r, 300, 1500) * (1 - u) + banda(r, 1500, 9000) * u
    tono = np.sin(2 * np.pi * 110 * dur / np.log(8) * (8 ** u - 1)) * 0.25
    env = u ** 2.5 * np.clip((dur - t) / 0.03, 0, 1)
    poner((ruido + tono) * env, t0, vol, sala=0.3)


def coro(t0, notas, dur, vol=0.16):
    """Un «aaah»: sierras con vibrato por los formantes de la vocal."""
    n = int(dur * SR)
    s = sum(armonicos(hz(m), dur, lambda t: 30 + 0 * t, voces=5, desafina=0.011, vibrato=0.09, tope=40) for m in notas)
    aa = banda(s, 560, 900, 3) * 1.7 + banda(s, 1000, 1350, 3) * 1.3 + banda(s, 2500, 3200, 3) * 0.8 + banda(s, 100, 420) * 0.5
    poner(aa * rampa(n, min(0.7, dur / 3), min(0.9, dur / 3)), t0, vol, sala=0.9)


def cuerda(t0, m, dur=0.22, vol=0.16, pan=0.0):
    t = np.arange(int(dur * SR)) / SR
    s = armonicos(hz(m), dur, lambda t: 9 * np.exp(-t * 9) + 1.5, voces=3)
    poner(s * np.minimum(t / 0.008, 1) * np.exp(-t * 10), t0, vol, sala=0.3)


def campana(t0, m, vol=0.12):
    t = np.arange(int(4 * SR)) / SR
    s = sum(a * np.sin(2 * np.pi * hz(m) * r * t) * np.exp(-t * d) for r, a, d in ((1, 1, 1), (2.76, 0.5, 2), (5.4, 0.25, 4), (0.5, 0.4, 0.8)))
    poner(s, t0, vol, sala=0.9)


def pelicano(dur, f0, suave=1.0):
    """Gruñido de pelícano adulto: pulsos roncos y desiguales por una garganta enorme."""
    n = int(dur * SR)
    t = np.arange(n) / SR
    u = t / dur
    f = f0 * (1 + 0.55 * np.sin(np.pi * u ** 0.7) - 0.25 * u) * (1 + 0.05 * banda(azar.normal(size=n), 2, 28) * 18)
    fase = np.cumsum(f) / SR
    pulso = np.exp(-(fase % 1) * 7) - 0.14
    # Cada segundo pulso, más flojo: la carraca de la garganta.
    pulso *= 1 - 0.45 * (np.floor(fase) % 2)
    aire = banda(azar.normal(size=n), 300, 3500) * (0.35 + 0.65 * np.exp(-(fase % 1) * 5)) * 0.8
    x = pulso + 0.5 * aire
    abre = np.sin(np.pi * np.clip(u * 1.15, 0, 1)) ** 0.5
    v = banda(x, 330, 560, 3) * 2.1 + banda(x, 850, 1250, 3) * (0.6 + 1.6 * abre) + banda(x, 1900, 2700, 3) * 0.9 * abre + banda(x, 60, 170) * 0.8
    v *= np.minimum(t / 0.035, 1) * np.clip((dur - t) / 0.12, 0, 1) * (0.55 + 0.45 * abre)
    v = np.tanh(3.2 * v / np.abs(v).max())
    return v * suave


# ------------------------------------------------------------------ la pieza, en re menor (ver guion.js)
D1, D2, A2, D3 = 26, 38, 45, 50

# Zumbido de fondo, hasta el silencio de antes del logo
t = np.arange(int(38.6 * SR)) / SR
z = armonicos(hz(D1), 38.6, lambda t: 3 + 2.5 * np.sin(2 * np.pi * t / 11) ** 2, voces=4, desafina=0.004, tope=14)
sopla = banda(azar.normal(size=(2, len(t))), 120, 700, 1) * (0.5 + 0.5 * np.sin(2 * np.pi * t / 7.3)) * 0.5
hueco = 1 - 0.85 * np.exp(-(((t - 17.7) / 0.7) ** 4))
poner((z + sopla) * rampa(len(t), 3, 0.12) * hueco, 0, 0.17, sala=0.4)

golpe(1.5, 0.7); campana(1.5, 62, 0.09)
golpe(5.0, 0.9); bramido(5.0, [D1, D2, A2], 3.4, 0.42)
for i, t0 in enumerate((9.0, 11.0, 13.0)):
    golpe(t0); bramido(t0, [[D1, D2, A2], [22, 34, 41], [24, 36, 43]][i], 2.2, 0.45); plato(t0, 0.1, 2)
    for k in (1.0, 1.25, 1.5, 1.75):
        tambor(t0 + k, 0.35 + 0.15 * (k > 1.4), 62, 0.4 * (-1) ** int(k * 4))
# Cuerdas a semicorcheas mientras salen los monstruos
for k in range(int((17.0 - 9.0) * 8)):
    t0 = 9 + k / 8
    base = [62, 58, 60, 62][min(3, int((t0 - 9) // 2))]
    cuerda(t0, base + [0, 0, 7, 0, 3 if base == 62 else 4, 0, 7, 12][k % 8], vol=0.07 + 0.13 * (t0 - 9) / 8)
for k in range(16):
    tambor(15 + k / 8, 0.25 + 0.03 * k, 66, 0.5 * (-1) ** k)
subida(15.0, 2.0, 0.3)
golpe(17.0, 1.0)

campana(18.0, 69, 0.1); campana(19.2, 65, 0.08)
coro(20.8, [50, 57], 3.2, 0.1); golpe(20.8, 0.6)

# Chan, chan, chan
for i, t0 in enumerate((24.0, 24.65, 25.3)):
    golpe(t0, 0.9 + 0.1 * i); bramido(t0, [[D2, A2, 53], [D2, 46, 53], [37, A2, 52]][i], [0.8, 0.8, 1.8][i], 0.55, 20); plato(t0, 0.14, 1.6)

# El anillo
for t0, dur, ac in ((26.6, 3.1, [50, 57, 62, 65]), (29.4, 2.7, [46, 58, 62, 65]), (31.8, 2.9, [43, 55, 62, 67]), (34.4, 2.6, [45, 57, 61, 64])):
    coro(t0, ac, dur + 0.4, 0.15)
    s = armonicos(hz(ac[0] - 12), dur + 0.3, lambda t: 6 + 0 * t, voces=5)
    poner(s * rampa(s.shape[1], 0.5, 0.5), t0, 0.2, sala=0.6)
    tambor(t0, 0.7, 46)
for i, m in enumerate((74, 77, 76, 72, 74, 69, 74, 77, 79, 77, 76, 73)):
    campana(26.9 + i * 0.78, m, 0.05)
# Cae en el pico, se lo traga
subida(35.6, 2.6, 0.42)
for k in range(20):
    tambor(36.2 + 2.0 * (k / 20) ** 0.75, 0.2 + 0.03 * k, 60, 0.5 * (-1) ** k)
t = np.arange(int(0.45 * SR)) / SR  # glup
glup = np.sin(2 * np.pi * np.cumsum(330 * np.exp(-((t - 0.16) / 0.09) ** 2) + 95) / SR) * rampa(len(t), 0.03, 0.2)
poner(glup, 38.45, 0.55, sala=0.25)

# PAMMM
P = 39.4
golpe(P, 1.5); golpe(P + 0.02, 0.8); plato(P, 0.42, 6)
bramido(P, [D1, D2, A2, D3, 54, 57], 5.2, 0.85, 26)
coro(P, [50, 57, 62, 66, 69], 4.6, 0.17)
tambor(P + 1.4, 0.6, 46); tambor(P + 1.6, 0.8, 46); golpe(P + 1.8, 0.8)

# El pelícano, y su eco
E0, PASO = 44.0, 0.62
grito = np.concatenate([pelicano(0.34, 74, 0.8), np.zeros(int(0.05 * SR)), pelicano(0.62, 62)])
for k in range(8):
    x = grito if k == 0 else banda(grito, 150, 3600 * 0.72 ** k, 1)
    poner(x, E0 + k * PASO, 0.95 * 0.6 ** k, 0 if k == 0 else 0.75 * (-1) ** k, 0.25 + 0.16 * k)

# Sala: ruido que se apaga, más largo en los graves
t = np.arange(int(3.2 * SR)) / SR
ir = azar.normal(size=(2, len(t)))
ir = banda(ir, 120, 1800, 1) * np.exp(-t * 1.9) + 0.6 * banda(ir, 1800, 7000, 1) * np.exp(-t * 4.5)
ir /= np.sqrt((ir ** 2).sum(1, keepdims=True))
L = 2 ** int(np.ceil(np.log2(N + len(t))))
cola = np.fft.irfft(np.fft.rfft(mojado, L) * np.fft.rfft(ir, L), L)[:, :N]
# El silencio de antes del logo es silencio de verdad
t = np.arange(N) / SR
calla = 1 - 0.97 * np.clip((t - 38.95) / 0.25, 0, 1) * (t < P)
mezcla = (seco + 0.8 * cola) * calla
mezcla = np.tanh(1.15 * mezcla / np.percentile(np.abs(mezcla), 99.7))
mezcla *= np.clip((DUR - t) / 1.0, 0, 1) * 0.93 / np.abs(mezcla).max()
with wave.open(sys.argv[1], "wb") as f:
    f.setnchannels(2); f.setsampwidth(2); f.setframerate(SR)
    f.writeframes((mezcla.T * 32767).astype("<i2").tobytes())
r = [np.sqrt((mezcla[:, int(a * SR):int((a + 1) * SR)] ** 2).mean()) for a in range(int(DUR))]
print("rms por segundo:", " ".join(f"{20 * np.log10(v + 1e-6):.0f}" for v in r))
