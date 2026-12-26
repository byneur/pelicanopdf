<img src="assets/icon.svg" width="96" height="96" alt="Un pelícano con una página en el pico">

# PelicanoPDF

Un lector de PDF en Rust, sin dependencias, que se traga lo que le eches. Compite en
[pdf-arena](https://pdf-arena.com/), y se puede probar sin instalar nada en
[su web](https://byneur.github.io/pelicanopdf/) ([código](web)).

**Deriva de [H1st0ry PDF](https://github.com/felipe9962/h1st0ry-pdf) 0.1.6, de felipe9962**: el analizador, el
intérprete, las fuentes, los códecs y el rasterizador son suyos, y sin ese trabajo este pelícano no volaría.
El primer commit es su código tal cual; lo nuestro es todo lo que viene después ([NOTICE.md](NOTICE.md)).

## Qué cambia

- **Imágenes por filas.** Una imagen a 4000 px eran unos 180 MB de RGBA en coma flotante que se reservaban, se
  escribían y se volvían a leer. Ahora cada banda de la página remuestrea solo las filas que pinta.
- **Las filas repetidas se hacen una vez.** Al ampliar, muchas filas seguidas salen de la misma línea de muestras.
- **Remuestreo en dos pasadas**, primero por columnas y luego a lo largo, sin reservar memoria en cada fila.
- **Lo opaco se copia.** Si nada se ve a través de la imagen, no hay nada que mezclar.

En la 0.2.0:

- **Las líneas de texto se pintan por trozos** que no comparten píxeles. Una fila que cruza una línea entera
  se topa con cientos de contornos; la que cruza unas pocas letras se resuelve de una pasada.
- **Los JPEG se reparten entre hilos**: uno lee los datos comprimidos y los demás hacen el resto, por tramos de filas.
- **El color CMYK se calcula según hace falta**, punto a punto de la tabla, y no la tabla entera de entrada.
- **Las fuentes de una página se leen a la vez**, antes de empezar a dibujarla.
- **Un intérprete de instrucciones TrueType** para las fuentes chinas de trazos sueltos (DFKai, MingLiU y
  parecidas), que sin él salen con las letras a medias. El código es nuestro, a partir de la especificación de
  OpenType; lo que esta no fija sigue a FreeType ([NOTICE.md](NOTICE.md)).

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

MIT o Apache-2.0, a elegir, igual que H1st0ry PDF.
