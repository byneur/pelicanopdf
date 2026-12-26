import { useEffect, useState } from "react"
import { ChevronLeft, ChevronRight, X, ZoomIn, ZoomOut } from "lucide-react"
import { Button } from "@/components/ui/button"
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog"
import type { useLector } from "@/hooks/use-lector"

const ZOOMS = [1, 1.5, 2.25, 3.5]
/** Más píxeles de lado que estos no caben en un lienzo de cualquier teléfono. */
const TOPE = 4000

const tiempo = (ms: number) =>
  ms < 1000 ? `${Math.max(1, Math.round(ms))} ms` : `${(ms / 1000).toLocaleString("es", { maximumFractionDigits: 1 })} s`

export function Visor({ lector, visible }: { lector: ReturnType<typeof useLector>; visible: boolean }) {
  const { estado, dibujo, dibujando, dibujar, cerrar } = lector
  const [pagina, setPagina] = useState(0)
  const [zoom, setZoom] = useState(0)
  const [hueco, setHueco] = useState<HTMLDivElement | null>(null)
  const [caja, setCaja] = useState<{ w: number; h: number }>()
  // Con el siguiente PDF el lienzo puede ser otro, y llegar después que el dibujo.
  const [lienzo, setLienzo] = useState<HTMLCanvasElement | null>(null)
  const paginas = estado.fase === "abierto" ? estado.paginas : 0

  useEffect(() => {
    if (estado.fase === "abriendo") {
      setPagina(0)
      setZoom(0)
    }
  }, [estado.fase])

  useEffect(() => {
    if (!hueco) return
    const mirar = new ResizeObserver(() => setCaja({ w: hueco.clientWidth, h: hueco.clientHeight }))
    mirar.observe(hueco)
    return () => mirar.disconnect()
  }, [hueco])

  // Lo que mide la página en pantalla: cabe entera, y a partir de ahí se amplía.
  const forma = dibujo ? dibujo.imagen.width / dibujo.imagen.height : 1 / Math.SQRT2
  const alto = caja ? Math.min(caja.h - 32, (caja.w - 32) / forma) * ZOOMS[zoom] : 0
  const ladoVisto = Math.max(alto, alto * forma)
  const lado = Math.min(TOPE, Math.round(ladoVisto * Math.min(2, window.devicePixelRatio || 1)))

  useEffect(() => {
    if (!paginas || lado < 50) return
    const espera = setTimeout(() => dibujar(pagina, lado), 60)
    return () => clearTimeout(espera)
  }, [paginas, pagina, lado, dibujar])

  useEffect(() => {
    if (!lienzo || !dibujo) return
    lienzo.width = dibujo.imagen.width
    lienzo.height = dibujo.imagen.height
    lienzo.getContext("2d")!.putImageData(dibujo.imagen, 0, 0)
  }, [dibujo, lienzo])

  const ir = (n: number) => setPagina(Math.min(paginas - 1, Math.max(0, n)))
  const nombre = estado.fase === "reposo" ? "" : estado.nombre

  return (
    <Dialog open={visible && estado.fase !== "reposo"} onOpenChange={(si) => !si && cerrar()}>
      <DialogContent
        showCloseButton={false}
        className="dark flex h-dvh w-screen max-w-none flex-col gap-0 border-0 bg-black p-0 text-white sm:max-w-none"
        onKeyDown={(e) => {
          if (e.key === "ArrowRight" || e.key === "PageDown") ir(pagina + 1)
          if (e.key === "ArrowLeft" || e.key === "PageUp") ir(pagina - 1)
        }}
      >
        <header className="flex items-center gap-1 px-3 py-2 sm:gap-2">
          <div className="mr-auto min-w-0 leading-tight">
            <DialogTitle className="truncate text-base font-semibold">{nombre}</DialogTitle>
            <DialogDescription className="truncate" aria-live="polite">
              {estado.fase === "abriendo" && "Cargando el motor…"}
              {estado.fase === "abierto" &&
                (dibujando || !dibujo ? "Dibujando…" : `Página dibujada en ${tiempo(dibujo.ms)}, en tu navegador`)}
              {estado.fase === "error" && "No ha podido ser"}
            </DialogDescription>
          </div>
          {paginas > 0 && (
            <>
              <Button variant="ghost" size="icon-lg" aria-label="Página anterior" disabled={pagina === 0} onClick={() => ir(pagina - 1)}>
                <ChevronLeft className="size-5" />
              </Button>
              <span className="text-sm whitespace-nowrap tabular-nums">
                {pagina + 1} / {paginas}
              </span>
              <Button variant="ghost" size="icon-lg" aria-label="Página siguiente" disabled={pagina === paginas - 1} onClick={() => ir(pagina + 1)}>
                <ChevronRight className="size-5" />
              </Button>
              <Button variant="ghost" size="icon-lg" aria-label="Reducir" className="max-sm:hidden" disabled={zoom === 0} onClick={() => setZoom(zoom - 1)}>
                <ZoomOut className="size-5" />
              </Button>
              <Button variant="ghost" size="icon-lg" aria-label="Ampliar" disabled={zoom === ZOOMS.length - 1} onClick={() => setZoom(zoom + 1)}>
                <ZoomIn className="size-5" />
              </Button>
            </>
          )}
          <DialogClose asChild>
            <Button variant="ghost" size="icon-lg" aria-label="Cerrar">
              <X className="size-5" />
            </Button>
          </DialogClose>
        </header>
        <div ref={setHueco} className="grid min-h-0 flex-1 overflow-auto bg-[#242424] p-4">
          {estado.fase === "error" ? (
            <p className="m-auto max-w-md text-center text-xl text-balance">{estado.texto}</p>
          ) : (
            <canvas
              ref={setLienzo}
              className="m-auto max-w-none bg-white transition-opacity"
              style={{ height: alto, width: alto * forma, opacity: !dibujo ? 0 : dibujando && dibujo.pagina !== pagina ? 0.35 : 1 }}
            />
          )}
        </div>
      </DialogContent>
    </Dialog>
  )
}
