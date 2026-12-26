/** Nuestra batería de interactividad, intercalando los dos lectores: suma de tiempos, en milisegundos. */
const TIEMPOS = [
  { que: "Ampliar a 4000 px", antes: 2037, ahora: 1653 },
  { que: "Pasar páginas", antes: 6503, ahora: 5247 },
  { que: "Abrir", antes: 1160, ahora: 1017 },
]
const MAYOR = 6503
const s = (ms: number) => `${(ms / 1000).toLocaleString("es", { minimumFractionDigits: 2, maximumFractionDigits: 2 })} s`

function Barra({ nombre, ms, llena }: { nombre: string; ms: number; llena?: boolean }) {
  return (
    <div className="grid grid-cols-[6.5rem_1fr] items-center gap-3 text-[15px] sm:grid-cols-[7.5rem_1fr]">
      <span className={llena ? "font-semibold" : undefined}>{nombre}</span>
      <div className="flex items-center gap-3">
        <div className={`h-7 border-2 border-black ${llena ? "bg-black" : ""}`} style={{ width: `${(78 * ms) / MAYOR}%` }} />
        <span className="whitespace-nowrap tabular-nums">{s(ms)}</span>
      </div>
    </div>
  )
}

export function Procedencia() {
  return (
    <section id="procedencia" className="margen grid gap-x-16 gap-y-12 bg-white py-20 text-black lg:grid-cols-2 lg:py-28">
      <div className="max-w-[58ch] space-y-5">
        <h2 className="cartel mb-8 text-6xl sm:text-7xl lg:text-8xl">A hombros de H1st0ry</h2>
        <p>
          PelicanoPDF deriva de{" "}
          <a className="underline underline-offset-4" href="https://github.com/felipe9962/h1st0ry-pdf">
            H1st0ry PDF
          </a>
          , de felipe9962. El analizador, las fuentes, los códecs y el rasterizador son suyos, y sin ese trabajo este
          pelícano no volaría.
        </p>
        <p>
          Lo nuestro es cómo se come las fotos: las lee todas a la vez, reparte cada JPEG entre los núcleos mientras lo
          descomprime y no mezcla lo que tapa del todo. También pinta en su sitio los patrones y máscaras que solo llevan
          un dibujo dentro.
        </p>
      </div>
      <div className="self-end">
        <div className="space-y-8">
          {TIEMPOS.map((t) => (
            <div key={t.que} className="space-y-2">
              <h3 className="text-lg font-semibold">{t.que}</h3>
              <Barra nombre="PelicanoPDF" ms={t.ahora} llena />
              <Barra nombre="H1st0ry 0.1.8" ms={t.antes} />
            </div>
          ))}
        </div>
        <p className="mt-8 text-sm text-muted-foreground">
          Menos es mejor. Suma de tiempos de nuestra batería con documentos de internet, en un Linux de 4 núcleos. No son
          las cifras oficiales de la arena.
        </p>
      </div>
    </section>
  )
}
