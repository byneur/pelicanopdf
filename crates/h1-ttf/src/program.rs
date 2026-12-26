//! The programs of a font: the instructions that place the points of its glyphs, from the
//! "Instruction set" and "Graphics state" chapters of the OpenType specification. What the
//! specification leaves open goes as in FreeType: the angle under which ISECT takes two lines for
//! parallel, the least projection of the freedom vector (`0x400`), and which families need this.
//!
//! Most outlines are drawn as they are stored, and their programs only fit them to coarse grids.
//! There are a few fonts, though, whose glyphs are stored as loose strokes that the program brings
//! together: without running it, they come out broken. It is run here at one pixel for each unit of
//! the font, so fitting to the grid does not change the shapes.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::reader::{read_i16, read_u16};

/// Instructions that the programs of a glyph may take, with those of all its components; moving many
/// points at once counts as many.
pub(crate) const MAX_STEPS: usize = 2_000_000;
/// Instructions that a font may waste in glyphs that fail before its programs are given up.
const MAX_WASTE: usize = 10 * MAX_STEPS;
const MAX_STACK: usize = 1 << 16;
const MAX_CALLS: usize = 64;
/// One, in the 2.14 numbers of unit vectors, and in the 26.6 numbers of distances.
const UNIT: i32 = 0x4000;
const PIXEL: i32 = 64;

const TOUCH_X: u8 = 1;
const TOUCH_Y: u8 = 2;

type Vector = [i32; 2];

/// The program ran out of bounds or of time.
#[derive(Debug)]
pub(crate) struct Failed;

type Run<T = ()> = Result<T, Failed>;

#[derive(Clone, Copy, PartialEq)]
enum Code {
    Font,
    Prep,
    Glyph,
}

/// Where the body of a function or of a new instruction is.
#[derive(Clone, Copy)]
struct Body {
    code: Code,
    at: usize,
}

#[derive(Clone, Copy)]
enum Round {
    Off,
    Grid,
    HalfGrid,
    DoubleGrid,
    Down,
    Up,
    Super { period: i32, phase: i32, threshold: i32 },
}

impl Round {
    fn apply(self, v: i32) -> i32 {
        let x = v.unsigned_abs().min(1 << 30) as i32;
        let r = match self {
            Round::Off => return v,
            Round::Grid => (x + 32) & -64,
            Round::HalfGrid => (x & -64) + 32,
            Round::DoubleGrid => (x + 16) & -32,
            Round::Down => x & -64,
            Round::Up => (x + 63) & -64,
            Round::Super { period, phase, threshold } => {
                let r = (x - phase + threshold).div_euclid(period) * period + phase;
                if r < 0 { phase } else { r }
            }
        };
        if v < 0 { -r } else { r }
    }

    /// From the operand of SROUND, or of S45ROUND if the grid is that of the diagonal.
    fn of(n: i32, grid: i32) -> Round {
        let period = match n & 0xC0 {
            0 => grid / 2,
            0x40 => grid,
            0x80 => grid * 2,
            _ => grid,
        };
        let phase = period * ((n >> 4) & 3) / 4;
        let threshold = if n & 15 == 0 { period - 1 } else { ((n & 15) - 4) * period / 8 };
        Round::Super { period: (period >> 8).max(1), phase: phase >> 8, threshold: threshold >> 8 }
    }
}

#[derive(Clone)]
struct State {
    /// Freedom, projection and dual projection vectors.
    fv: Vector,
    pv: Vector,
    dual: Vector,
    rp: [usize; 3],
    /// Zone each pointer points to: 0 is the twilight zone, 1 the glyph.
    zp: [usize; 3],
    looped: usize,
    round: Round,
    min_distance: i32,
    cut_in: i32,
    single_width: i32,
    single_cut_in: i32,
    auto_flip: bool,
    delta_base: i32,
    delta_shift: i32,
    /// Set by INSTCTRL: glyphs are not to be fitted, or are to start from the default state.
    control: u8,
}

impl Default for State {
    fn default() -> State {
        State {
            fv: [UNIT, 0],
            pv: [UNIT, 0],
            dual: [UNIT, 0],
            rp: [0; 3],
            zp: [1; 3],
            looped: 1,
            round: Round::Grid,
            min_distance: PIXEL,
            cut_in: 68,
            single_width: 0,
            single_cut_in: 0,
            auto_flip: true,
            delta_base: 9,
            delta_shift: 3,
            control: 0,
        }
    }
}

/// The points of a glyph, or those that programs place out of it.
#[derive(Clone, Default)]
pub(crate) struct Zone {
    pub org: Vec<Vector>,
    pub cur: Vec<Vector>,
    pub on: Vec<bool>,
    pub ends: Vec<usize>,
    touched: Vec<u8>,
}

impl Zone {
    pub fn new(org: Vec<Vector>, on: Vec<bool>, ends: Vec<usize>) -> Zone {
        Zone { cur: org.clone(), touched: vec![0; org.len()], org, on, ends }
    }
}

/// What the font and preparation programs of a font leave ready for those of its glyphs.
pub struct Fitter {
    font: Vec<u8>,
    prep: Vec<u8>,
    functions: Vec<Option<Body>>,
    instructions: Vec<(u8, Body)>,
    cvt: Vec<i32>,
    storage: Vec<i32>,
    twilight: Zone,
    state: State,
    /// Pixels per em, one for each unit.
    ppem: i32,
    wasted: AtomicUsize,
}

