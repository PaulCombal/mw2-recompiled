// cargo xtask shaders <question>: Xenos shader microcode, offline.
//
//   extract <outdir> [fastfile...]   every shader's program out of the fastfiles
//   show <file.ucode> [--instructions]   a program's control flow, and its instructions
//   survey <dir>                     what of the instruction set the programs use
//
// Field layouts follow Xenia's src/xenia/gpu/ucode.h (BSD-3), written out as shifts; the
// translator's own are shaders/src/shader/ucode.rs. An exec's address is an instruction
// index and every instruction is three words, so instruction N is words 3N..3N+2. Whether
// those are an ALU or a fetch instruction is not in them: the exec's sequence word says,
// two bits an instruction, so decoding without the control flow is guesswork.

use crate::root;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

type Result<T = ()> = std::result::Result<T, String>;

const USAGE: &str = "\
cargo xtask shaders <question>

  extract [outdir] [fastfile...]   every compiled shader's program out of the fastfiles, as
                                   raw big-endian microcode named <vertex|pixel>_<sha1>.ucode
                                   (outdir out/shaders, fastfiles mw2/game/*.ff by default)
  show <file.ucode> [--instructions]
                                   a program's control flow, and with --instructions every
                                   instruction it executes, disassembled
  survey <dir>                     which opcodes and features the .ucode files in a folder use

The .ucode files are MW2_DUMP_SHADERS's, or extract's.";

pub fn main(args: Vec<String>) -> ExitCode {
    let result = (|| match args.first().map(String::as_str) {
        Some("extract") => {
            let out = args.get(1).cloned().unwrap_or_else(|| root().join("out/shaders").to_string_lossy().into());
            let mut files: Vec<PathBuf> = args.iter().skip(2).map(PathBuf::from).collect();
            if files.is_empty() {
                let game = root().join("mw2/game");
                for entry in fs::read_dir(&game).map_err(|e| format!("{}: {e}", game.display()))? {
                    let path = entry.map_err(|e| e.to_string())?.path();
                    if path.extension().is_some_and(|e| e == "ff") {
                        files.push(path);
                    }
                }
                files.sort();
            }
            extract(Path::new(&out), &files)
        }
        Some("show") if args.len() >= 2 => {
            let path = args.iter().skip(1).find(|a| !a.starts_with("--")).ok_or(USAGE)?;
            show(Path::new(path), args.iter().any(|a| a == "--instructions"))
        }
        Some("survey") if args.len() == 2 => survey(Path::new(&args[1])),
        _ => Err(USAGE.into()),
    })();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
    }
}

// ---- the instruction set -------------------------------------------------------------

fn vector_name(op: u32) -> Option<&'static str> {
    const NAMES: [&str; 30] = [
        "add",
        "mul",
        "max",
        "min",
        "seq",
        "sgt",
        "sge",
        "sne",
        "frc",
        "trunc",
        "floor",
        "mad",
        "cndeq",
        "cndge",
        "cndgt",
        "dp4",
        "dp3",
        "dp2add",
        "cube",
        "max4",
        "setp_eq_push",
        "setp_ne_push",
        "setp_gt_push",
        "setp_ge_push",
        "kill_eq",
        "kill_gt",
        "kill_ge",
        "kill_ne",
        "dst",
        "maxa",
    ];
    NAMES.get(op as usize).copied()
}

fn scalar_name(op: u32) -> Option<&'static str> {
    const NAMES: [&str; 51] = [
        "adds",
        "adds_prev",
        "muls",
        "muls_prev",
        "muls_prev2",
        "maxs",
        "mins",
        "seqs",
        "sgts",
        "sges",
        "snes",
        "frcs",
        "truncs",
        "floors",
        "exp",
        "logc",
        "log",
        "rcpc",
        "rcpf",
        "rcp",
        "rsqc",
        "rsqf",
        "rsq",
        "maxas",
        "maxasf",
        "subs",
        "subs_prev",
        "setp_eq",
        "setp_ne",
        "setp_gt",
        "setp_ge",
        "setp_inv",
        "setp_pop",
        "setp_clr",
        "setp_rstr",
        "kills_eq",
        "kills_gt",
        "kills_ge",
        "kills_ne",
        "kills_one",
        "sqrt",
        "",
        "mulsc0",
        "mulsc1",
        "addsc0",
        "addsc1",
        "subsc0",
        "subsc1",
        "sin",
        "cos",
        "retain_prev",
    ];
    NAMES.get(op as usize).copied().filter(|n| !n.is_empty())
}
const SCALAR_COUNT: usize = 50;

fn fetch_name(op: u32) -> Option<&'static str> {
    Some(match op {
        0 => "vfetch",
        1 => "tfetch",
        16 => "get_border_colour_frac",
        17 => "get_computed_lod",
        18 => "get_gradients",
        19 => "get_weights",
        24 => "set_lod",
        25 => "set_gradients_h",
        26 => "set_gradients_v",
        _ => return None,
    })
}
const FETCH_COUNT: usize = 9;

// How many registers an operation reads, so that the disassembly prints no operand the
// hardware does not look at (Xenia's opcode info tables).
fn vector_operands(op: u32) -> usize {
    match op {
        8 | 9 | 10 | 19 => 1,
        11..=14 | 17 => 3,
        0..=29 => 2,
        _ => 3,
    }
}

// 0: reads nothing (setp_clr, retain_prev); 2: a constant beside src3 (mulsc, addsc, subsc).
fn scalar_operands(op: u32) -> usize {
    match op {
        33 | 50 => 0,
        42..=47 => 2,
        _ => 1,
    }
}

const SWIZZLE: [char; 4] = ['x', 'y', 'z', 'w'];

fn bits(value: u32, lo: u32, count: u32) -> u32 {
    (value >> lo) & ((1 << count) - 1)
}

fn signed(value: u32, count: u32) -> i32 {
    if value & (1 << (count - 1)) != 0 { value as i32 - (1 << count) } else { value as i32 }
}

fn dimension(d: u32) -> String {
    ["1d", "2d", "3d", "cube"].get(d as usize).map_or(d.to_string(), |s| s.to_string())
}

// One ALU instruction: a vector and a scalar operation, issued together.
struct Alu([u32; 3]);

impl Alu {
    fn vector_dest(&self) -> u32 {
        bits(self.0[0], 0, 6)
    }
    fn vector_dest_relative(&self) -> bool {
        bits(self.0[0], 6, 1) != 0
    }
    fn abs_constants(&self) -> bool {
        bits(self.0[0], 7, 1) != 0
    }
    fn scalar_dest(&self) -> u32 {
        bits(self.0[0], 8, 6)
    }
    fn scalar_dest_relative(&self) -> bool {
        bits(self.0[0], 14, 1) != 0
    }
    fn is_export(&self) -> bool {
        bits(self.0[0], 15, 1) != 0
    }
    fn vector_write_mask(&self) -> u32 {
        bits(self.0[0], 16, 4)
    }
    fn scalar_write_mask(&self) -> u32 {
        bits(self.0[0], 20, 4)
    }
    fn vector_clamp(&self) -> bool {
        bits(self.0[0], 24, 1) != 0
    }
    fn scalar_clamp(&self) -> bool {
        bits(self.0[0], 25, 1) != 0
    }
    fn scalar_opcode(&self) -> u32 {
        bits(self.0[0], 26, 6)
    }
    // Operand i is 1, 2 or 3.
    fn src_swizzle(&self, i: u32) -> u32 {
        bits(self.0[1], (3 - i) * 8, 8)
    }
    fn src_negate(&self, i: u32) -> bool {
        bits(self.0[1], 27 - i, 1) != 0
    }
    fn predicate_condition(&self) -> bool {
        bits(self.0[1], 27, 1) != 0
    }
    fn is_predicated(&self) -> bool {
        bits(self.0[1], 28, 1) != 0
    }
    fn const_address_relative(&self) -> bool {
        bits(self.0[1], 29, 1) != 0
    }
    fn src_reg(&self, i: u32) -> u32 {
        bits(self.0[2], (3 - i) * 8, 8)
    }
    fn vector_opcode(&self) -> u32 {
        bits(self.0[2], 24, 5)
    }
    fn src_is_temp(&self, i: u32) -> bool {
        bits(self.0[2], 32 - i, 1) != 0
    }
    // The mulsc/addsc/subsc family's constant, its index from bits across the instruction.
    fn scalar_const_reg(&self) -> u32 {
        (self.scalar_opcode() & 1) | (bits(self.0[2], 29, 1) << 1) | (self.src_swizzle(3) & 0x3C)
    }
    fn vector_name(&self) -> String {
        vector_name(self.vector_opcode()).map_or(format!("vector_{}", self.vector_opcode()), String::from)
    }
    fn scalar_name(&self) -> String {
        scalar_name(self.scalar_opcode()).map_or(format!("scalar_{}", self.scalar_opcode()), String::from)
    }
    fn writes_vector(&self) -> bool {
        self.vector_write_mask() != 0 || self.is_export()
    }
    fn writes_scalar(&self) -> bool {
        self.scalar_write_mask() != 0 || self.scalar_opcode() != 50
    }

    // Operand i as the assembler writes it.
    fn source(&self, i: u32) -> String {
        let reg = self.src_reg(i);
        let mut text = if self.src_is_temp(i) {
            let mut text = format!("r{}", reg & 0x3F);
            if reg & 0x40 != 0 {
                text += "[aL]";
            }
            if reg & 0x80 != 0 {
                text = format!("|{text}|");
            }
            text
        } else if self.abs_constants() {
            format!("|c{reg}|")
        } else {
            format!("c{reg}")
        };
        if self.src_negate(i) {
            text = format!("-{text}");
        }
        // A swizzle's components are relative: each pair is added to its position.
        let swizzle = self.src_swizzle(i);
        let components: String = (0..4).map(|c| SWIZZLE[(((swizzle >> (2 * c)) + c) & 3) as usize]).collect();
        if components == "xyzw" { text } else { format!("{text}.{components}") }
    }

    fn mask(mask: u32) -> String {
        let text: String = (0..4).filter(|c| mask & (1 << c) != 0).map(|c| SWIZZLE[c]).collect();
        if text.is_empty() { "_".into() } else { text }
    }

    fn text(&self) -> String {
        let mut parts = Vec::new();
        let dest = |register: u32| {
            if self.is_export() { format!("export{}", self.vector_dest()) } else { format!("r{register}") }
        };
        if self.writes_vector() {
            let operands: Vec<String> =
                (1..=vector_operands(self.vector_opcode()) as u32).map(|i| self.source(i)).collect();
            parts.push(format!(
                "{} {}.{}, {}",
                self.vector_name(),
                dest(self.vector_dest()),
                Alu::mask(self.vector_write_mask()),
                operands.join(", ")
            ));
        }
        if self.writes_scalar() {
            let count = scalar_operands(self.scalar_opcode());
            let mut operands = if count >= 1 { format!(", {}", self.source(3)) } else { String::new() };
            if count == 2 {
                operands += &format!(", c{}", self.scalar_const_reg());
            }
            parts.push(format!(
                "{} {}.{}{operands}",
                self.scalar_name(),
                dest(self.scalar_dest()),
                Alu::mask(self.scalar_write_mask())
            ));
        }
        if self.is_predicated() {
            parts.push(format!("(p{})", if self.predicate_condition() { "" } else { "!" }));
        }
        if parts.is_empty() { "nop".into() } else { parts.join(" + ") }
    }
}

// A vertex fetch, a texture fetch or a texture query: the low five bits are the opcode,
// and the rest is laid out by it.
struct Fetch([u32; 3]);

impl Fetch {
    fn opcode(&self) -> u32 {
        bits(self.0[0], 0, 5)
    }
    fn name(&self) -> String {
        fetch_name(self.opcode()).map_or(format!("fetch_{}", self.opcode()), String::from)
    }
    fn src_reg(&self) -> u32 {
        bits(self.0[0], 5, 6)
    }
    fn dst_reg(&self) -> u32 {
        bits(self.0[0], 12, 6)
    }
    fn texture_dimension(&self) -> u32 {
        bits(self.0[2], 14, 2)
    }

    // Three bits a component: 0-3 x/y/z/w, 4 zero, 5 one, 7 left alone.
    fn destination(&self) -> String {
        let swizzle = bits(self.0[1], 0, 12);
        (0..4)
            .map(|c| match (swizzle >> (3 * c)) & 7 {
                s @ 0..=3 => SWIZZLE[s as usize],
                4 => '0',
                5 => '1',
                7 => '_',
                _ => '?',
            })
            .collect()
    }

    fn text(&self) -> String {
        let w = &self.0;
        match self.opcode() {
            0 => format!(
                "vfetch r{}.{}, r{}.{}, vf{} format={} stride={} offset={}{}",
                self.dst_reg(),
                self.destination(),
                self.src_reg(),
                SWIZZLE[bits(w[0], 30, 2) as usize],
                bits(w[0], 20, 5),
                bits(w[1], 16, 6),
                bits(w[2], 0, 8),
                signed(bits(w[2], 8, 23), 23),
                if bits(w[1], 30, 1) != 0 { " mini" } else { "" }
            ),
            1 => format!(
                "tfetch r{}.{}, r{}, tf{} {}",
                self.dst_reg(),
                self.destination(),
                self.src_reg(),
                bits(w[0], 20, 5),
                dimension(self.texture_dimension())
            ),
            _ => format!("{} r{}, r{}", self.name(), self.dst_reg(), self.src_reg()),
        }
    }
}

enum Instruction {
    Alu(Alu),
    Fetch(Fetch),
}

// Instruction `index` of a program, as the control flow says it is.
fn decode(words: &[u32], index: usize, fetch: bool) -> Option<Instruction> {
    let w: [u32; 3] = words.get(index * 3..index * 3 + 3)?.try_into().ok()?;
    Some(if fetch { Instruction::Fetch(Fetch(w)) } else { Instruction::Alu(Alu(w)) })
}

// ---- control flow --------------------------------------------------------------------

const CF_NAMES: [&str; 16] = [
    "nop",
    "exec",
    "exec_end",
    "cond_exec",
    "cond_exec_end",
    "cond_exec_pred",
    "cond_exec_pred_end",
    "loop_start",
    "loop_end",
    "cond_call",
    "return",
    "cond_jmp",
    "alloc",
    "cond_exec_pred_clean",
    "cond_exec_pred_clean_end",
    "mark_vs_fetch_done",
];

// One 48-bit control flow instruction, held as Xenia holds it.
#[derive(Clone, Copy)]
struct ControlFlow(u32, u32);

impl ControlFlow {
    fn opcode(self) -> u32 {
        (self.1 >> 12) & 0xF
    }
    fn name(self) -> &'static str {
        CF_NAMES[self.opcode() as usize]
    }
    fn is_exec(self) -> bool {
        matches!(self.opcode(), 1..=6 | 13 | 14)
    }
    fn ends(self) -> bool {
        matches!(self.opcode(), 2 | 4 | 6 | 14)
    }
    fn address(self) -> usize {
        (self.0 & 0xFFF) as usize
    }
    fn count(self) -> usize {
        ((self.0 >> 12) & 7) as usize
    }
    // Two bits an instruction in the block: fetch rather than ALU, and serialise.
    fn is_fetch(self, n: usize) -> bool {
        (self.0 >> 16) & 0xFFF & (1 << (2 * n)) != 0
    }
    fn text(self) -> String {
        match self.opcode() {
            12 => {
                let kind = (self.1 >> 9) & 3;
                let kind = ["none", "position", "interpolators or colours", "memory export"][kind as usize];
                format!("alloc {kind} size={}", self.0 & 7)
            }
            11 => format!("cond_jmp addr={}", self.address()),
            _ if self.is_exec() => format!("{} addr={} count={}", self.name(), self.address(), self.count()),
            _ => self.name().into(),
        }
    }
}

// Decoded until the terminating exec (true), or until the words or 256 instructions run out.
fn control_flow(words: &[u32]) -> (Vec<ControlFlow>, bool) {
    let mut flow = Vec::new();
    let mut i = 0;
    // Two instructions in three words.
    while i + 3 <= words.len() && flow.len() < 256 {
        let (d0, d1, d2) = (words[i], words[i + 1], words[i + 2]);
        i += 3;
        for cf in [ControlFlow(d0, d1 & 0xFFFF), ControlFlow((d1 >> 16) | (d2 << 16), d2 >> 16)] {
            flow.push(cf);
            if cf.ends() {
                return (flow, true);
            }
        }
    }
    (flow, false)
}

// A real program allocates outputs, ends with an exec_end, and its execs point past the
// control flow.
fn plausible(flow: &[ControlFlow], terminated: bool) -> bool {
    if !terminated || flow.len() < 2 || !flow.iter().any(|cf| cf.opcode() == 12) {
        return false;
    }
    let execs: Vec<&ControlFlow> = flow.iter().filter(|cf| cf.is_exec()).collect();
    !execs.is_empty() && execs.iter().filter(|cf| cf.address() != 0).all(|cf| cf.address() >= flow.len() / 2)
}

// Every instruction an exec reaches, once per exec that reaches it.
fn instructions(words: &[u32], flow: &[ControlFlow]) -> Vec<(usize, Instruction)> {
    let mut out = Vec::new();
    for cf in flow.iter().filter(|cf| cf.is_exec()) {
        for n in 0..cf.count() {
            if let Some(op) = decode(words, cf.address() + n, cf.is_fetch(n)) {
                out.push((cf.address() + n, op));
            }
        }
    }
    out
}

fn words_of(data: &[u8]) -> Vec<u32> {
    data.chunks_exact(4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])).collect()
}

fn load(path: &Path) -> Result<Vec<u32>> {
    Ok(words_of(&fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?))
}

// The instructions the execs cover, as indices.
fn covered(flow: &[ControlFlow]) -> Vec<usize> {
    flow.iter()
        .filter(|cf| cf.is_exec() && cf.address() != 0)
        .flat_map(|cf| (0..cf.count().max(1)).map(move |k| cf.address() + k))
        .collect()
}

fn show(path: &Path, instructions_too: bool) -> Result {
    let words = load(path)?;
    let (flow, terminated) = control_flow(&words);
    let name = path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
    println!("{name}  {} dwords", words.len());
    if !terminated {
        println!("  control flow does not terminate -- not raw microcode");
        return Ok(());
    }
    println!("  {} control flow instructions:", flow.len());
    for (n, cf) in flow.iter().enumerate() {
        println!("    {n:3}  {}", cf.text());
    }
    let covered = covered(&flow);
    if let (Some(&first), Some(&last)) = (covered.iter().min(), covered.iter().max()) {
        let end = (last + 1) * 3;
        let fits = if end <= words.len() { "  (fits)" } else { "  (OVERRUNS)" };
        println!("  instructions {first}..{last} -> dwords {}..{} of {}{fits}", first * 3, end - 1, words.len());
    }
    if instructions_too {
        println!("  instructions:");
        for (index, op) in instructions(&words, &flow) {
            let w = &words[index * 3..index * 3 + 3];
            let text = match op {
                Instruction::Alu(a) => a.text(),
                Instruction::Fetch(f) => f.text(),
            };
            println!("    {index:3}  {:08X} {:08X} {:08X}  {text}", w[0], w[1], w[2]);
        }
    }
    Ok(())
}

// Counts in the order first seen, listed most first, ties in that order.
#[derive(Default)]
struct Counter(Vec<(String, usize)>);

impl Counter {
    fn add(&mut self, name: impl Into<String>) {
        let name = name.into();
        match self.0.iter_mut().find(|(n, _)| *n == name) {
            Some((_, count)) => *count += 1,
            None => self.0.push((name, 1)),
        }
    }
    fn most_common(&self) -> Vec<(String, usize)> {
        let mut out = self.0.clone();
        out.sort_by_key(|b| std::cmp::Reverse(b.1));
        out
    }
}

// What of the instruction set the programs use: how much of a translator has to exist.
fn survey(directory: &Path) -> Result {
    let mut files: Vec<PathBuf> = fs::read_dir(directory)
        .map_err(|e| format!("{}: {e}", directory.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "ucode"))
        .collect();
    files.sort();
    let (mut ok, mut fits) = (0, 0);
    let (mut vector, mut scalar, mut fetch, mut control, mut features) =
        (Counter::default(), Counter::default(), Counter::default(), Counter::default(), Counter::default());
    for path in &files {
        let words = load(path)?;
        let (flow, terminated) = control_flow(&words);
        if !terminated {
            continue;
        }
        ok += 1;
        if covered(&flow).iter().max().is_some_and(|&last| (last + 1) * 3 <= words.len()) {
            fits += 1;
        }
        for cf in &flow {
            control.add(cf.name());
        }
        // Each instruction once, as the last exec reaching it decodes it, in first-seen order.
        let mut seen: Vec<(usize, Instruction)> = Vec::new();
        for (index, op) in instructions(&words, &flow) {
            match seen.iter_mut().find(|(i, _)| *i == index) {
                Some(slot) => slot.1 = op,
                None => seen.push((index, op)),
            }
        }
        for (_, op) in &seen {
            match op {
                Instruction::Fetch(f) => {
                    fetch.add(f.name());
                    if f.opcode() == 1 {
                        features.add(format!("tfetch {}", dimension(f.texture_dimension())));
                    }
                }
                Instruction::Alu(a) => {
                    if a.writes_vector() {
                        vector.add(a.vector_name());
                    }
                    if a.writes_scalar() {
                        scalar.add(a.scalar_name());
                    }
                    if a.is_predicated() {
                        features.add("predicated ALU");
                    }
                    if a.is_export() {
                        features.add("export");
                    }
                    if a.vector_clamp() || a.scalar_clamp() {
                        features.add("clamp");
                    }
                    if a.const_address_relative() {
                        features.add("aL-relative constant");
                    }
                    // On an export, scalar_dest_rel is not relative addressing: it says the
                    // components neither half writes take literal zero.
                    if !a.is_export() && (a.vector_dest_relative() || a.scalar_dest_relative()) {
                        features.add("relative destination");
                    }
                    if a.is_export() && a.scalar_dest_relative() {
                        features.add("export writes literal zero");
                    }
                }
            }
        }
    }
    println!(
        "{ok} of {} decode to terminated control flow; {fits} have every exec landing inside the program\n",
        files.len()
    );
    for (title, counter, total) in [
        ("control flow", &control, CF_NAMES.len()),
        ("vector ALU", &vector, 30),
        ("scalar ALU", &scalar, SCALAR_COUNT),
        ("fetch", &fetch, FETCH_COUNT),
    ] {
        println!("{title}: {} of {total} opcodes used", counter.0.len());
        for (name, n) in counter.most_common() {
            println!("    {n:8}  {name}");
        }
        println!();
    }
    if !features.0.is_empty() {
        println!("features");
        for (name, n) in features.most_common() {
            println!("    {n:8}  {name}");
        }
    }
    Ok(())
}

// ---- the fastfiles -------------------------------------------------------------------
//
// A fastfile is IWffu100 and one zlib stream. Compiled shaders sit in Microsoft's shader
// containers, tagged 0x102A1100 (pixel) and 0x102A1101 (vertex): the constant table
// inside confirms which, the opposite way round from what the numbering suggests. The
// container holds the constant table, the debug record and the name, not the program:
// D3D9's shader constructor (sub_820B8B90) copies container[+4] bytes of container, then
// container[+8] bytes of program from past it. Between them lies the rest of the IW4
// asset, pointer placeholders and the name, of no fixed length, and the zone is packed
// without alignment, so a program can start at any byte. So the extractor searches past
// the container for a blob of exactly the stated length that decodes as a program and
// whose every vertex fetch names a vertex format the hardware defines. Without that last
// condition the yield is 51%, about a third of it the wrong window (once "vertex format 0"
// in 70 shaders); with it, 99%. Scanning a zone for anything that decodes, with no length,
// finds a false program every 36 KB of texture data.

// Every vertex format the hardware defines. Xenia takes kUndefined (0) as unhandled.
const VERTEX_FORMATS: [u32; 15] = [6, 7, 16, 17, 25, 26, 31, 32, 33, 34, 35, 36, 37, 38, 57];
// Temporaries a real program uses; the field holds 8 bits.
const MAX_REG: u32 = 64;
const MAX_CONTAINER: u32 = 0x20000;
// How far past its container a program may lie.
const SEARCH_LIMIT: usize = 0x10000;

fn zone(path: &Path) -> Vec<u8> {
    let Ok(data) = fs::read(path) else { return Vec::new() };
    let Some(start) = data.windows(2).position(|w| w == [0x78, 0xDA]) else { return Vec::new() };
    match mw2_install::inflate::unzlib(&data[start..], usize::MAX) {
        Some(zone) => zone,
        None => {
            eprintln!("  {}: not a whole zlib stream", path.file_name().unwrap_or_default().to_string_lossy());
            Vec::new()
        }
    }
}

// An ALU instruction a real program could hold.
fn sane_alu(op: &Alu) -> bool {
    vector_name(op.vector_opcode()).is_some()
        && scalar_name(op.scalar_opcode()).is_some()
        && (1..=3).all(|i| !op.src_is_temp(i) || op.src_reg(i) < MAX_REG)
        && (op.is_export() || (op.vector_dest() < MAX_REG && op.scalar_dest() < MAX_REG))
}

// A fetch instruction a real program could hold: only a full vertex fetch names a format.
fn sane_fetch(w: [u32; 3]) -> bool {
    let op = Fetch(w);
    fetch_name(op.opcode()).is_some()
        && (op.opcode() != 0 || (w[1] >> 30) & 1 != 0 || VERTEX_FORMATS.contains(&((w[1] >> 16) & 0x3F)))
}

// Exactly one well-formed program. Every 4-bit control flow opcode is defined, so the
// instructions it points at are decoded too, and every opcode, register and vertex
// format in them must be one a real program could name.
fn decodes(code: &[u8]) -> bool {
    if code.len() < 12 || !code.len().is_multiple_of(4) {
        return false;
    }
    let words = words_of(code);
    let (flow, terminated) = control_flow(&words);
    if !plausible(&flow, terminated) {
        return false;
    }
    for cf in flow.iter().filter(|cf| cf.is_exec()) {
        for n in 0..cf.count() {
            let index = cf.address() + n;
            let Some(w) = words.get(index * 3..index * 3 + 3) else { return false };
            let w = [w[0], w[1], w[2]];
            if !(if cf.is_fetch(n) { sane_fetch(w) } else { sane_alu(&Alu(w)) }) {
                return false;
            }
        }
    }
    true
}

// Every plausible container header in a zone, in order: (where, tag, size, program length).
fn containers(raw: &[u8]) -> Vec<(usize, u32, usize, usize)> {
    let be = |at: usize| u32::from_be_bytes([raw[at], raw[at + 1], raw[at + 2], raw[at + 3]]);
    let mut found = Vec::new();
    for i in 0..raw.len().saturating_sub(2) {
        if raw[i..i + 3] != [0x10, 0x2A, 0x11] || i + 12 > raw.len() {
            continue;
        }
        let (tag, size, program) = (be(i), be(i + 4), be(i + 8));
        if !matches!(tag, 0x102A_1100 | 0x102A_1101)
            || !(32..=MAX_CONTAINER).contains(&size)
            || i + size as usize > raw.len()
            || !(12..=MAX_CONTAINER).contains(&program)
            || program % 4 != 0
        {
            continue;
        }
        found.push((i, tag, size as usize, program as usize));
    }
    found
}

// The program of exactly `length` bytes starting between `start` and `stop`.
fn program_for(raw: &[u8], start: usize, length: usize, stop: usize) -> Option<&[u8]> {
    (start..stop.min(raw.len().saturating_sub(length))).map(|p| &raw[p..p + length]).find(|code| decodes(code))
}

fn extract(out: &Path, files: &[PathBuf]) -> Result {
    fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut seen = HashSet::new();
    let (mut vertex, mut pixel, mut scanned, mut recovered) = (0, 0, 0, 0);
    for path in files {
        let raw = zone(path);
        if raw.is_empty() {
            continue;
        }
        let spots = containers(&raw);
        let mut hits = 0;
        for (k, &(i, tag, size, length)) in spots.iter().enumerate() {
            // A program lies between its own container and the next one.
            let next = spots.get(k + 1).map_or(raw.len(), |s| s.0);
            let Some(code) = program_for(&raw, i + size, length, next.min(i + size + SEARCH_LIMIT)) else { continue };
            hits += 1;
            let digest = sha1(code)[..16].to_string();
            if !seen.insert(digest.clone()) {
                continue;
            }
            let kind = if tag == 0x102A_1100 { "pixel" } else { "vertex" };
            if tag == 0x102A_1100 {
                pixel += 1;
            } else {
                vertex += 1;
            }
            let file = out.join(format!("{kind}_{digest}.ucode"));
            fs::write(&file, code).map_err(|e| format!("{}: {e}", file.display()))?;
        }
        scanned += spots.len();
        recovered += hits;
        println!(
            "{:28} {:7} KB zone, {:5} containers, {hits:5} programs",
            path.file_name().unwrap_or_default().to_string_lossy(),
            raw.len() / 1024,
            spots.len()
        );
    }
    println!("\n{recovered} of {scanned} containers yielded a program ({}%)", 100 * recovered / scanned.max(1));
    println!("{} distinct -> {}  ({vertex} vertex, {pixel} pixel)", seen.len(), out.display());
    Ok(())
}

// SHA-1 (FIPS 180-4) as hex: the name a program is written under.
fn sha1(data: &[u8]) -> String {
    let mut h: [u32; 5] = [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0];
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend((data.len() as u64 * 8).to_be_bytes());
    for block in message.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (t, word) in block.chunks_exact(4).enumerate() {
            w[t] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for t in 16..80 {
            w[t] = (w[t - 3] ^ w[t - 8] ^ w[t - 14] ^ w[t - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (t, &word) in w.iter().enumerate() {
            let (f, k) = match t {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let next = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(word);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, next);
        }
        for (h, v) in h.iter_mut().zip([a, b, c, d, e]) {
            *h = h.wrapping_add(v);
        }
    }
    let mut out = String::new();
    for v in h {
        write!(out, "{v:08x}").unwrap();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_of_known_messages() {
        assert_eq!(sha1(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(sha1(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(sha1(&[b'a'; 1000]), "291e9a6c66994949b57ba5e650361e98fc36b1ba");
    }

    #[test]
    fn operand_counts() {
        assert_eq!(vector_operands(11), 3); // mad
        assert_eq!(vector_operands(8), 1); // frc
        assert_eq!(vector_operands(0), 2); // add
        assert_eq!(scalar_operands(33), 0); // setp_clr
        assert_eq!(scalar_operands(44), 2); // addsc0
        assert!(scalar_name(41).is_none());
    }
}
