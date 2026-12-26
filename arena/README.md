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
- **[PelicanoPDF](https://github.com/byneur/pelicanopdf)** (Apache-2.0): motor en Rust sin dependencias, **obra derivada de [H1st0ry PDF](https://github.com/felipe9962/h1st0ry-pdf) 0.1.8, de felipe9962**: suyos son el analizador, el intérprete, las fuentes, los códecs y el rasterizador. Cambia el dibujo de imágenes, patrones y máscaras: lee a la vez las fuentes y las fotos de cada página, transforma los JPEG mientras los lee, reduce las fotos sumando columnas enteras, copia lo opaco sin mezclarlo y pinta en su sitio los patrones y máscaras de un solo dibujo. Cargo lo descarga en el commit fijado en `medir/arena.py`; su binario `pelicanopdf` ya es el adaptador.
```
