// Cambiado en PelicanoPDF por byneur; el original es de H1st0ry PDF 0.1.8, de felipe9962.
//! Operating-system glue: read-only file mapping and a persistent worker pool.

use std::alloc::{GlobalAlloc, Layout, System};
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Instant;

// ---------------------------------------------------------------------------------------------
// Memory
// ---------------------------------------------------------------------------------------------

/// The allocator of the system, counting the bytes of the large blocks that are alive. A program
/// that wants a page to keep within bounds whatever its file asks for names this as its global
/// allocator; in one that does not, [`large`] says that nothing is alive and nothing is held back.
pub struct Counted;

/// Blocks from this size on are counted: few enough that counting them costs nothing, and all
/// that matters when memory runs short.
const LARGE: usize = 64 << 10;

static ALIVE: AtomicUsize = AtomicUsize::new(0);
static MOST_ALIVE: AtomicUsize = AtomicUsize::new(0);

#[inline]
fn taken(bytes: usize) {
    if bytes >= LARGE {
        let now = ALIVE.fetch_add(bytes, Ordering::Relaxed).wrapping_add(bytes);
        MOST_ALIVE.fetch_max(now, Ordering::Relaxed);
    }
}

#[inline]
fn given_back(bytes: usize) {
    if bytes >= LARGE {
        ALIVE.fetch_sub(bytes, Ordering::Relaxed);
    }
}

// SAFETY: every call goes to the allocator of the system as it came; only the sizes are counted.
unsafe impl GlobalAlloc for Counted {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's contract is that of the system allocator.
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            taken(layout.size());
        }
        p
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as above.
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            taken(layout.size());
        }
        p
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: as above.
        unsafe { System.dealloc(ptr, layout) };
        given_back(layout.size());
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: as above.
        let p = unsafe { System.realloc(ptr, layout, size) };
        if !p.is_null() {
            given_back(layout.size());
            taken(size);
        }
        p
    }
}

/// Bytes of the large blocks alive now, where [`Counted`] is the allocator of the program.
#[inline]
pub fn large() -> usize {
    ALIVE.load(Ordering::Relaxed)
}

/// The most of them that were alive at once, since [`most_large_anew`] was last called if it was.
pub fn most_large() -> usize {
    MOST_ALIVE.load(Ordering::Relaxed)
}

/// Starts [`most_large`] again from what is alive now.
pub fn most_large_anew() {
    MOST_ALIVE.store(ALIVE.load(Ordering::Relaxed), Ordering::Relaxed);
}

/// The most memory that the program has had in use at once, in bytes, as the system counts it:
/// blocks of every size, and the pages of the files it has mapped that it has read. `None` where
/// the system does not tell.
pub fn most_resident() -> Option<usize> {
    #[cfg(all(unix, target_pointer_width = "64"))]
    {
        unsafe extern "C" {
            fn getrusage(who: i32, usage: *mut i64) -> i32;
        }
        // `struct rusage`: two times of sixteen bytes each, then fourteen numbers of eight, of
        // which the first is the one asked for.
        let mut usage = [0i64; 18];
        // SAFETY: `usage` is as long as the structure the call fills in, and aligned like it.
        if unsafe { getrusage(0, usage.as_mut_ptr()) } == 0 {
            let most = usize::try_from(usage[4]).unwrap_or(0);
            // In kilobytes, but for one system that says bytes.
            return Some(if cfg!(target_os = "macos") { most } else { most.saturating_mul(1024) });
        }
    }
    None
}

// ---------------------------------------------------------------------------------------------
// File data
// ---------------------------------------------------------------------------------------------

pub enum FileData {
    Mapped { ptr: *const u8, len: usize },
    Owned(Vec<u8>),
}

// SAFETY: the mapping is private and read-only; the pointer is never written through.
unsafe impl Send for FileData {}
unsafe impl Sync for FileData {}

