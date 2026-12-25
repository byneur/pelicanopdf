import { useState } from "react"
import { Check, Copy } from "lucide-react"
import { Button } from "@/components/ui/button"
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs"

const ORDENES = [
  { id: "ver", nombre: "Leer", orden: "pelicanopdf ver documento.pdf", que: "Abre el visor en una pestaña del navegador." },
  { id: "dibujar", nombre: "Dibujar", orden: "pelicanopdf dibujar documento.pdf -o p.png -p 2 --ppp 200", que: "Guarda la página 2 como PNG, a 200 puntos por pulgada." },
  { id: "texto", nombre: "Sacar texto", orden: "pelicanopdf texto documento.pdf -p 1-3,7", que: "Escribe el texto de las páginas que pidas." },
  { id: "info", nombre: "Mirar", orden: "pelicanopdf info documento.pdf", que: "Páginas, tamaño, versión, cifrado y metadatos." },
]
const COMPILAR = `git clone https://github.com/byneur/pelicanopdf
cd pelicanopdf
cargo build --release`

function Orden({ children }: { children: string }) {
  const [copiado, setCopiado] = useState(false)
  return (
    <div className="flex items-start gap-3 border-2 border-white p-4 sm:p-5">
      <pre className="min-w-0 flex-1 overflow-x-auto py-1.5 font-mono text-[15px] leading-relaxed">{children}</pre>
      <Button
        variant="ghost"
        size="icon-lg"
        aria-label={copiado ? "Copiado" : "Copiar"}
        onClick={async () => {
          await navigator.clipboard.writeText(children)
          setCopiado(true)
          setTimeout(() => setCopiado(false), 1500)
        }}
      >
        {copiado ? <Check className="size-5" /> : <Copy className="size-5" />}
      </Button>
    </div>
  )
}

export function Usarlo() {
  return (
    <section id="usarlo" className="dark margen grid gap-x-16 gap-y-14 bg-black py-20 text-white lg:grid-cols-2 lg:py-28">
      <div className="min-w-0">
        <h2 className="cartel text-6xl sm:text-7xl lg:text-8xl">Llévatelo a casa</h2>
        <p className="mt-6 mb-8 max-w-[52ch]">Hace falta Rust 1.90 o posterior, y nada más: no tiene dependencias.</p>
        <Orden>{COMPILAR}</Orden>
      </div>
      <Tabs defaultValue="ver" className="min-w-0 gap-6 self-end">
        <TabsList variant="line" className="!h-auto flex-wrap justify-start gap-x-6 p-0">
          {ORDENES.map((o) => (
            <TabsTrigger key={o.id} value={o.id} className="h-11 flex-none px-0 text-lg font-semibold after:!bottom-1">
              {o.nombre}
            </TabsTrigger>
          ))}
        </TabsList>
        {ORDENES.map((o) => (
          <TabsContent key={o.id} value={o.id} className="min-w-0">
            <Orden>{o.orden}</Orden>
            <p className="mt-4 text-muted-foreground">{o.que}</p>
          </TabsContent>
        ))}
      </Tabs>
    </section>
  )
}
