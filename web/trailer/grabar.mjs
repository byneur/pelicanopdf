// node grabar.mjs carpeta [desde hasta | s1,s2,...]   (con `npx vite` sirviendo en el puerto 5199)
import { mkdirSync, writeFileSync } from "node:fs"
import { createRequire } from "node:module"
const { chromium } = createRequire(import.meta.url)("playwright")

const [dir, a, b] = process.argv.slice(2)
const FPS = 30, HILOS = Number(process.env.HILOS ?? 4)
mkdirSync(dir, { recursive: true })
const sueltos = a?.includes(",") && a.split(",").map(Number)
const cuadros = sueltos
  ? sueltos.map((s) => Math.round(s * FPS))
  : Array.from({ length: Math.round((Number(b ?? 50) - Number(a ?? 0)) * FPS) }, (_, i) => i + Math.round(Number(a ?? 0) * FPS))
const navegador = await chromium.launch()
await Promise.all(
  Array.from({ length: HILOS }, async (_, h) => {
    const p = await navegador.newPage({ viewport: { width: 1920, height: 1080 } })
    p.on("pageerror", (e) => console.error(String(e)))
    await p.goto("http://localhost:5199/trailer/guion.html")
    await p.waitForFunction("window.listo")
    for (let i = h; i < cuadros.length; i += HILOS) {
      const f = cuadros[i]
      const d = await p.evaluate((t) => window.fotograma(t), f / FPS)
      writeFileSync(`${dir}/${String(f).padStart(5, "0")}.jpg`, Buffer.from(d, "base64"))
    }
  }),
)
await navegador.close()