#[cfg(unix)]
mod map {
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut u8;
        fn munmap(addr: *mut u8, len: usize) -> i32;
    }
    const PROT_READ: i32 = 1;
    const MAP_PRIVATE: i32 = 2;

    pub fn map(file: &std::fs::File, len: usize) -> Option<*const u8> {
        if len == 0 {
            return None;
        }
        // SAFETY: plain read-only private mapping of an open file; failure is reported as MAP_FAILED.
        let p = unsafe { mmap(std::ptr::null_mut(), len, PROT_READ, MAP_PRIVATE, file.as_raw_fd(), 0) };
        if p as usize == usize::MAX || p.is_null() { None } else { Some(p as *const u8) }
    }

    pub fn unmap(ptr: *const u8, len: usize) {
        // SAFETY: ptr/len come from a successful mmap and are unmapped exactly once.
        unsafe {
            munmap(ptr as *mut u8, len);
        }
    }
}

impl FileData {
    pub fn open(path: &std::path::Path) -> std::io::Result<FileData> {
        let file = std::fs::File::open(path)?;
        #[cfg(unix)]
        {
            let len = file.metadata()?.len();
            if len > 0 && len <= usize::MAX as u64 / 2 {
                if let Some(ptr) = map::map(&file, len as usize) {
                    return Ok(FileData::Mapped { ptr, len: len as usize });
                }
            }
        }
        let mut v = Vec::new();
        use std::io::Read;
        let mut f = file;
        f.read_to_end(&mut v)?;
        Ok(FileData::Owned(v))
    }

    pub fn from_vec(v: Vec<u8>) -> FileData {
        FileData::Owned(v)
    }
}

impl Deref for FileData {
    type Target = [u8];
    #[inline]
    fn deref(&self) -> &[u8] {
        match self {
            // SAFETY: the mapping stays valid for the lifetime of self.
            FileData::Mapped { ptr, len } => unsafe { std::slice::from_raw_parts(*ptr, *len) },
            FileData::Owned(v) => v,
        }
    }
}

