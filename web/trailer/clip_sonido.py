"""El sonido del clip vertical, con los instrumentos de musica.py: python3 clip_sonido.py salida.wav"""
import os
import sys

import numpy as np

fuente = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "musica.py"), encoding="utf-8").read()
fuente = fuente.replace("DUR = 44100, 50.0", "DUR = 44100, 9.95")
antes, resto = fuente.split("# ------------------------------------------------------------------ la pieza")
exec(antes)

TRAGO, ABRE, ZOOMS, FIN = 1.2, 2.35, (4.55, 5.55), 7.05


def toque(t0, vol=0.25):
    t = np.arange(int(0.05 * SR)) / SR
    poner(np.sin(2 * np.pi * 1500 * t) * np.exp(-t * 130), t0, vol, sala=0.15)


for t0 in (TRAGO, *ZOOMS):
    toque(t0)
t = np.arange(int(0.5 * SR)) / SR
glup = np.sin(2 * np.pi * np.cumsum(330 * np.exp(-((t - 0.18) / 0.1) ** 2) + 90) / SR) * rampa(len(t), 0.03, 0.2)
poner(glup, TRAGO + 0.35, 0.8, sala=0.25)
golpe(ABRE, 0.7)
campana(ABRE, 62, 0.12); campana(ABRE, 69, 0.08)
for i, t0 in enumerate(ZOOMS):
    tambor(t0 + 0.1, 0.6 + 0.2 * i, 52); campana(t0 + 0.1, 74 + 3 * i, 0.07)
subida(FIN - 1.2, 1.2, 0.2)
golpe(FIN, 1.1); bramido(FIN, [26, 38, 45, 54], 2.4, 0.35)
grito = np.concatenate([pelicano(0.34, 74, 0.8), np.zeros(int(0.05 * SR)), pelicano(0.62, 62)])
for k in range(4):
    poner(grito if k == 0 else banda(grito, 150, 3600 * 0.72 ** k, 1), FIN + 0.35 + 0.62 * k, 0.95 * 0.55 ** k, 0.7 * (-1) ** k * (k > 0), 0.25 + 0.15 * k)

# La misma sala y el mismo volumen que el tráiler
exec(resto[resto.index("# Sala:"):resto.index("# El silencio")] + "t = np.arange(N) / SR\ncalla = 1\n" + resto[resto.index("mezcla = (seco"):])
