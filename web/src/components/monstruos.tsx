import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs"

/** Los PDFs de pdf-arena.com, dibujados por PelicanoPDF. Tiempos: `s`, la primera página a 1008 px. */
const MONSTRUOS = [
  { id: "gigapixel", s: "3,7 s", que: "Una sola imagen de 46.341 × 46.341 píxeles: 6 GB una vez descomprimida." },
  { id: "infinito", s: "1,5 s", que: "Un millón de páginas, cada una con su propio fractal y su marcador en el índice." },
  { id: "babel", s: "2 s", que: "Patrones dentro de patrones, 42 pisos: más celdas que átomos hay en el universo observable." },
  { id: "malla", s: "1,2 s", que: "36 millones de triángulos de color, plegados unos sobre otros." },
  { id: "ovillo", s: "1,9 s", que: "Un único trazado con un millón de aristas que se cruzan de lado a lado." },
  { id: "oraculo", s: "0,9 s", que: "El conjunto de Mandelbrot, calculado por el propio PDF píxel a píxel." },
  { id: "cebolla", s: "0,7 s", que: "Cien mil recortes seguidos, con la página entera pintada debajo de cada uno." },
  { id: "guiones", s: "0,1 s", que: "Mil líneas de guiones de una millonésima de punto. Unos diez billones de guiones." },
]
const nombre = (id: string) => (id === "oraculo" ? "oráculo" : id)

export function Monstruos() {
  return (
    <section id="monstruos" className="margen bg-white py-20 text-black lg:py-28">
      <h2 className="cartel max-w-[14ch] text-6xl sm:text-7xl lg:text-8xl">Lo que ya se ha tragado</h2>
      <p className="mt-6 max-w-[58ch]">
        <a className="underline underline-offset-4" href="https://pdf-arena.com/">
          pdf-arena
        </a>{" "}
        fabrica PDFs válidos pensados para tumbar lectores. Estos dibujos son de PelicanoPDF, sin retocar.
      </p>
      <Tabs defaultValue="malla" orientation="vertical" className="mt-12 gap-x-16 gap-y-8 max-lg:flex-col lg:mt-16">
        <TabsList
          variant="line"
          aria-label="Monstruos"
          className="items-start gap-0 p-0 max-lg:!flex-row max-lg:flex-wrap max-lg:justify-start max-lg:gap-x-5 lg:w-auto"
        >
          {MONSTRUOS.map((m) => (
            <TabsTrigger
              key={m.id}
              value={m.id}
              className="cartel h-auto !w-auto flex-none p-0 py-1 !font-extrabold text-4xl text-black/35 after:hidden hover:text-black sm:text-5xl lg:text-7xl"
            >
              {nombre(m.id)}
            </TabsTrigger>
          ))}
        </TabsList>
        {MONSTRUOS.map((m) => (
          <TabsContent key={m.id} value={m.id} className="grid content-start gap-x-8 gap-y-5 lg:ml-auto lg:max-w-[680px]">
            <img
              src={`./monstruos/${m.id}.webp`}
              alt={`Dibujo de ${nombre(m.id)}`}
              className="aspect-square w-full bg-[#ededed] object-contain"
              width="1100"
              height="1100"
            />
            <div className="flex items-start justify-between gap-6">
              <p className="max-w-[44ch] text-lg leading-snug text-balance">{m.que}</p>
              <p className="cartel text-5xl whitespace-nowrap sm:text-6xl">{m.s}</p>
            </div>
          </TabsContent>
        ))}
      </Tabs>
      <p className="mt-10 max-w-[70ch] text-sm text-muted-foreground">
        Lo que tarda el programa entero en abrir el fichero y dibujar la primera página a 1008 píxeles, medido por
        nosotros en un Linux de 4 núcleos. No son las cifras oficiales de la arena.
      </p>
    </section>
  )
}