impl Drop for FileData {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let FileData::Mapped { ptr, len } = self {
            map::unmap(*ptr, *len);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Worker pool
// ---------------------------------------------------------------------------------------------

type JobFn = dyn Fn(usize) + Sync;

struct Job {
    /// Cuántos hilos más pueden sumarse (véase [`seats`]).
    seats: usize,
    /// Lifetime-erased pointer to the caller's closure; valid while the job is installed.
    f: *const JobFn,
    next: Arc<AtomicUsize>,
    total: usize,
    panicked: Arc<AtomicBool>,
    /// What the caller's long work is to be over by, and whether some of the job's was let go for it.
    by: Option<Instant>,
    let_go: Arc<AtomicBool>,
}

// SAFETY: the closure is Sync and outlives the job (see `Pool::run`).
unsafe impl Send for Job {}

struct State {
    job: Option<Job>,
    epoch: u64,
    active: usize,
    shutdown: bool,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    idle: Condvar,
}

pub struct Pool {
    shared: Arc<Shared>,
    workers: Mutex<Vec<std::thread::JoinHandle<()>>>,
    threads: usize,
    /// De esos hilos, los que caben en los núcleos rápidos.
    fast: usize,
    /// Serialises top-level jobs.
    gate: Mutex<()>,
}

thread_local! {
    static IN_POOL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// When the long work of this thread is to be over, and whether some was let go because it was not.
    static BY: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    static LET_GO: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A time that the long work of a thread is to be over by, for as long as this lives (see [`limit`]).
pub struct Limit {
    was: (Option<Instant>, bool),
    /// Of the thread that made it alone.
    here: std::marker::PhantomData<*const ()>,
}

/// From here until what this returns is dropped, work of this thread that may take very long alone
/// stops short once `by` has come, and so does what the thread shares out through the pool: such
/// work asks [`give_up`] as it goes. With `None` it goes on to its end. One inside another holds
/// until it is dropped, and then the outer one is as it was.
pub fn limit(by: Option<Instant>) -> Limit {
    Limit { was: (BY.with(|b| b.replace(by)), LET_GO.with(|l| l.replace(false))), here: std::marker::PhantomData }
}

impl Limit {
    /// Whether work was let go under this limit: what it made is not whole.
    pub fn passed(&self) -> bool {
        LET_GO.with(|l| l.get())
    }
}

impl Drop for Limit {
    fn drop(&mut self) {
        BY.with(|b| b.set(self.was.0));
        LET_GO.with(|l| l.set(self.was.1));
    }
}

/// Whether the time that this thread's work is to be over by has come (see [`limit`]): what asks
/// leaves the rest of its work undone, and whoever set the limit is told that it was passed. Asked
/// every so much work, not at every step: it reads the clock.
pub fn give_up() -> bool {
    if LET_GO.with(|l| l.get()) {
        return true;
    }
    match BY.with(|b| b.get()) {
        Some(by) if Instant::now() >= by => {
            LET_GO.with(|l| l.set(true));
            true
        }
        _ => false,
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Pool {
    fn new(threads: usize, fast: usize) -> Pool {
        let shared = Arc::new(Shared {
            state: Mutex::new(State { job: None, epoch: 0, active: 0, shutdown: false }),
            wake: Condvar::new(),
            idle: Condvar::new(),
        });
        let mut workers = Vec::new();
        for _ in 1..threads {
            let sh = shared.clone();
            let h = std::thread::Builder::new().stack_size(8 << 20).spawn(move || {
                IN_POOL.with(|c| c.set(true));
                hurry();
                let mut seen = 0u64;
                loop {
                    let (f, next, total, panicked, by, let_go);
                    {
                        let mut st = lock(&sh.state);
                        loop {
                            if st.shutdown {
                                return;
                            }
                            if st.epoch != seen {
                                seen = st.epoch;
                                if let Some(j) = st.job.as_mut().filter(|j| j.seats > 0) {
                                    j.seats -= 1;
                                    f = j.f;
                                    next = j.next.clone();
                                    total = j.total;
                                    panicked = j.panicked.clone();
                                    by = j.by;
                                    let_go = j.let_go.clone();
                                    st.active += 1;
                                    break;
                                }
                            }
                            st = sh.wake.wait(st).unwrap_or_else(|e| e.into_inner());
                        }
                    }
                    // The caller's limit is this thread's while it works for it.
                    BY.with(|b| b.set(by));
                    LET_GO.with(|l| l.set(false));
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        // SAFETY: `active` was incremented under the lock while the job was installed, and
                        // `Pool::run` does not return before `active` drops back to zero.
                        let f = unsafe { &*f };
                        loop {
                            let i = next.fetch_add(1, Ordering::Relaxed);
                            if i >= total {
                                break;
                            }
                            f(i);
                        }
                    }));
                    if r.is_err() {
                        panicked.store(true, Ordering::Relaxed);
                        next.store(usize::MAX / 2, Ordering::Relaxed);
                    }
                    if LET_GO.with(|l| l.replace(false)) {
                        let_go.store(true, Ordering::Relaxed);
                    }
                    BY.with(|b| b.set(None));
                    let mut st = lock(&sh.state);
                    st.active -= 1;
                    if st.active == 0 {
                        sh.idle.notify_all();
                    }
                }
            });
            if let Ok(h) = h {
                workers.push(h);
            }
        }
        let threads = workers.len() + 1;
        Pool { shared, workers: Mutex::new(workers), threads, fast: fast.clamp(1, threads), gate: Mutex::new(()) }
    }

    pub fn threads(&self) -> usize {
        self.threads
    }

    /// How many threads a call to [`Pool::run`] made here would share its work among: one when this
    /// is already inside such a call, which runs the ones made within it by itself.
    pub fn width(&self) -> usize {
        if IN_POOL.with(|c| c.get()) { 1 } else { self.threads }
    }

    /// Runs `f(i)` for every `i in 0..total`, distributing indices over the pool. The calling thread
    /// takes part. Calls from inside a worker (or re-entrant calls) run inline.
    pub fn run<F: Fn(usize) + Sync>(&self, total: usize, f: F) {
        if total == 0 {
            return;
        }
        #[cfg(feature = "mac")]
        if total > 1 && !IN_POOL.with(|c| c.get()) && mac::on() {
            return mac::run(total, seats(total, self.threads, self.fast), self.fast, mac::WAKE, f);
        }
        if total == 1 || self.threads == 1 || IN_POOL.with(|c| c.get()) {
            for i in 0..total {
                f(i);
            }
            return;
        }
        let _gate = lock(&self.gate);
        let was = IN_POOL.with(|c| c.replace(true));
        let next = Arc::new(AtomicUsize::new(0));
        let panicked = Arc::new(AtomicBool::new(false));
        let let_go = Arc::new(AtomicBool::new(false));
        {
            let fref: &(dyn Fn(usize) + Sync + '_) = &f;
            // SAFETY: lifetime erasure only; the job is removed and all workers have left it before `f`
            // goes out of scope (the wait below runs even if `f` panics on this thread).
            let fptr: *const JobFn =
                unsafe { std::mem::transmute::<&(dyn Fn(usize) + Sync + '_), &'static JobFn>(fref) };
            let mut st = lock(&self.shared.state);
            st.job = Some(Job { seats: seats(total, self.threads, self.fast) - 1, f: fptr, next: next.clone(), total, panicked: panicked.clone(), by: BY.with(|b| b.get()), let_go: let_go.clone() });
            st.epoch += 1;
            drop(st);
            self.shared.wake.notify_all();
        }
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= total {
                    break;
                }
                f(i);
            }
        }));
        if r.is_err() {
            next.store(usize::MAX / 2, Ordering::Relaxed);
        }
        {
            let mut st = lock(&self.shared.state);
            st.job = None;
            while st.active != 0 {
                st = self.shared.idle.wait(st).unwrap_or_else(|e| e.into_inner());
            }
        }
        IN_POOL.with(|c| c.set(was));
        drop(_gate);
        // What the others let go was this thread's work.
        if let_go.load(Ordering::Relaxed) {
            LET_GO.with(|l| l.set(true));
        }
        if let Err(p) = r {
            std::panic::resume_unwind(p);
        }
        if panicked.load(Ordering::Relaxed) {
            panic!("worker thread panicked");
        }
    }

