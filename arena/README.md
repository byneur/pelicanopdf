# Entrada en pdf-arena

Lo que lleva el PR a [pdf-arena](https://github.com/devruso-php-caca/pdf-arena) para medir PelicanoPDF.
El binario `pelicanopdf` ya es el adaptador (protocolo `estandar`).

1. **La ficha**: [`pelicanopdf.json`](pelicanopdf.json), en `medir/contrincantes/`.
2. **La receta**, en `compilar()` de `medir/arena.py`, dentro del bloque `if cargo:`, con
   `PELICANOPDF_COMMIT` junto a las demás versiones:

```python
        # PelicanoPDF: motor en Rust derivado de H1st0ry; su binario `pelicanopdf` ya es el adaptador.
        dir_pelicano = os.path.join(LECT, 'pelicanopdf')
        trabajos.append(('pelicanopdf', ['sh', '-c', shlex.join([
            'env', f'CARGO_HOME={os.path.join(LECT, "rust", "cargo")}',
            f'RUSTC={os.path.join(os.path.dirname(cargo), "rustc")}', cargo, 'install',
            '--git', 'https://github.com/byneur/pelicanopdf.git', '--rev', PELICANOPDF_COMMIT,
            '--locked', '--force', '--root', dir_pelicano, '--bin', 'pelicanopdf', 'pelicanopdf']) + ' && ' +
            shlex.join(['cp', os.path.join(dir_pelicano, 'bin', 'pelicanopdf'), os.path.join(BIN, 'pelicanopdf')])]))
```

3. **El párrafo** de `TEXTO_LECTORES`:

```
- **[PelicanoPDF](https://github.com/byneur/pelicanopdf)** (Apache-2.0): motor en Rust sin dependencias, **obra derivada de [H1st0ry PDF](https://github.com/felipe9962/h1st0ry-pdf) 0.1.8, de felipe9962**: suyos son el analizador, el intérprete, las fuentes, los códecs y el rasterizador, y de sus versiones 0.1.10 y 0.1.11 vienen también los sombreados por función (con el mismo orden de cálculo del punto de cada píxel) y los grupos de copias. Cambia cómo se dibuja: resuelve cada letra una vez y la repite como un sello, calcula figuras, trazos y palabras entre todos los núcleos, pinta directo en la página lo que no pisa a nadie, guarda resueltos los formularios que se repiten de página en página, reparte la lectura de los JPEG, copia lo opaco sin mezclarlo y cierra las costuras entre figuras que comparten borde. Los grupos hechos de copias de otros (el Infinito y el Fractal) los compone, a propósito, con la misma resolución de texturas que `medir/referencia.py`: lados potencia de dos, cuatro muestras por píxel y copias interpoladas, con código propio. Cargo lo descarga en el commit fijado en `medir/arena.py`; su binario `pelicanopdf` ya es el adaptador.
```