impl Fitter {
    pub(crate) fn new(font: &[u8], prep: &[u8], cvt: &[u8], maxp: &[u8], units_per_em: u16) -> Option<Fitter> {
        let most = |at: usize| usize::from(read_u16(maxp, at).unwrap_or(0));
        let twilight = Zone::new(vec![[0; 2]; most(16) + 4], vec![true; most(16) + 4], Vec::new());
        let mut fitter = Fitter {
            font: font.to_vec(),
            prep: prep.to_vec(),
            functions: Vec::new(),
            instructions: Vec::new(),
            cvt: (0..cvt.len() / 2).map(|i| i32::from(read_i16(cvt, i * 2).unwrap_or(0)) * PIXEL).collect(),
            storage: vec![0; most(18) + 32],
            twilight,
            state: State::default(),
            ppem: i32::from(units_per_em),
            wasted: AtomicUsize::new(0),
        };
        for code in [Code::Font, Code::Prep] {
            let mut vm = Machine::new(&fitter, &[], Zone::default(), State::default());
            vm.run(code).ok()?;
            let Machine { functions, instructions, cvt, storage, zones: [twilight, _], gs, .. } = vm;
            (fitter.functions, fitter.instructions) = (functions, instructions);
            (fitter.cvt, fitter.storage, fitter.twilight) = (cvt, storage, twilight);
            // Only some of the state goes on to the glyphs.
            fitter.state = State { fv: [UNIT, 0], pv: [UNIT, 0], dual: [UNIT, 0], rp: [0; 3], zp: [1; 3], looped: 1, ..gs };
        }
        Some(fitter)
    }

    /// Runs the program of a glyph over its points, the last four of which are its phantom points.
    /// `left` is how many instructions the glyph has left.
    pub(crate) fn fit(&self, code: &[u8], zone: Zone, left: &mut usize) -> Run<Zone> {
        if code.is_empty() || self.state.control & 1 != 0 {
            return Ok(zone);
        }
        // Each program starts from a copy of what the font left ready.
        let ready = self.functions.len() + self.instructions.len() + self.cvt.len() + self.storage.len() + self.twilight.org.len();
        if self.wasted.load(Ordering::Relaxed) > MAX_WASTE || ready / 8 > *left {
            return Err(Failed);
        }
        let state = if self.state.control & 2 != 0 { State::default() } else { self.state.clone() };
        let mut vm = Machine::new(self, code, zone, state);
        let before = *left;
        vm.steps = MAX_STEPS - before + ready / 8;
        let done = vm.run(Code::Glyph);
        *left = MAX_STEPS.saturating_sub(vm.steps);
        if let Err(e) = done {
            self.wasted.fetch_add(before - *left, Ordering::Relaxed);
            return Err(e);
        }
        let [_, zone] = vm.zones;
        Ok(zone)
    }
}

struct Call {
    back: (Code, usize),
    body: Body,
    left: usize,
}

struct Machine<'a> {
    codes: [&'a [u8]; 3],
    functions: Vec<Option<Body>>,
    instructions: Vec<(u8, Body)>,
    cvt: Vec<i32>,
    storage: Vec<i32>,
    zones: [Zone; 2],
    gs: State,
    ppem: i32,
    stack: Vec<i32>,
    calls: Vec<Call>,
    code: Code,
    ip: usize,
    steps: usize,
}

/// `a * b / c` rounded to the nearest.
fn mul_div(a: i32, b: i32, c: i32) -> i32 {
    if c == 0 {
        return if (a ^ b) < 0 { -i32::MAX } else { i32::MAX };
    }
    let (n, d) = (i64::from(a) * i64::from(b), i64::from(c).abs());
    let q = (n.abs() + d / 2) / d;
    (if (n < 0) != (c < 0) { -q } else { q }) as i32
}

fn dot(v: Vector, axis: Vector) -> i32 {
    ((i64::from(v[0]) * i64::from(axis[0]) + i64::from(v[1]) * i64::from(axis[1]) + 0x2000) >> 14) as i32
}

fn minus(a: Vector, b: Vector) -> Vector {
    [a[0].wrapping_sub(b[0]), a[1].wrapping_sub(b[1])]
}

fn unit(v: Vector) -> Vector {
    let (x, y) = (f64::from(v[0]), f64::from(v[1]));
    let len = x.hypot(y);
    if len == 0.0 {
        return [UNIT, 0];
    }
    let at = |c: f64| (c / len * f64::from(UNIT)).round() as i32;
    [at(x), at(y)]
}