    /// Stops and joins the workers. The pool keeps working afterwards, inline.
    pub fn shutdown(&self) {
        {
            let mut st = lock(&self.shared.state);
            st.shutdown = true;
        }
        self.shared.wake.notify_all();
        let hs: Vec<_> = lock(&self.workers).drain(..).collect();
        for h in hs {
            let _ = h.join();
        }
    }
}

static POOL: OnceLock<Pool> = OnceLock::new();
static THREADS_OVERRIDE: AtomicUsize = AtomicUsize::new(0);

/// Sets the number of threads of the global pool. Only effective before its first use.
pub fn set_threads(n: usize) {
    THREADS_OVERRIDE.store(n, Ordering::Relaxed);
}

pub fn pool() -> &'static Pool {
    POOL.get_or_init(|| {
        let mut n = THREADS_OVERRIDE.load(Ordering::Relaxed);
        let told = n != 0;
        #[cfg(feature = "prof")]
        if let Some(v) = std::env::var("H1_THREADS").ok().and_then(|v| v.parse().ok()) {
            n = v;
        }
        if n == 0 {
            n = std::thread::available_parallelism().map(|v| v.get()).unwrap_or(1);
        }
        #[cfg(feature = "mac")]
        if mac::on() {
            // Los de un M1 Pro. Nadie espera: con el simulador trabaja un hilo solo.
            return Pool::new(10, 8);
        }
        let n = n.clamp(1, 64);
        Pool::new(n, fast_cores().filter(|_| !told).unwrap_or(n))
    })
}

/// Cuánto tardaría en una máquina con muchos núcleos lo que aquí se hace en uno. Para medir en una que
/// tiene pocos: con `H1_MAC` en el entorno cada trabajo de [`Pool::run`] se hace entero en el hilo que
/// lo encarga, cronometrando sus partes, y se apunta lo que se habría ahorrado repartiéndolas.
#[cfg(feature = "mac")]
pub mod mac {
    use super::*;
    use std::sync::atomic::AtomicU64;

