import { useCallback, useEffect, useRef, useState } from "react"
import { Monstruos } from "@/components/monstruos"
import { Pelicano } from "@/components/pelicano"
import { Procedencia } from "@/components/procedencia"
import { Trailer } from "@/components/trailer"
import { Button } from "@/components/ui/button"
import { Usarlo } from "@/components/usarlo"
import { Visor } from "@/components/visor"
import { useLector } from "@/hooks/use-lector"

const GITHUB = "https://github.com/byneur/pelicanopdf"
const EJEMPLOS = ["guiones", "firmamento", "fractal"]
/** Lo que tarda el bulto en bajar por el cuello (`tragar`, en index.css). */
const TRAGO = 1100

export default function App() {
  const lector = useLector()
  const [atento, setAtento] = useState(false)
  const [tragando, setTragando] = useState(false)
  const elegir = useRef<HTMLInputElement>(null)
  const cartel = useRef<HTMLDivElement>(null)
  const { abrir } = lector

  const tragar = useCallback(
    (nombre: string, traer: () => Promise<ArrayBuffer>) => {
      setAtento(false)
      setTragando(true)
      // En un móvil bajito el pelícano queda por debajo: que se le vea tragar.
      cartel.current?.scrollIntoView({ block: innerWidth < 1024 ? "end" : "start" })
      const quieto = matchMedia("(prefers-reduced-motion: reduce)").matches
      setTimeout(() => setTragando(false), quieto ? 0 : TRAGO)
      abrir(nombre, traer)
    },
    [abrir],
  )
  const tragarFichero = useCallback((f?: File) => f && tragar(f.name, () => f.arrayBuffer()), [tragar])

  // Vale soltarlo en cualquier sitio de la página.
  useEffect(() => {
    const encima = (e: DragEvent) => {
      if (!e.dataTransfer?.types.includes("Files")) return
      e.preventDefault()
      setAtento(true)
    }
    const fuera = (e: DragEvent) => !e.relatedTarget && setAtento(false)
    const soltar = (e: DragEvent) => {
      e.preventDefault()
      setAtento(false)
      tragarFichero(e.dataTransfer?.files[0])
    }
    window.addEventListener("dragover", encima)
    window.addEventListener("dragleave", fuera)
    window.addEventListener("drop", soltar)
    return () => {
      window.removeEventListener("dragover", encima)
      window.removeEventListener("dragleave", fuera)
      window.removeEventListener("drop", soltar)
    }
  }, [tragarFichero])

  return (
    <>
      <div ref={cartel} className={`dark relative flex min-h-svh flex-col overflow-hidden bg-black text-white ${atento ? "atento" : ""} ${tragando ? "tragando" : ""}`}>
        <header className="margen relative z-10 flex flex-wrap items-center gap-x-7 gap-y-1 py-5">
          <span className="mr-auto text-xl font-bold">PelicanoPDF</span>
          <nav className="flex gap-6 text-[15px]">
            <a className="hover:underline max-sm:hidden" href="#monstruos">Monstruos</a>
            <a className="hover:underline max-sm:hidden" href="#procedencia">Procedencia</a>
            <a className="hover:underline" href="#usarlo">Usarlo</a>
            <a className="hover:underline" href={GITHUB}>GitHub</a>
          </nav>
        </header>
        <main className="margen relative z-10 flex flex-1 flex-col pt-4 pb-10 lg:ml-[50%] lg:justify-center lg:pt-0 lg:pl-0">
          <h1 className="cartel text-[clamp(4.5rem,21vw,8rem)] lg:text-[clamp(5rem,min(10.5vw,21vh),12rem)]">
            Se traga lo que le eches
          </h1>
          <p className="mt-6 max-w-[42ch] text-lg">
            Un lector de PDF en Rust, sin dependencias. Échale uno tuyo: se abre aquí mismo, en tu navegador, y no se
            sube a ningún sitio.
          </p>
          <div className="mt-7 flex flex-wrap items-center gap-x-4 gap-y-4">
            <Button size="lg" className="h-14 px-8 text-lg font-bold" onClick={() => elegir.current?.click()}>
              {atento ? "Suéltalo" : "Échale un PDF"}
            </Button>
            <Trailer />
            <input
              ref={elegir}
              type="file"
              accept="application/pdf,.pdf"
              className="sr-only"
              tabIndex={-1}
              aria-label="Elegir un PDF"
              onChange={(e) => {
                tragarFichero(e.target.files?.[0])
                e.target.value = ""
              }}
            />
            <p className="w-full text-[15px] text-muted-foreground">
              O prueba con{" "}
              {EJEMPLOS.map((id, i) => (
                <span key={id}>
                  <button
                    type="button"
                    className="cursor-pointer py-2 text-white underline underline-offset-4 hover:no-underline"
                    onClick={() =>
                      tragar(`${id}.pdf`, async () => {
                        const r = await fetch(`./pdfs/${id}.pdf`)
                        if (!r.ok) throw new Error(r.statusText)
                        return r.arrayBuffer()
                      })
                    }
                  >
                    {id}
                  </button>
                  {i < EJEMPLOS.length - 2 ? ", " : i < EJEMPLOS.length - 1 ? " o " : ""}
                </span>
              ))}
            </p>
          </div>
        </main>
        <Pelicano className="max-lg:mt-auto max-lg:-mb-[14vw] max-lg:-ml-[6vw] max-lg:w-[96vw] lg:absolute lg:-bottom-[6vh] lg:-left-[2vw] lg:max-h-[88vh] lg:w-[50vw]" />
      </div>
      <Monstruos />
      <Usarlo />
      <Procedencia />
      <footer className="dark margen flex flex-wrap gap-x-8 gap-y-2 bg-black py-10 text-[15px] text-white">
        <p className="mr-auto">
          Deriva de <a className="underline underline-offset-4" href="https://github.com/felipe9962/h1st0ry-pdf">H1st0ry PDF</a>, de
          felipe9962. MIT o Apache-2.0, a elegir.
        </p>
        <a className="hover:underline" href="./licencias.txt">Licencias</a>
        <a className="hover:underline" href={GITHUB}>Código</a>
        <a className="hover:underline" href="https://pdf-arena.com/">pdf-arena</a>
      </footer>
      <Visor lector={lector} visible={!tragando} />
    </>
  )
}
