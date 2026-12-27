/** Lo poco de WASI que pide el motor: reloj, azar y un disco en el que no hay nada. */
export function wasi(memoria: () => WebAssembly.Memory) {
  const MAL_DESCRIPTOR = 8
  const vista = () => new DataView(memoria().buffer)
  const nada = () => MAL_DESCRIPTOR
  const vacio = (cuantos: number, bytes: number) => {
    vista().setUint32(cuantos, 0, true)
    vista().setUint32(bytes, 0, true)
    return 0
  }
  return {
    clock_time_get(_reloj: number, _precision: bigint, donde: number) {
      vista().setBigUint64(donde, BigInt(Math.round((performance.timeOrigin + performance.now()) * 1e6)), true)
      return 0
    },
    random_get(donde: number, n: number) {
      crypto.getRandomValues(new Uint8Array(memoria().buffer, donde, n))
      return 0
    },
    environ_sizes_get: vacio,
    environ_get: () => 0,
    fd_write(_fd: number, trozos: number, n: number, escrito: number) {
      let total = 0
      for (let i = 0; i < n; i++) total += vista().getUint32(trozos + 8 * i + 4, true)
      vista().setUint32(escrito, total, true)
      return 0
    },
    proc_exit(codigo: number) {
      throw new Error(`El motor ha salido con ${codigo}`)
    },
    // Un solo hilo: no hay a quién ceder el turno.
    sched_yield: () => 0,
    poll_oneoff: nada,
    fd_close: nada,
    fd_fdstat_get: nada,
    fd_filestat_get: nada,
    fd_prestat_get: nada,
    fd_prestat_dir_name: nada,
    fd_read: nada,
    fd_readdir: nada,
    fd_seek: nada,
    path_filestat_get: nada,
    path_open: nada,
  }
}