impl<'a> Machine<'a> {
    fn new(f: &'a Fitter, glyph: &'a [u8], zone: Zone, gs: State) -> Machine<'a> {
        Machine {
            codes: [&f.font, &f.prep, glyph],
            functions: f.functions.clone(),
            instructions: f.instructions.clone(),
            cvt: f.cvt.clone(),
            storage: f.storage.clone(),
            zones: [f.twilight.clone(), zone],
            gs,
            ppem: f.ppem,
            stack: Vec::new(),
            calls: Vec::new(),
            code: Code::Font,
            ip: 0,
            steps: 0,
        }
    }

    fn bytes(&self) -> &'a [u8] {
        self.codes[self.code as usize]
    }

    fn spend(&mut self, n: usize) -> Run {
        self.steps += n;
        if self.steps > MAX_STEPS { Err(Failed) } else { Ok(()) }
    }

    fn push(&mut self, v: i32) -> Run {
        if self.stack.len() >= MAX_STACK {
            return Err(Failed);
        }
        self.stack.push(v);
        Ok(())
    }

    /// Programs that take more than there is find zeros.
    fn pop(&mut self) -> i32 {
        self.stack.pop().unwrap_or(0)
    }

    fn index(&mut self) -> usize {
        usize::try_from(self.pop()).unwrap_or(usize::MAX)
    }

    fn cur(&self, pointer: usize, p: usize) -> Option<Vector> {
        self.zones[self.gs.zp[pointer]].cur.get(p).copied()
    }

    fn org(&self, pointer: usize, p: usize) -> Option<Vector> {
        self.zones[self.gs.zp[pointer]].org.get(p).copied()
    }

    fn project(&self, v: Vector) -> i32 {
        dot(v, self.gs.pv)
    }

    /// How far along the freedom vector moves something `d` along the projection vector.
    fn along(&self, d: i32) -> Vector {
        let (f, p) = (self.gs.fv, self.gs.pv);
        let mut both = ((i64::from(f[0]) * i64::from(p[0]) + i64::from(f[1]) * i64::from(p[1])) >> 14) as i32;
        if both.abs() < 0x400 {
            both = UNIT;
        }
        [mul_div(d, f[0], both), mul_div(d, f[1], both)]
    }

    /// Moves a point by a vector along the freedom vector, and marks it as touched.
    fn shift(&mut self, pointer: usize, p: usize, by: Vector) {
        let fv = self.gs.fv;
        let z = &mut self.zones[self.gs.zp[pointer]];
        let Some(at) = z.cur.get_mut(p) else { return };
        *at = [at[0].wrapping_add(by[0]), at[1].wrapping_add(by[1])];
        z.touched[p] |= if fv[0] != 0 { TOUCH_X } else { 0 } | if fv[1] != 0 { TOUCH_Y } else { 0 };
    }

    fn move_by(&mut self, pointer: usize, p: usize, d: i32) {
        self.shift(pointer, p, self.along(d));
    }

    /// Places a twilight point `d` away from another place.
    fn place(&mut self, pointer: usize, p: usize, from: Vector, d: i32) {
        let by = [mul_div(d, self.gs.fv[0], UNIT), mul_div(d, self.gs.fv[1], UNIT)];
        let z = &mut self.zones[self.gs.zp[pointer]];
        if p < z.org.len() {
            z.org[p] = [from[0].wrapping_add(by[0]), from[1].wrapping_add(by[1])];
            z.cur[p] = z.org[p];
        }
    }

    /// Takes as many points as the loop counter says, and resets it.
    fn each(&mut self, mut f: impl FnMut(&mut Self, usize)) -> Run {
        let n = std::mem::replace(&mut self.gs.looped, 1).min(self.stack.len());
        self.spend(n)?;
        for _ in 0..n {
            let p = self.index();
            f(self, p);
        }
        Ok(())
    }

    /// How long the instruction at `at` is, with the values that follow it.
    fn length(&self, at: usize) -> usize {
        let b = self.bytes();
        let n = |i: usize| usize::from(b.get(i).copied().unwrap_or(0));
        match n(at) {
            0x40 => 2 + n(at + 1),
            0x41 => 2 + 2 * n(at + 1),
            op @ 0xB0..=0xB7 => op - 0xB0 + 2,
            op @ 0xB8..=0xBF => 2 * (op - 0xB8 + 1) + 1,
            _ => 1,
        }
    }

    /// Goes past what an IF or an ELSE leaves out, to the ELSE of the same level if `or_else`.
    fn skip(&mut self, or_else: bool) -> Run {
        let mut level = 0;
        loop {
            self.spend(1)?;
            let op = *self.bytes().get(self.ip).ok_or(Failed)?;
            self.ip += self.length(self.ip);
            match op {
                0x58 => level += 1,
                0x59 if level == 0 => return Ok(()),
                0x59 => level -= 1,
                0x1B if level == 0 && or_else => return Ok(()),
                _ => {}
            }
        }
    }

    fn jump(&mut self, from: usize, by: i32) -> Run {
        let to = i64::try_from(from).unwrap_or(0) + i64::from(by);
        self.ip = usize::try_from(to).map_err(|_| Failed)?;
        // A jump to itself would never end.
        if by == 0 { Err(Failed) } else { Ok(()) }
    }

    fn call(&mut self, body: Body, times: usize) -> Run {
        if self.calls.len() >= MAX_CALLS {
            return Err(Failed);
        }
        if times > 0 {
            self.calls.push(Call { back: (self.code, self.ip), body, left: times - 1 });
            (self.code, self.ip) = (body.code, body.at);
        }
        Ok(())
    }

    /// The end of a function: again, or back.
    fn end(&mut self) -> Run {
        let c = self.calls.last_mut().ok_or(Failed)?;
        if c.left > 0 {
            c.left -= 1;
            (self.code, self.ip) = (c.body.code, c.body.at);
        } else {
            (self.code, self.ip) = c.back;
            self.calls.pop();
        }
        Ok(())
    }

    /// Goes past a definition, and says where its body is.
    fn define(&mut self) -> Run<Body> {
        let body = Body { code: self.code, at: self.ip };
        loop {
            self.spend(1)?;
            let op = *self.bytes().get(self.ip).ok_or(Failed)?;
            self.ip += self.length(self.ip);
            if op == 0x2D {
                return Ok(body);
            }
        }
    }

    fn run(&mut self, code: Code) -> Run {
        self.code = code;
        while let Some(&op) = self.bytes().get(self.ip) {
            self.spend(1)?;
            let at = self.ip;
            self.ip += self.length(at);
            self.step(op, at)?;
        }
        if self.calls.is_empty() { Ok(()) } else { Err(Failed) }
    }

    /// A vector along the line between two points, or across it.
    fn line(&self, a: Option<Vector>, b: Option<Vector>, across: bool) -> Vector {
        let v = match (a, b) {
            (Some(a), Some(b)) => minus(a, b),
            _ => [0, 0],
        };
        if v == [0, 0] {
            return [UNIT, 0];
        }
        unit(if across { [v[1].wrapping_neg(), v[0]] } else { v })
    }

    fn set_zone(&mut self, pointers: std::ops::RangeInclusive<usize>) -> Run {
        let z = self.index();
        if z > 1 {
            return Err(Failed);
        }
        self.gs.zp[pointers].fill(z);
        Ok(())
    }

    /// The measure of the control values, or a single width where it is close enough.
    fn single(&self, d: i32) -> i32 {
        let w = self.gs.single_width;
        if d.wrapping_abs().wrapping_sub(w).wrapping_abs() < self.gs.single_cut_in {
            if d >= 0 { w } else { -w }
        } else {
            d
        }
    }

    /// Keeps the least distance, on the side where the original one was.
    fn at_least(&self, d: i32, original: i32) -> i32 {
        let m = self.gs.min_distance;
        if original >= 0 { d.max(m) } else { d.min(-m) }
    }

    /// The point SHP, SHC and SHZ go by, and how far it has moved.
    fn moved(&self, op: u8) -> Option<(usize, usize, Vector)> {
        let (pointer, p) = if op & 1 != 0 { (0, self.gs.rp[1]) } else { (1, self.gs.rp[2]) };
        let d = self.project(minus(self.cur(pointer, p)?, self.org(pointer, p)?));
        Some((self.gs.zp[pointer], p, self.along(d)))
    }

    fn step(&mut self, op: u8, at: usize) -> Run {
        match op {
            0x00..=0x05 => {
                let axis = if op & 1 != 0 { [UNIT, 0] } else { [0, UNIT] };
                if op < 4 {
                    (self.gs.pv, self.gs.dual) = (axis, axis);
                }
                if !(2..4).contains(&op) {
                    self.gs.fv = axis;
                }
            }
            0x06..=0x09 => {
                let (a, b) = (self.index(), self.index());
                let v = self.line(self.cur(1, b), self.cur(2, a), op & 1 != 0);
                if op < 8 {
                    (self.gs.pv, self.gs.dual) = (v, v);
                } else {
                    self.gs.fv = v;
                }
            }
            0x0A | 0x0B => {
                let (y, x) = (self.pop() as i16, self.pop() as i16);
                let v = unit([x.into(), y.into()]);
                if op == 0x0A {
                    (self.gs.pv, self.gs.dual) = (v, v);
                } else {
                    self.gs.fv = v;
                }
            }
            0x0C | 0x0D => {
                let v = if op == 0x0C { self.gs.pv } else { self.gs.fv };
                self.push(v[0])?;
                self.push(v[1])?;
            }
            0x0E => self.gs.fv = self.gs.pv,
            0x0F => {
                let (b1, b0, a1, a0, p) = (self.index(), self.index(), self.index(), self.index(), self.index());
                if let (Some(a0), Some(a1), Some(b0), Some(b1)) = (self.cur(1, a0), self.cur(1, a1), self.cur(0, b0), self.cur(0, b1)) {
                    self.cross(p, [a0, a1, b0, b1]);
                }
            }
            0x10..=0x12 => self.gs.rp[usize::from(op - 0x10)] = self.index(),
            0x13..=0x15 => self.set_zone(usize::from(op - 0x13)..=usize::from(op - 0x13))?,
            0x16 => self.set_zone(0..=2)?,
            0x17 => self.gs.looped = usize::try_from(self.pop()).map_err(|_| Failed)?,
            0x18 => self.gs.round = Round::Grid,
            0x19 => self.gs.round = Round::HalfGrid,
            0x3D => self.gs.round = Round::DoubleGrid,
            0x7A => self.gs.round = Round::Off,
            0x7C => self.gs.round = Round::Up,
            0x7D => self.gs.round = Round::Down,
            0x76 => self.gs.round = Round::of(self.pop(), UNIT),
            0x77 => self.gs.round = Round::of(self.pop(), 0x2D41),
            0x1A => self.gs.min_distance = self.pop(),
            0x1D => self.gs.cut_in = self.pop(),
            0x1E => self.gs.single_cut_in = self.pop(),
            0x1F => self.gs.single_width = self.pop().wrapping_mul(PIXEL),
            0x4D => self.gs.auto_flip = true,
            0x4E => self.gs.auto_flip = false,
            0x5E => self.gs.delta_base = self.pop(),
            0x5F => self.gs.delta_shift = self.pop().clamp(0, 6),

            // What goes where.
            0x1B => self.skip(false)?,
            0x58 => {
                if self.pop() == 0 {
                    self.skip(true)?;
                }
            }
            0x59 => {}
            0x1C => {
                let by = self.pop();
                self.jump(at, by)?;
            }
            0x78 | 0x79 => {
                let (when, by) = (self.pop() != 0, self.pop());
                if when == (op == 0x78) {
                    self.jump(at, by)?;
                }
            }
            0x2A | 0x2B => {
                let f = self.index();
                let times = if op == 0x2A { self.index() } else { 1 };
                let times = if times == usize::MAX { 0 } else { times };
                let body = self.functions.get(f).copied().flatten().ok_or(Failed)?;
                self.call(body, times)?;
            }
            0x2C => {
                let f = self.index();
                if f > usize::from(u16::MAX) {
                    return Err(Failed);
                }
                let body = self.define()?;
                if self.functions.len() <= f {
                    self.functions.resize(f + 1, None);
                }
                self.functions[f] = Some(body);
            }
            0x89 => {
                let new = self.pop() as u8;
                let body = self.define()?;
                self.instructions.retain(|(o, _)| *o != new);
                self.instructions.push((new, body));
            }
            0x2D => self.end()?,

            // The stack.
            0x20 => {
                let v = self.stack.last().copied().unwrap_or(0);
                self.push(v)?;
            }
            0x21 | 0x4F | 0x7E | 0x7F | 0x85 | 0x8D => {
                // Also those that only the painter would look at.
                self.pop();
            }
            0x22 => self.stack.clear(),
            0x23 => {
                let (a, b) = (self.pop(), self.pop());
                self.push(a)?;
                self.push(b)?;
            }
            0x24 => self.push(self.stack.len() as i32)?,
            0x25 | 0x26 => {
                let k = self.index();
                let i = self.stack.len().checked_sub(k).filter(|_| k > 0).ok_or(Failed)?;
                let v = self.stack[i];
                if op == 0x26 {
                    self.spend(k / 64)?;
                    self.stack.remove(i);
                }
                self.push(v)?;
            }
            0x8A => {
                let (a, b, c) = (self.pop(), self.pop(), self.pop());
                self.push(b)?;
                self.push(a)?;
                self.push(c)?;
            }
            0x40 | 0xB0..=0xB7 => {
                let b = self.bytes();
                let from = if op == 0x40 { at + 2 } else { at + 1 };
                for &v in b.get(from..self.ip).ok_or(Failed)? {
                    self.push(v.into())?;
                }
            }
            0x41 | 0xB8..=0xBF => {
                let b = self.bytes();
                let from = if op == 0x41 { at + 2 } else { at + 1 };
                for v in b.get(from..self.ip).ok_or(Failed)?.chunks_exact(2) {
                    self.push(i16::from_be_bytes([v[0], v[1]]).into())?;
                }
            }

            // Memory.
            0x42 => {
                let (v, i) = (self.pop(), self.index());
                if let Some(s) = self.storage.get_mut(i) {
                    *s = v;
                }
            }
            0x43 => {
                let i = self.index();
                self.push(self.storage.get(i).copied().unwrap_or(0))?;
            }
            0x44 | 0x70 => {
                let (v, i) = (self.pop(), self.index());
                if let Some(c) = self.cvt.get_mut(i) {
                    *c = if op == 0x44 { v } else { v.wrapping_mul(PIXEL) };
                }
            }
            0x45 => {
                let i = self.index();
                self.push(self.cvt.get(i).copied().unwrap_or(0))?;
            }
            0x4B => self.push(self.ppem)?,
            0x4C => self.push(self.ppem.wrapping_mul(PIXEL))?,
            0x88 => {
                // A painter of the old kind, that paints in greys.
                let ask = self.pop();
                self.push(if ask & 1 != 0 { 35 } else { 0 } | if ask & 32 != 0 { 1 << 12 } else { 0 })?;
            }
            0x8E => {
                let (which, v) = (self.pop(), self.pop());
                if self.code == Code::Prep && (which == 1 || which == 2) {
                    let bit = which as u8;
                    self.gs.control = (self.gs.control & !bit) | if v != 0 { bit } else { 0 };
                }
            }

            // Sums and comparisons.
            0x50..=0x55 | 0x5A | 0x5B | 0x60..=0x63 | 0x8B | 0x8C => {
                let (b, a) = (self.pop(), self.pop());
                let v = match op {
                    0x50 => i32::from(a < b),
                    0x51 => i32::from(a <= b),
                    0x52 => i32::from(a > b),
                    0x53 => i32::from(a >= b),
                    0x54 => i32::from(a == b),
                    0x55 => i32::from(a != b),
                    0x5A => i32::from(a != 0 && b != 0),
                    0x5B => i32::from(a != 0 || b != 0),
                    0x60 => a.wrapping_add(b),
                    0x61 => a.wrapping_sub(b),
                    0x62 if b == 0 => return Err(Failed),
                    0x62 => (i64::from(a) * i64::from(PIXEL) / i64::from(b)) as i32,
                    0x63 => mul_div(a, b, PIXEL),
                    0x8B => a.max(b),
                    _ => a.min(b),
                };
                self.push(v)?;
            }
            0x56 | 0x57 | 0x5C | 0x64..=0x6F => {
                let a = self.pop();
                let v = match op {
                    0x56 => i32::from(self.gs.round.apply(a) & 127 == 64),
                    0x57 => i32::from(self.gs.round.apply(a) & 127 == 0),
                    0x5C => i32::from(a == 0),
                    0x64 => a.wrapping_abs(),
                    0x65 => a.wrapping_neg(),
                    0x66 => a & -64,
                    0x67 => a.wrapping_add(63) & -64,
                    0x68..=0x6B => self.gs.round.apply(a),
                    _ => a,
                };
                self.push(v)?;
            }
            _ => return self.step_points(op),
        }
        Ok(())
    }

    /// The instructions that look at the points or move them.
    fn step_points(&mut self, op: u8) -> Run {
        match op {
            0x27 => {
                let (a, b) = (self.index(), self.index());
                if let (Some(p), Some(q)) = (self.cur(1, a), self.cur(0, b)) {
                    let d = self.project(minus(q, p)) / 2;
                    self.move_by(1, a, d);
                    self.move_by(0, b, -d);
                }
            }
            0x29 => {
                let p = self.index();
                let fv = self.gs.fv;
                if let Some(t) = self.zones[self.gs.zp[0]].touched.get_mut(p) {
                    *t &= !(if fv[0] != 0 { TOUCH_X } else { 0 } | if fv[1] != 0 { TOUCH_Y } else { 0 });
                }
            }
            0x2E | 0x2F => {
                let p = self.index();
                if let Some(c) = self.cur(0, p) {
                    let c = self.project(c);
                    let d = if op & 1 != 0 { self.gs.round.apply(c).wrapping_sub(c) } else { 0 };
                    self.move_by(0, p, d);
                }
                (self.gs.rp[0], self.gs.rp[1]) = (p, p);
            }
            0x30 | 0x31 => {
                self.spend(self.zones[1].cur.len())?;
                smooth(&mut self.zones[1], usize::from(op == 0x30));
            }
            0x32 | 0x33 => {
                let moved = self.moved(op);
                self.each(|m, p| {
                    if let Some((_, _, by)) = moved {
                        m.shift(2, p, by);
                    }
                })?;
            }
            0x34 | 0x35 => {
                let c = self.index();
                let zone = self.gs.zp[2];
                let ends = &self.zones[zone].ends;
                let n = self.zones[zone].cur.len();
                // The points out of the glyph are all one contour.
                let range = match ends.get(c) {
                    Some(&e) => (if c == 0 { 0 } else { ends[c - 1] + 1 })..(e + 1).min(n),
                    None if zone == 0 && c == 0 => 0..n,
                    None => 0..0,
                };
                self.spend(range.len())?;
                if let Some((z, r, by)) = self.moved(op) {
                    for p in range.filter(|p| (z, r) != (zone, *p)) {
                        self.shift(2, p, by);
                    }
                }
            }
            0x36 | 0x37 => {
                let zone = self.index();
                if zone > 1 {
                    return Err(Failed);
                }
                // The phantom points stay.
                let n = if zone == 1 { self.zones[1].ends.last().map_or(0, |e| e + 1) } else { self.zones[0].cur.len() };
                self.spend(n)?;
                if let Some((z, r, by)) = self.moved(op) {
                    for (p, c) in self.zones[zone].cur.iter_mut().take(n).enumerate() {
                        if (z, r) != (zone, p) {
                            *c = [c[0].wrapping_add(by[0]), c[1].wrapping_add(by[1])];
                        }
                    }
                }
            }
            0x38 => {
                let d = self.pop();
                let by = [mul_div(d, self.gs.fv[0], UNIT), mul_div(d, self.gs.fv[1], UNIT)];
                self.each(|m, p| m.shift(2, p, by))?;
            }
            0x39 => {
                let (a, b) = (self.gs.rp[1], self.gs.rp[2]);
                let ends = (self.org(0, a), self.cur(0, a), self.org(1, b), self.cur(1, b));
                self.each(|m, p| {
                    let (Some(oa), Some(ca), Some(ob), Some(cb)) = ends else { return };
                    let (Some(o), Some(c)) = (m.org(2, p), m.cur(2, p)) else { return };
                    let (was, is) = (dot(minus(ob, oa), m.gs.dual), m.project(minus(cb, ca)));
                    let from = dot(minus(o, oa), m.gs.dual);
                    let to = if was != 0 { mul_div(from, is, was) } else { from };
                    m.move_by(2, p, to.wrapping_sub(m.project(minus(c, ca))));
                })?;
            }
            0x3A | 0x3B => {
                let (d, p) = (self.pop(), self.index());
                let r = self.gs.rp[0];
                if self.gs.zp[1] == 0
                    && let Some(o) = self.org(0, r)
                {
                    self.place(1, p, o, d);
                }
                if let (Some(a), Some(c)) = (self.cur(0, r), self.cur(1, p)) {
                    self.move_by(1, p, d.wrapping_sub(self.project(minus(c, a))));
                }
                (self.gs.rp[1], self.gs.rp[2]) = (r, p);
                if op & 1 != 0 {
                    self.gs.rp[0] = p;
                }
            }
            0x3C => {
                let r = self.cur(0, self.gs.rp[0]);
                self.each(|m, p| {
                    if let (Some(r), Some(c)) = (r, m.cur(1, p)) {
                        m.move_by(1, p, m.project(minus(r, c)));
                    }
                })?;
            }
            0x3E | 0x3F => {
                let (i, p) = (self.index(), self.index());
                let mut d = self.cvt.get(i).copied().unwrap_or(0);
                if self.gs.zp[0] == 0 {
                    self.place(0, p, [0, 0], d);
                }
                if let Some(c) = self.cur(0, p) {
                    let c = self.project(c);
                    if op & 1 != 0 {
                        if d.wrapping_sub(c).wrapping_abs() > self.gs.cut_in {
                            d = c;
                        }
                        d = self.gs.round.apply(d);
                    }
                    self.move_by(0, p, d.wrapping_sub(c));
                }
                (self.gs.rp[0], self.gs.rp[1]) = (p, p);
            }
            0x46 | 0x47 => {
                let p = self.index();
                let v = if op & 1 != 0 { self.org(2, p).map(|o| dot(o, self.gs.dual)) } else { self.cur(2, p).map(|c| self.project(c)) };
                self.push(v.unwrap_or(0))?;
            }
            0x48 => {
                let (d, p) = (self.pop(), self.index());
                if let Some(c) = self.cur(2, p) {
                    self.move_by(2, p, d.wrapping_sub(self.project(c)));
                    if self.gs.zp[2] == 0 {
                        self.zones[0].org[p] = self.zones[0].cur[p];
                    }
                }
            }
            0x49 | 0x4A => {
                let (a, b) = (self.index(), self.index());
                let v = if op == 0x49 {
                    self.cur(0, b).zip(self.cur(1, a)).map(|(b, a)| self.project(minus(b, a)))
                } else {
                    self.org(0, b).zip(self.org(1, a)).map(|(b, a)| dot(minus(b, a), self.gs.dual))
                };
                self.push(v.unwrap_or(0))?;
            }
            0x5D | 0x71..=0x75 => {
                let n = self.index().min(self.stack.len() / 2 + 1);
                self.spend(n)?;
                let past = match op {
                    0x5D | 0x73 => 0,
                    0x71 | 0x74 => 16,
                    _ => 32,
                };
                for _ in 0..n {
                    let (i, arg) = (self.index(), self.pop());
                    if ((arg >> 4) & 15) + past + self.gs.delta_base != self.ppem {
                        continue;
                    }
                    let k = (arg & 15) - 8;
                    let d = (if k >= 0 { k + 1 } else { k }) * (1 << (6 - self.gs.delta_shift));
                    if (0x73..=0x75).contains(&op) {
                        if let Some(c) = self.cvt.get_mut(i) {
                            *c = c.wrapping_add(d);
                        }
                    } else {
                        self.move_by(0, i, d);
                    }
                }
            }
            0x80 => {
                self.each(|m, p| {
                    if let Some(on) = m.zones[1].on.get_mut(p) {
                        *on = !*on;
                    }
                })?;
            }
            0x81 | 0x82 => {
                let (b, a) = (self.index(), self.index());
                let last = self.zones[1].on.len();
                if a <= b && b < last {
                    self.spend(b - a)?;
                    self.zones[1].on[a..=b].fill(op == 0x81);
                }
            }
            0x86 | 0x87 => {
                let (a, b) = (self.index(), self.index());
                let across = op & 1 != 0;
                self.gs.dual = self.line(self.org(1, b), self.org(2, a), across);
                self.gs.pv = self.line(self.cur(1, b), self.cur(2, a), across);
            }
            0xC0..=0xDF => {
                let (p, r) = (self.index(), self.gs.rp[0]);
                if let (Some(or), Some(op_), Some(cr), Some(cp)) = (self.org(0, r), self.org(1, p), self.cur(0, r), self.cur(1, p)) {
                    let was = dot(minus(op_, or), self.gs.dual);
                    let mut d = self.single(was);
                    if op & 4 != 0 {
                        d = self.gs.round.apply(d);
                    }
                    if op & 8 != 0 {
                        d = self.at_least(d, was);
                    }
                    self.move_by(1, p, d.wrapping_sub(self.project(minus(cp, cr))));
                }
                self.follow(op, p);
            }
            0xE0..=0xFF => {
                let (i, p, r) = (self.index(), self.index(), self.gs.rp[0]);
                let mut d = self.single(self.cvt.get(i).copied().unwrap_or(0));
                if self.gs.zp[1] == 0
                    && let Some(o) = self.org(0, r)
                {
                    self.place(1, p, o, d);
                }
                if let (Some(or), Some(op_), Some(cr), Some(cp)) = (self.org(0, r), self.org(1, p), self.cur(0, r), self.cur(1, p)) {
                    let was = dot(minus(op_, or), self.gs.dual);
                    if self.gs.auto_flip && (was ^ d) < 0 {
                        d = -d;
                    }
                    if op & 4 != 0 {
                        if self.gs.zp[0] == self.gs.zp[1] && d.wrapping_sub(was).wrapping_abs() > self.gs.cut_in {
                            d = was;
                        }
                        d = self.gs.round.apply(d);
                    }
                    if op & 8 != 0 {
                        d = self.at_least(d, was);
                    }
                    self.move_by(1, p, d.wrapping_sub(self.project(minus(cp, cr))));
                }
                self.follow(op, p);
            }
            _ => {
                let body = self.instructions.iter().find(|(o, _)| *o == op).ok_or(Failed)?.1;
                self.call(body, 1)?;
            }
        }
        Ok(())
    }

    /// The reference points after MDRP and MIRP.
    fn follow(&mut self, op: u8, p: usize) {
        (self.gs.rp[1], self.gs.rp[2]) = (self.gs.rp[0], p);
        if op & 16 != 0 {
            self.gs.rp[0] = p;
        }
    }

    /// Takes a point to where two lines cross.
    fn cross(&mut self, p: usize, [a0, a1, b0, b1]: [Vector; 4]) {
        let f = |v: Vector| [f64::from(v[0]), f64::from(v[1])];
        let (a0, a1, b0, b1) = (f(a0), f(a1), f(b0), f(b1));
        let (da, db) = ([a1[0] - a0[0], a1[1] - a0[1]], [b1[0] - b0[0], b1[1] - b0[1]]);
        let den = da[0] * db[1] - da[1] * db[0];
        let dots = da[0] * db[0] + da[1] * db[1];
        // Lines less than some three degrees apart are parallel.
        let to = if den.abs() * 19.0 > dots.abs() {
            let t = ((b0[0] - a0[0]) * db[1] - (b0[1] - a0[1]) * db[0]) / den;
            [a0[0] + t * da[0], a0[1] + t * da[1]]
        } else {
            [(a0[0] + a1[0] + b0[0] + b1[0]) / 4.0, (a0[1] + a1[1] + b0[1] + b1[1]) / 4.0]
        };
        let z = &mut self.zones[self.gs.zp[2]];
        if let Some(c) = z.cur.get_mut(p) {
            *c = [to[0].round() as i32, to[1].round() as i32];
            z.touched[p] |= TOUCH_X | TOUCH_Y;
        }
    }
}

