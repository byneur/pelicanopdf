import { useCallback, useEffect, useRef, useState } from "react"
import type { Pedido, Respuesta } from "@/motor/worker"

export interface Dibujo {
  pagina: number
  imagen: ImageData
  ms: number
}

export type Estado =
  | { fase: "reposo" }
  | { fase: "abriendo"; nombre: string }
  | { fase: "abierto"; nombre: string; paginas: number }
  | { fase: "error"; nombre: string; texto: string }

const ERRORES = {
  motor: "No se ha podido cargar el motor. Recarga la página y prueba otra vez.",
  abrir: "Este no baja: no parece un PDF, o está cifrado con contraseña.",
  dibujar: "Esta página se le ha atragantado. Quizá no cabe en la memoria del navegador.",
}
const MOTOR = new URL("pelicano.wasm", document.baseURI).href

/** El motor, en su propio hilo: uno nuevo por documento, así ninguno deja nada al siguiente. */
export function useLector() {
  const hilo = useRef<Worker>(undefined)
  const [estado, setEstado] = useState<Estado>({ fase: "reposo" })
  const [dibujo, setDibujo] = useState<Dibujo>()
  const [dibujando, setDibujando] = useState(false)

  const cerrar = useCallback(() => {
    hilo.current?.terminate()
    hilo.current = undefined
    setEstado({ fase: "reposo" })
    setDibujo(undefined)
    setDibujando(false)
  }, [])

  const abrir = useCallback(
    async (nombre: string, traer: () => Promise<ArrayBuffer>) => {
      cerrar()
      setEstado({ fase: "abriendo", nombre })
      const w = new Worker(new URL("../motor/worker.ts", import.meta.url), { type: "module" })
      hilo.current = w
      const fallo = (que: keyof typeof ERRORES) => {
        if (hilo.current !== w) return
        w.terminate()
        setDibujando(false)
        setEstado({ fase: "error", nombre, texto: ERRORES[que] })
      }
      w.onerror = () => fallo("motor")
      w.onmessage = ({ data }: MessageEvent<Respuesta>) => {
        if (hilo.current !== w) return
        if (data.tipo === "error") return fallo(data.que)
        if (data.tipo === "abierto") return setEstado({ fase: "abierto", nombre, paginas: data.paginas })
        setDibujando(false)
        setDibujo({
          pagina: data.pagina,
          imagen: new ImageData(new Uint8ClampedArray(data.rgba), data.ancho, data.alto),
          ms: data.ms,
        })
      }
      try {
        const datos = await traer()
        if (hilo.current === w) w.postMessage({ tipo: "abrir", motor: MOTOR, datos } satisfies Pedido, [datos])
      } catch {
        fallo("abrir")
      }
    },
    [cerrar],
  )

  const dibujar = useCallback((pagina: number, lado: number) => {
    setDibujando(true)
    hilo.current?.postMessage({ tipo: "dibujar", pagina, lado } satisfies Pedido)
  }, [])

  useEffect(() => () => hilo.current?.terminate(), [])

  return { estado, dibujo, dibujando, abrir, dibujar, cerrar }
}
