# La web de PelicanoPDF

La página de [PelicanoPDF](..), hecha con Vite, React, Tailwind y shadcn/ui.
Se publica sola en GitHub Pages con cada cambio de esta carpeta en `main`.

Los PDFs que se le echan se abren en el navegador, con el motor en Rust compilado a WebAssembly: no se suben a
ningún sitio.

```sh
npm install
npm run dev       # en local
npm run build     # a dist/
npm run motor     # recompila public/pelicano.wasm (Rust y wasm32-wasip1)
```

## El tráiler

`trailer/guion.html` dibuja cada fotograma, y con `#ver` al final de la dirección lo reproduce sin sonido.
`trailer/musica.py` sintetiza la música, los golpes y el pelícano con numpy.

```sh
npx vite --port 5199 &
node trailer/grabar.mjs cuadros       # pide playwright
python3 trailer/musica.py musica.wav
ffmpeg -framerate 30 -i cuadros/%05d.jpg -i musica.wav -crf 20 -pix_fmt yuv420p trailer.mp4
```

## De quién es qué

PelicanoPDF deriva de [H1st0ry PDF](https://github.com/felipe9962/h1st0ry-pdf), de felipe9962. Los PDFs de
`public/pdfs` y los dibujos de `public/monstruos` salen del generador de
[pdf-arena](https://github.com/devruso-php-caca/pdf-arena). La letra es Archivo, con licencia OFL.

MIT o Apache-2.0, a elegir.