/// IUP: the points a program has not touched go with the nearest ones of their contour that it has.
fn smooth(z: &mut Zone, axis: usize) {
    let bit = if axis == 0 { TOUCH_X } else { TOUCH_Y };
    let mut first = 0;
    for &end in &z.ends {
        let range = first..end + 1;
        first = end + 1;
        if range.is_empty() || range.end > z.cur.len() {
            continue;
        }
        let touched: Vec<usize> = range.clone().filter(|&p| z.touched[p] & bit != 0).collect();
        for (k, &a) in touched.iter().enumerate() {
            let b = touched[(k + 1) % touched.len()];
            let next = |p: usize| if p + 1 == range.end { range.start } else { p + 1 };
            let (oa, ob, ca, cb) = (z.org[a][axis], z.org[b][axis], z.cur[a][axis], z.cur[b][axis]);
            let (lo, hi) = if oa <= ob { ((oa, ca), (ob, cb)) } else { ((ob, cb), (oa, ca)) };
            let mut p = next(a);
            while p != b {
                let o = z.org[p][axis];
                z.cur[p][axis] = if o <= lo.0 {
                    o.wrapping_add(lo.1.wrapping_sub(lo.0))
                } else if o >= hi.0 {
                    o.wrapping_add(hi.1.wrapping_sub(hi.0))
                } else {
                    lo.1.wrapping_add(mul_div(o.wrapping_sub(lo.0), hi.1.wrapping_sub(lo.1), hi.0.wrapping_sub(lo.0)))
                };
                p = next(p);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square from (0, 0) to (100, 100) units, and its phantom points.
    fn square() -> Zone {
        let at = [[0, 0], [100, 0], [100, 100], [0, 100], [0, 0], [120, 0], [0, 0], [0, 0]];
        Zone::new(at.iter().map(|p| p.map(|c| c * PIXEL)).collect(), vec![true; 8], vec![3])
    }

    fn fitter(font: &[u8], prep: &[u8]) -> Option<Fitter> {
        let cvt: Vec<u8> = [30i16, -50].iter().flat_map(|v| v.to_be_bytes()).collect();
        Fitter::new(font, prep, &cvt, &[0; 32], 1000)
    }

    /// The first four points after a program, in units.
    fn after(code: &[u8]) -> Vec<Vector> {
        let z = fitter(&[], &[]).unwrap().fit(code, square(), &mut { MAX_STEPS }).unwrap();
        z.cur[..4].iter().map(|p| p.map(|c| c / PIXEL)).collect()
    }

    /// What a program leaves in storage, as seen by the glyphs.
    fn stored(prep: &[u8]) -> i32 {
        fitter(&[], prep).unwrap().storage[0]
    }

    #[test]
    fn moves_points() {
        // SHPIX of point 2 by 10 pixels along y, and IUP: its neighbours keep their place there.
        assert_eq!(after(&[0x00, 0xB0, 2, 0xB8, 2, 0x80, 0x38]), [[0, 0], [100, 0], [100, 110], [0, 100]]);
        // MDAP of 0, then MIRP of 1 to the control value 0, 30 units away.
        assert_eq!(after(&[0x01, 0xB0, 0, 0x2E, 0xB1, 1, 0, 0xE0])[1], [30, 0]);
        // The same with the second one, whose sign is turned to that of the outline.
        assert_eq!(after(&[0x01, 0xB0, 0, 0x2E, 0xB1, 1, 1, 0xE0])[1], [50, 0]);
        // MSIRP to 7 pixels, and ALIGNRP of the next to it.
        assert_eq!(after(&[0x01, 0xB0, 0, 0x10, 0xB0, 1, 0xB8, 1, 0xC0, 0x3B, 0xB0, 2, 0x3C])[1..3], [[7, 0], [7, 100]]);
        // SCFS of 1 to x = 60 and IUP across: the point above, untouched, goes along.
        assert_eq!(after(&[0x01, 0xB0, 0, 0x2E, 0xB0, 1, 0xB8, 15, 0, 0x48, 0x31]), [[0, 0], [60, 0], [60, 100], [0, 100]]);
        // ISECT of the diagonals.
        assert_eq!(after(&[0xB4, 0, 0, 2, 1, 3, 0x0F])[0], [50, 50]);
    }

    #[test]
    fn computes() {
        // Storage 0 gets: 3 + 4; the larger of an IF left out and its ELSE; a loop of a function.
        assert_eq!(stored(&[0xB2, 0, 3, 4, 0x60, 0x42]), 7);
        assert_eq!(stored(&[0xB1, 0, 0, 0x58, 0xB0, 1, 0x1B, 0xB0, 9, 0x59, 0x42]), 9);
        let five = [0xB1, 0, 7, 0x2C, 0xB0, 2, 0x60, 0x2D, 0xB2, 1, 5, 7, 0x2A, 0x42];
        assert_eq!(stored(&five), 11);
        // JROT over a push, and a product and a quotient of 26.6 numbers.
        assert_eq!(stored(&[0xB3, 0, 8, 3, 1, 0x78, 0xB0, 1, 0x42]), 8);
        assert_eq!(stored(&[0xB2, 0, 128, 96, 0x63, 0x42]), 192);
        assert_eq!(stored(&[0xB2, 0, 128, 32, 0x62, 0x42]), 256);
    }

    #[test]
    fn rounds() {
        assert_eq!([Round::Grid, Round::HalfGrid, Round::DoubleGrid, Round::Down, Round::Up].map(|r| r.apply(-40)), [-64, -32, -32, 0, -64]);
        // SROUND of a period of one, no phase and a threshold of half is rounding to the grid.
        let r = Round::of(0x48, UNIT);
        assert!((-200..200).all(|v| (r.apply(v) - Round::Grid.apply(v)).abs() <= if v.rem_euclid(64) == 32 { 64 } else { 0 }));
    }

    #[test]
    fn gives_up() {
        // A jump back for ever, a function that calls itself, one that is not there, no end to an IF.
        assert!(fitter(&[], &[0xB0, 1, 0xB8, 0xFF, 0xFC, 0x1C]).is_none());
        assert!(fitter(&[0xB0, 0, 0x2C, 0xB0, 0, 0x2B, 0x2D], &[0xB0, 0, 0x2B]).is_none());
        assert!(fitter(&[], &[0xB0, 3, 0x2B]).is_none());
        assert!(fitter(&[], &[0xB0, 0, 0x58]).is_none());
        // Glyphs whose fitting the font turns off stay as they are.
        let f = fitter(&[], &[0xB1, 1, 1, 0x8E]).unwrap();
        assert_eq!(f.fit(&[0xB0, 3, 0x2B], square(), &mut { MAX_STEPS }).unwrap().cur, square().org);
    }

    #[test]
    fn shares_the_limit() {
        // A program that never ends takes all that its glyph has left, and in the end the font's.
        let forever = [0xB0, 1, 0xB8, 0xFF, 0xFC, 0x1C];
        let f = fitter(&[], &[]).unwrap();
        for _ in 0..12 {
            let mut left = MAX_STEPS;
            assert!(f.fit(&forever, square(), &mut left).is_err());
            assert!(f.fit(&forever, square(), &mut left).is_err() && left <= 1 || f.wasted.load(Ordering::Relaxed) > MAX_WASTE);
        }
        assert!(f.fit(&[0x01], square(), &mut { MAX_STEPS }).is_err());
    }

    #[test]
    fn survives_anything() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut done = 0;
        for _ in 0..60_000 {
            // Numbers first, some large, so that what follows finds something to work with.
            let mut code = vec![0x41, 12];
            for _ in 0..12 {
                let v = next();
                let v = if v & 1 == 0 { (v >> 8) as i16 % 9 } else { (v >> 8) as i16 };
                code.extend(v.to_be_bytes());
            }
            if next() & 3 == 0 {
                // To the largest numbers there are.
                code.extend([0xB9, 0x7F, 0xFF, 0x7F, 0xFF, 0x63, 0x20, 0x63, 0x20, 0x63]);
            }
            for _ in 0..next() % 40 {
                code.push((next() >> 16) as u8);
            }
            let Some(f) = fitter(&[], &code[..code.len() / 2 * (next() & 1) as usize]) else { continue };
            done += usize::from(f.fit(&code, square(), &mut { MAX_STEPS }).is_ok());
        }
        assert!(done > 100, "only {done} programs ran to their end");
    }
}