    static SAVED: AtomicU64 = AtomicU64::new(0);
    static SHARED: AtomicU64 = AtomicU64::new(0);
    static RUNS: AtomicU64 = AtomicU64::new(0);

    pub fn on() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| std::env::var_os("H1_MAC").is_some())
    }

    /// Lo que tarda en despertar el primer hilo que ayuda, y cada uno de los siguientes, en ns…
    pub(super) const WAKE: (u64, u64) = (8_000, 2_000);
    /// … y en ponerse en marcha los que hay que crear.
    pub(super) const BIRTH: (u64, u64) = (25_000, 15_000);

    #[inline(never)]
    pub(super) fn run<F: FnMut(usize)>(total: usize, n: usize, fast: usize, wake: (u64, u64), mut f: F) {
        // Cuándo queda libre cada hilo. Los núcleos lentos hacen más o menos un tercio.
        let mut free: Vec<u64> = (0..n as u64).map(|k| if k == 0 { 0 } else { wake.0 + wake.1 * k }).collect();
        let (mut sum, mut end) = (0, 0);
        let was = IN_POOL.with(|c| c.replace(true));
        let before = SAVED.load(Ordering::Relaxed);
        for i in 0..total {
            let t = Instant::now();
            let at = SAVED.load(Ordering::Relaxed);
            f(i);
            // Dentro puede haberse repartido algo a su vez.
            let ns = (t.elapsed().as_nanos() as u64).saturating_sub(SAVED.load(Ordering::Relaxed) - at);
            sum += t.elapsed().as_nanos() as u64;
            let k = (0..n).min_by_key(|&k| free[k]).unwrap_or(0);
            free[k] += if k >= fast { 3 * ns } else { ns };
            end = end.max(free[k]);
        }
        IN_POOL.with(|c| c.set(was));
        SAVED.store(before + sum.saturating_sub(end), Ordering::Relaxed);
        if !was {
            SHARED.fetch_add(end, Ordering::Relaxed);
            RUNS.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Desde la última vez: los segundos ahorrados, los que llevaría lo repartido y cuántas veces.
    pub fn take() -> (f64, f64, u64) {
        let s = |a: &AtomicU64| a.swap(0, Ordering::Relaxed) as f64 / 1e9;
        (s(&SAVED), s(&SHARED), RUNS.swap(0, Ordering::Relaxed))
    }
}

/// Lets go of `x` without the caller waiting for it: giving much memory back to the system takes long,
/// and nobody needs it done to go on.
pub fn drop_aside<T: Send + 'static>(x: T) {
    // With no thread to be had it is dropped here, as it would have been.
    let _ = std::thread::Builder::new().spawn(move || drop(x));
}

/// Whether this thread is doing its part of what [`Pool::run`] hands out.
pub fn shared_out() -> bool {
    IN_POOL.with(|c| c.get())
}

/// Hace `f(estado, i)` para cada `i` de `0..total` entre `threads` hilos como mucho, cada uno con su
/// `state()`. Lo hacen los del equipo; si este ya es uno de ellos, que están a otra cosa, otros nuevos.
pub fn crew<S>(threads: usize, total: usize, state: impl Fn() -> S + Sync, f: impl Fn(&mut S, usize) + Sync) {
    let threads = threads.min(total);
    #[cfg(feature = "mac")]
    if threads > 1 && mac::on() {
        let mut s = state();
        return mac::run(total, threads, threads, if shared_out() { mac::BIRTH } else { mac::WAKE }, |i| f(&mut s, i));
    }
    let next = AtomicUsize::new(0);
    let work = || {
        let mut s = state();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= total {
                break;
            }
            f(&mut s, i);
        }
    };
    if threads < 2 {
        work();
    } else if !shared_out() && threads <= pool().threads() {
        pool().run(threads, |_| work());
    } else {
        std::thread::scope(|scope| {
            for _ in 1..threads {
                let help = || {
                    IN_POOL.with(|c| c.set(true));
                    hurry();
                    work();
                };
                // Con menos hilos de los pedidos también vale.
                if std::thread::Builder::new().spawn_scoped(scope, help).is_err() {
                    break;
                }
            }
            work();
        });
    }
}

