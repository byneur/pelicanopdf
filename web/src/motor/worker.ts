/// <reference lib="webworker" />
import { wasi } from "./wasi"

interface Motor {
  memory: WebAssembly.Memory
  _initialize(): void
  reservar(n: number): number
  abrir(p: number, n: number): number
  dibujar(pagina: number, lado: number): number
  pixeles(): number
  ancho(): number
  alto(): number
}

export type Pedido =
  | { tipo: "abrir"; motor: string; datos: ArrayBuffer }
  | { tipo: "dibujar"; pagina: number; lado: number }

export type Respuesta =
  | { tipo: "abierto"; paginas: number; ms: number }
  | { tipo: "pagina"; pagina: number; lado: number; ancho: number; alto: number; rgba: ArrayBuffer; ms: number }
  | { tipo: "error"; que: "motor" | "abrir" | "dibujar" }

let motor: Motor | undefined
const responder = (r: Respuesta, pasar: Transferable[] = []) => self.postMessage(r, { transfer: pasar })

async function arrancar(url: string) {
  const { instance } = await WebAssembly.instantiateStreaming(fetch(url), {
    wasi_snapshot_preview1: wasi(() => motor!.memory),
  })
  motor = instance.exports as unknown as Motor
  motor._initialize()
}

async function abrir(url: string, datos: ArrayBuffer) {
  try {
    await arrancar(url)
  } catch {
    return responder({ tipo: "error", que: "motor" })
  }
  const m = motor!
  const t = performance.now()
  const p = m.reservar(datos.byteLength)
  new Uint8Array(m.memory.buffer, p, datos.byteLength).set(new Uint8Array(datos))
  const paginas = m.abrir(p, datos.byteLength)
  if (paginas < 1) return responder({ tipo: "error", que: "abrir" })
  responder({ tipo: "abierto", paginas, ms: performance.now() - t })
}

function dibujar(pagina: number, lado: number) {
  const m = motor!
  const t = performance.now()
  if (!m.dibujar(pagina, lado)) return responder({ tipo: "error", que: "dibujar" })
  const ms = performance.now() - t
  const [ancho, alto] = [m.ancho(), m.alto()]
  const rgba = m.memory.buffer.slice(m.pixeles(), m.pixeles() + ancho * alto * 4) as ArrayBuffer
  responder({ tipo: "pagina", pagina, lado, ancho, alto, rgba, ms }, [rgba])
}

self.onmessage = async ({ data }: MessageEvent<Pedido>) => {
  try {
    if (data.tipo === "abrir") await abrir(data.motor, data.datos)
    else dibujar(data.pagina, data.lado)
  } catch {
    // El motor ha abortado: quien pide cierra este hilo y abre otro.
    responder({ tipo: "error", que: data.tipo })
  }
}
