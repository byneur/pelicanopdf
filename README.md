<img src="assets/icon.svg" width="96" height="96" alt="Un pelícano con una página en el pico">

# PelicanoPDF

Un lector de PDF en Rust, sin dependencias, que se traga lo que le eches. Compite en
[pdf-arena](https://pdf-arena.com/), y se puede probar sin instalar nada en
[su web](https://byneur.github.io/pelicanopdf/) ([código](web)).

**Deriva de [H1st0ry PDF](https://github.com/felipe9962/h1st0ry-pdf) 0.1.8, de felipe9962**: el analizador, el
intérprete, las fuentes, los códecs y el rasterizador son suyos, y sin ese trabajo este pelícano no volaría.
El commit `b1bfc67` es su código con nuestro nombre; lo nuestro es lo que viene después, y cada fichero que
hemos cambiado lo dice en su cabecera ([NOTICE](NOTICE)). De sus versiones 0.1.10 y 0.1.11
vienen además los sombreados por función y los grupos de copias.

Los grupos de copias (el Infinito y el Fractal de PDF Arena) se componen desde la 0.6.0 con la misma resolución de
texturas que el juez de la arena, a propósito y con código propio.

## Qué cambia

- **Los JPEG se reparten mientras se leen.** Un hilo lee los datos comprimidos y los demás hacen el resto por
  tramos de filas, sin esperarse. También los progresivos.
- **Las fuentes y las fotos de una página se leen a la vez**, antes de empezar a dibujarla.
- **Las fotos se reducen sumando columnas enteras**, que se vectoriza bien, y luego a lo largo de la fila.
- **Lo opaco se copia.** Si nada se ve a través de una foto, no hay nada que mezclar, ni que leer debajo.
- **Los patrones y las máscaras de un solo dibujo se pintan en su sitio**, sin lienzo aparte. Muchos programas
  envuelven así cada foto, y las máscaras grandes se reparten entre los núcleos.
- **Cada letra se resuelve una vez.** De cada una, a cada tamaño, se hace un sello; una palabra es la lista de sus
  sellos con su sitio, y las formas, los trazos y las palabras se calculan entre todos los núcleos.
- **Lo que no pisa a nadie va directo a la página**, sin capa ni conversión, y el papel blanco no se repinta.
- **Lo que se repite de página en página** (una cenefa, un membrete, un fondo) se resuelve una vez, y la imagen de
  una página se reutiliza para la siguiente.
- **Sin costuras**: dos figuras, patrones o degradados que comparten borde no dejan ver lo que hay debajo.
- **La memoria justa.** Una foto comprimida dos veces pide poco más de lo que ocupa, no mil veces más, y una foto y su
  máscara se mezclan de cuatro en cuatro valores.
- **Las fotos giradas y tumbadas** se leen según se pintan, sin tablas de sumas ni copias intermedias.

## Usarlo

```sh
pelicanopdf ver documento.pdf                  # abre el visor en el navegador
pelicanopdf info documento.pdf                 # páginas, tamaño, versión, cifrado, metadatos
pelicanopdf texto documento.pdf -p 1-3,7       # el texto de esas páginas
pelicanopdf dibujar documento.pdf -o p.png -p 2 --ppp 200
pelicanopdf fichero.pdf 1008 salida 1 2 3      # adaptador de la arena
```

## Compilarlo

Rust 1.90 o posterior, y nada más:

```sh
cargo build --release
```

Pruebas: `cargo test --release --workspace`.

Variables de entorno del adaptador: `PELICANO_FINO=nunca|siempre` quita o fuerza el segundo pase,
`PELICANO_TRAZA=1` cuenta en la salida de errores si lo hubo y `PELICANO_PLAZO=segundos` cambia el plazo para
leer cada página.

## Licencia

[Apache-2.0](LICENSE), igual que H1st0ry PDF, con los avisos de autoría de [NOTICE](NOTICE). Los datos de terceros
que van dentro del binario están en [TERCEROS.md](TERCEROS.md).