/// How many threads to give to work whose results are taken in order. There a thread on a core slower
/// than the others holds all of them back while they wait for it, which costs more than the core gives:
/// where the system tells its fast cores from its slow ones, no more threads than fast cores.
pub fn abreast() -> usize {
    pool().fast
}

/// Partes por hilo a partir de las que un trabajo se reparte también entre los núcleos lentos.
const MANY: usize = 16;

/// Entre cuántos hilos se reparte un trabajo de `total` partes. Quien lo encarga espera a la última:
/// si son pocas, un núcleo lento que coja una hace esperar a todos más de lo que ayuda.
fn seats(total: usize, threads: usize, fast: usize) -> usize {
    if total < MANY * threads { fast } else { threads }.max(1)
}

/// Pide al sistema para este hilo el trato de lo que alguien espera delante de la pantalla.
pub fn hurry() {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn pthread_set_qos_class_self_np(class: u32, relative: i32) -> i32;
        }
        /// `QOS_CLASS_USER_INTERACTIVE`.
        const INTERACTIVE: u32 = 0x21;
        // SAFETY: solo cambia la prioridad de este hilo; si no puede, lo dice y todo sigue igual.
        unsafe { pthread_set_qos_class_self_np(INTERACTIVE, 0) };
    }
}

#[cfg(not(target_os = "macos"))]
fn fast_cores() -> Option<usize> {
    None
}

/// The cores of the fastest kind, on a machine that has more than one kind and says so.
#[cfg(target_os = "macos")]
fn fast_cores() -> Option<usize> {
    unsafe extern "C" {
        fn sysctlbyname(name: *const std::ffi::c_char, old: *mut std::ffi::c_void, old_len: *mut usize, new: *mut std::ffi::c_void, new_len: usize) -> i32;
    }
    let mut n = 0i32;
    let mut len = size_of::<i32>();
    // SAFETY: the name ends in a zero, and the value is written in the `len` bytes of `n` at most.
    let r = unsafe { sysctlbyname(c"hw.perflevel0.logicalcpu".as_ptr(), (&raw mut n).cast(), &mut len, std::ptr::null_mut(), 0) };
    (r == 0 && len == size_of::<i32>() && n > 0).then_some(n as usize)
}

/// Shuts the global pool down if it was ever started.
pub fn shutdown_pool() {
    if let Some(p) = POOL.get() {
        p.shutdown();
    }
}

