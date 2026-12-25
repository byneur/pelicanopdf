// El clip vertical: la web de verdad, fotograma a fotograma. node clip.mjs carpeta   (con `vite preview` en el 4173)
import { mkdirSync, writeFileSync } from "node:fs"
import { createRequire } from "node:module"
const { chromium } = createRequire(import.meta.url)("playwright")

const dir = process.argv[2], FPS = 60, DT = 1000 / FPS
mkdirSync(dir, { recursive: true })
const b = await chromium.launch()
const p = await b.newPage({ viewport: { width: 450, height: 800 }, deviceScaleFactor: 2.4, hasTouch: true })
p.on("pageerror", (e) => console.error(String(e)))
await p.clock.install()
await p.addInitScript(() => {
  // El dibujo llega al vídeo cuando llegaría de verdad: el motor corre a su ritmo, y el reloj de la página al nuestro.
  const W = window.Worker
  window.Worker = class extends W {
    set onmessage(f) { super.onmessage = (e) => (e.data.tipo === "pagina" ? setTimeout(() => f(e), e.data.ms) : f(e)) }
  }
  Element.prototype.scrollIntoView = () => { window.baja = [scrollY, document.querySelector("#root > div").offsetHeight - innerHeight, 0] }
  const vistas = new Map()
  window.avanza = (dt) => {
    for (const a of document.getAnimations()) {
      const t = vistas.has(a) ? vistas.get(a) + dt : 0
      vistas.set(a, t)
      if (t >= a.effect.getComputedTiming().endTime) a.finish()
      else { a.pause(); a.currentTime = t }
    }
    if (window.baja) {
      const [de, a] = window.baja, u = Math.min(1, (window.baja[2] += dt / 350))
      scrollTo({ top: de + (a - de) * u * u * (3 - 2 * u), behavior: "instant" })
      if (u === 1) window.baja = undefined
    }
    if (window.dedo) {
      const d = window.dedo, u = Math.min(1, (d.t += dt / 380))
      d.el.style.transform = `translate(-50%,-50%) scale(${0.55 + 0.75 * u})`
      d.el.style.opacity = 0.85 * (1 - u)
    }
  }
  window.toca = (x, y) => {
    window.dedo?.el.remove()
    const el = document.createElement("div")
    el.style.cssText = `position:fixed;left:${x}px;top:${y}px;width:64px;height:64px;border-radius:50%;background:#9a9a9a;z-index:9999;pointer-events:none;mix-blend-mode:difference`
    document.body.append(el)
    window.dedo = { el, t: 0 }
  }
})
await p.goto("http://localhost:4173/")
await p.evaluate(() => document.fonts.ready)
await p.clock.pauseAt(Date.now() + 5000)

let n = 0
const marcas = {}
async function rueda(seg) {
  for (let i = Math.round(seg * FPS); i > 0; i--) {
    await p.clock.runFor(DT)
    await p.evaluate((dt) => window.avanza(dt), DT)
    writeFileSync(`${dir}/${String(n++).padStart(4, "0")}.jpg`, await p.screenshot({ type: "jpeg", quality: 95 }))
  }
}
async function toca(nombre, loc) {
  marcas[nombre] = n / FPS
  const c = await loc.boundingBox()
  await p.evaluate(([x, y]) => window.toca(x, y), [c.x + c.width / 2, c.y + c.height / 2])
  await rueda(0.1)
  await loc.click({ force: true })
}
const ampliar = p.getByRole("button", { name: "Ampliar" })
await rueda(1.1)
await toca("trago", p.getByRole("button", { name: "guiones", exact: true }))
await rueda(1.15)
marcas.abre = n / FPS
await rueda(2.1)
await toca("zoom1", ampliar)
await rueda(0.9)
await toca("zoom2", ampliar)
await rueda(1.5)
marcas.fin = n / FPS
console.log(JSON.stringify(marcas), await p.locator("[data-slot=dialog-description]").innerText())
await b.close()