/// A `Sync` cell for handing disjoint mutable chunks to pool tasks.
pub struct SharedMut<T: ?Sized>(std::cell::UnsafeCell<*mut T>);
unsafe impl<T: ?Sized + Send> Sync for SharedMut<T> {}
impl<T: ?Sized> SharedMut<T> {
    pub fn new(r: &mut T) -> Self {
        SharedMut(std::cell::UnsafeCell::new(r as *mut T))
    }
    /// # Safety
    /// Callers must touch disjoint parts of the target from different threads, and the target must
    /// outlive every use.
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn get(&self) -> &mut T {
        unsafe { &mut **self.0.get() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the system counts grows with memory that is written, whatever the size of its blocks.
    #[test]
    #[cfg(all(unix, target_pointer_width = "64"))]
    fn the_system_tells_the_memory_in_use() {
        let before = most_resident().expect("the system tells");
        assert!(before > 1 << 16 && before < 1 << 44, "{before}");
        let small: Vec<Vec<u8>> = (0..4096).map(|i| vec![i as u8 | 1; 16 << 10]).collect();
        assert!(small.iter().all(|b| b[b.len() - 1] != 0));
        // The most there has been is no less than what there is now.
        let after = most_resident().unwrap();
        assert!(after >= before && after > 48 << 20, "{before} then {after}");
    }

    /// Con menos sitios que hilos todo se hace igual, y nunca trabajan más de los que caben.
    #[test]
    fn los_trabajos_cortos_no_usan_los_nucleos_lentos() {
        assert_eq!((seats(3, 10, 8), seats(159, 10, 8), seats(160, 10, 8), seats(1, 1, 1)), (8, 8, 10, 1));
        let p = Pool::new(6, 2);
        for total in [2, 5, 40, 95, 96, 500] {
            let (now, most, sum) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
            p.run(total, |i| {
                most.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                sum.fetch_add(i + 1, Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_micros(200));
                now.fetch_sub(1, Ordering::SeqCst);
            });
            assert_eq!(sum.load(Ordering::SeqCst), total * (total + 1) / 2);
            assert!(most.load(Ordering::SeqCst) <= if total < 96 { 2 } else { 6 }, "{total}");
        }
    }

    #[test]
    fn pool_runs_everything_once() {
        let p = Pool::new(4, 4);
        for round in 0..50 {
            let n = 1 + round * 37;
            let hits: Vec<AtomicUsize> = (0..n).map(|_| AtomicUsize::new(0)).collect();
            p.run(n, |i| {
                hits[i].fetch_add(1, Ordering::Relaxed);
            });
            assert!(hits.iter().all(|h| h.load(Ordering::Relaxed) == 1));
        }
        // Nested use runs inline.
        let total = AtomicUsize::new(0);
        p.run(8, |_| {
            p.run(8, |_| {
                total.fetch_add(1, Ordering::Relaxed);
            });
        });
        assert_eq!(total.load(Ordering::Relaxed), 64);
        p.shutdown();
        let total = AtomicUsize::new(0);
        p.run(8, |_| {
            total.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(total.load(Ordering::Relaxed), 8);
    }

    #[test]
    fn work_gives_up_when_its_time_is_out_and_only_then() {
        let p = Pool::new(4, 4);
        let long = std::time::Duration::from_secs(3600);
        let asked = |n: usize| {
            let yes = AtomicUsize::new(0);
            p.run(n, |_| {
                yes.fetch_add(give_up() as usize, Ordering::Relaxed);
            });
            yes.into_inner()
        };
        // No limit, or one that is far away: nobody gives up, here or in the pool.
        assert!(!give_up());
        assert_eq!(asked(64), 0);
        {
            let far = limit(Some(Instant::now() + long));
            assert!(!give_up());
            assert_eq!(asked(64), 0);
            assert!(!far.passed());
            {
                // One that is over, inside it: everybody does, and it is the one that knows.
                let over = limit(Some(Instant::now()));
                assert_eq!(asked(64), 64);
                assert!(over.passed());
                assert!(give_up());
            }
            assert!(!far.passed());
            assert!(!give_up());
            {
                // Only the pool asked.
                let over = limit(Some(Instant::now()));
                assert!(!over.passed());
                assert_eq!(asked(64), 64);
                assert!(over.passed());
            }
            {
                // None inside one: the work goes on to its end.
                let none = limit(None);
                assert_eq!(asked(64), 0);
                assert!(!give_up() && !none.passed());
            }
        }
        // The threads of the pool are left with none.
        assert_eq!(asked(64), 0);
        {
            let over = limit(Some(Instant::now()));
            assert!(give_up() && over.passed());
        }
        assert!(!give_up());
        // And where the pool runs the work on the thread that asked for it.
        p.shutdown();
        let over = limit(Some(Instant::now()));
        assert_eq!(asked(8), 8);
        assert!(over.passed());
    }

    #[test]
    fn pool_propagates_panics() {
        let p = Pool::new(3, 3);
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            p.run(100, |i| {
                if i == 57 {
                    panic!("boom");
                }
            });
        }));
        assert!(r.is_err());
        let total = AtomicUsize::new(0);
        p.run(10, |_| {
            total.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(total.load(Ordering::Relaxed), 10);
        p.shutdown();
    }
}
