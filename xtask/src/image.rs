// cargo xtask image <question>: questions about a title's flat guest image (mw2/default.pe,
// default_mp.pe), its XEX and its recompiled Rust. The image is the XEX's PE laid out flat
// from 0x82000000, so an address's file offset is the address less that base; .pdata gives
// every function with a frame its start and size, and leaf functions have none.

use crate::{Title, root};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::process::ExitCode;

type Result<T = ()> = std::result::Result<T, String>;

const USAGE: &str = "\
cargo xtask image <question> [--title sp|mp] [--tu0]   (the campaign's TU6 image by default)

  info                       where the title's files are, its code and .pdata's count
  xex [file]                 an XEX2's headers (the title's by default)
  funcs <lo> <hi>            the functions .pdata places in [lo, hi), with their callers' count
  callers <function>         the functions that bl to it
  callees <function>         the functions it bl's to, with their callers' count
  cross <lo> <hi>            the functions in [lo, hi) called from outside it, most called first
  xref <lo> <hi>             the code that makes an address in [lo, hi) by lis and addi or a load/store
  strings <lo> <hi>          the strings the code in [lo, hi) makes the address of by lis and addi
  asm <function>             one function's PowerPC instructions, from the recompiled Rust's comments
  twin <function>... [--reverse] [--words n]
                             the other executable's copy of a campaign function (of a
                             multiplayer one with --reverse), found by its code with what the
                             linker fills in masked out; 24 words by default
  twin --table [--reverse]   every function src/title.toml names
  bounds <recompiler log> [switch tables]
                             function extents for the jump tables the recompiler could not
                             place (its \"ERROR: Switch case at\" lines), as config/MW2*.toml lists them

A function is an address (hex, 0x optional) or a name from the title's symbol map
(config/mw2_symbols.txt, config/mw2mp_symbols.txt).";

const BASE: u32 = 0x8200_0000;

pub fn main(args: Vec<String>) -> ExitCode {
    let result = (|| {
        std::env::set_current_dir(root()).map_err(|e| format!("{}: {e}", root().display()))?;
        question(args)
    })();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
    }
}

struct Options {
    title: String,
    tu0: bool,
    reverse: bool,
    table: bool,
    words: usize,
    positional: Vec<String>,
}

fn options(args: &[String]) -> Result<Options> {
    let mut options =
        Options { title: "sp".into(), tu0: false, reverse: false, table: false, words: 24, positional: Vec::new() };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().cloned().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--title" => {
                options.title = value()?;
                if options.title != "sp" && options.title != "mp" {
                    return Err("--title: sp or mp".into());
                }
            }
            "--tu0" => options.tu0 = true,
            "--reverse" => options.reverse = true,
            "--table" => options.table = true,
            "--words" => options.words = value()?.parse().map_err(|_| "--words: a number".to_string())?,
            _ if arg.starts_with("--") => return Err(format!("{arg}: no such option\n\n{USAGE}")),
            _ => options.positional.push(arg.clone()),
        }
    }
    Ok(options)
}

fn question(args: Vec<String>) -> Result {
    let Some(what) = args.first() else {
        println!("{USAGE}");
        return Ok(());
    };
    let options = options(&args[1..])?;
    let title = Title::of(&options.title, options.tu0);
    let at = |i: usize| {
        options.positional.get(i).map(String::as_str).ok_or_else(|| format!("{what}: too few arguments\n\n{USAGE}"))
    };
    match what.as_str() {
        "info" => info(&title),
        "xex" => xex(&options.positional.first().cloned().unwrap_or_else(|| format!("{}/{}", title.folder, title.xex))),
        "funcs" | "callers" | "callees" | "cross" => {
            let image = Image::load(&title)?;
            let calls = Calls::of(&image);
            match what.as_str() {
                "funcs" => {
                    let (lo, hi) = (hex(at(0)?)?, hex(at(1)?)?);
                    if lo > hi {
                        return Err(format!("funcs: {lo:08X} is past {hi:08X}"));
                    }
                    for (&start, &size) in image.functions.range(lo..hi) {
                        println!(
                            "0x{start:08X}  size 0x{size:X}  {} callers  {}",
                            calls.callers_of(start).len(),
                            image.symbols.label(start)
                        );
                    }
                }
                "callers" => {
                    for caller in calls.callers_of(image.symbols.function(at(0)?)?) {
                        println!("0x{caller:08X}  {}", image.symbols.label(*caller));
                    }
                }
                "callees" => {
                    let caller = image.symbols.function(at(0)?)?;
                    for &callee in calls.callees.get(&caller).into_iter().flatten() {
                        println!(
                            "0x{callee:08X}  ({} callers)  {}",
                            calls.callers_of(callee).len(),
                            image.symbols.label(callee)
                        );
                    }
                }
                _ => cross(&image, &calls, hex(at(0)?)?, hex(at(1)?)?),
            }
            Ok(())
        }
        "xref" => xref(&Image::load(&title)?, hex(at(0)?)?, hex(at(1)?)?),
        "strings" => strings(&Image::load(&title)?, hex(at(0)?)?, hex(at(1)?)?),
        "asm" => asm(&title, at(0)?),
        "twin" => twin(&options),
        "bounds" => {
            let tables = options.positional.get(1).cloned().unwrap_or_else(|| title.tables.clone());
            bounds(&Image::load(&title)?, &read(&tables)?, &read(at(0)?)?)
        }
        _ => Err(format!("{what}: no such question\n\n{USAGE}")),
    }
}

fn read(path: &str) -> Result<String> {
    fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))
}

fn hex(text: &str) -> Result<u32> {
    let digits = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")).unwrap_or(text);
    u32::from_str_radix(digits, 16).map_err(|_| format!("{text}: not a hex address"))
}

fn symbols_path(title: &Title) -> String {
    let name = if title.name == "mp" { "mw2mp_symbols" } else { "mw2_symbols" };
    if title.version == "tu6" { format!("config/{name}.txt") } else { format!("config/{name}.{}.txt", title.version) }
}

// The title's symbol map: `ADDR  name` a line (ADDR hex, 0x optional, `=` taken as a
// space), # comments. Names are an analyst's, keyed by address as the generated code is.
#[derive(Default)]
struct Symbols {
    // In the file's order, for a name's lookup; a later line of one address wins its label.
    entries: Vec<(u32, String)>,
    names: HashMap<u32, String>,
}

impl Symbols {
    fn parse(text: &str) -> Symbols {
        let mut symbols = Symbols::default();
        for line in text.lines() {
            let line = line.split('#').next().unwrap().replace('=', " ");
            let mut parts = line.split_whitespace();
            let (Some(address), Some(name)) = (parts.next(), parts.next()) else { continue };
            let Ok(address) = hex(address) else { continue };
            symbols.entries.push((address, name.to_string()));
            symbols.names.insert(address, name.to_string());
        }
        symbols
    }

    fn load(title: &Title) -> Symbols {
        // No map, no names.
        fs::read_to_string(symbols_path(title)).map(|text| Symbols::parse(&text)).unwrap_or_default()
    }

    // sub_XXXXXXXX, and its name after it when the map has one: how a function is printed.
    fn label(&self, address: u32) -> String {
        match self.names.get(&address) {
            Some(name) => format!("sub_{address:08X} ({name})"),
            None => format!("sub_{address:08X}"),
        }
    }

    // An address of six to eight hex digits, or a name, its case ignored.
    fn function(&self, text: &str) -> Result<u32> {
        let digits = text.strip_prefix("0x").unwrap_or(text);
        if (6..=8).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_hexdigit()) {
            return hex(digits);
        }
        let named = self.entries.iter().find(|(_, name)| name.eq_ignore_ascii_case(text));
        named.map(|(address, _)| *address).ok_or(format!("{text}: neither an address nor a name in the symbol map"))
    }
}

struct Image {
    bytes: Vec<u8>,
    // .text's address and size.
    text: (u32, u32),
    // start -> size, from .pdata.
    functions: BTreeMap<u32, u32>,
    symbols: Symbols,
}

impl Image {
    fn load(title: &Title) -> Result<Image> {
        let path = format!("{}/{}", title.folder, title.pe);
        let bytes = fs::read(&path).map_err(|e| format!("{path}: {e} (cargo xtask build makes it)"))?;
        Image::of(bytes, Symbols::load(title)).map_err(|e| format!("{path}: {e}"))
    }

    fn of(bytes: Vec<u8>, symbols: Symbols) -> Result<Image> {
        let sections = sections(&bytes)?;
        let text = *sections.get(".text").ok_or("no .text")?;
        let functions = functions(&bytes, *sections.get(".pdata").ok_or("no .pdata")?);
        Ok(Image { bytes, text, functions, symbols })
    }

    // The big-endian word at a guest address, 0 outside the image.
    fn word(&self, address: u32) -> u32 {
        word_at(&self.bytes, address.wrapping_sub(BASE) as usize)
    }

    // The function .pdata places the address in.
    fn owner(&self, address: u32) -> Option<u32> {
        let (&start, &size) = self.functions.range(..=address).next_back()?;
        (address < start + size).then_some(start)
    }

    fn code(&self) -> impl Iterator<Item = u32> {
        (self.text.0..self.text.0 + self.text.1).step_by(4)
    }
}

fn word_at(bytes: &[u8], offset: usize) -> u32 {
    bytes.get(offset..offset + 4).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn le16(bytes: &[u8], offset: usize) -> Result<usize> {
    let b = bytes.get(offset..offset + 2).ok_or("the PE headers run past the file")?;
    Ok(u16::from_le_bytes([b[0], b[1]]) as usize)
}

fn le32(bytes: &[u8], offset: usize) -> Result<u32> {
    let b = bytes.get(offset..offset + 4).ok_or("the PE headers run past the file")?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

// name -> (guest address, size), from the PE section table. The executables lay their
// sections out differently, so this is read rather than written down.
fn sections(bytes: &[u8]) -> Result<HashMap<String, (u32, u32)>> {
    let pe = le32(bytes, 0x3C)? as usize;
    let count = le16(bytes, pe + 6)?;
    let optional = le16(bytes, pe + 20)?;
    let mut out = HashMap::new();
    for i in 0..count {
        let at = pe + 24 + optional + i * 40;
        let name = bytes.get(at..at + 8).ok_or("the section table runs past the file")?;
        let name = String::from_utf8_lossy(name).trim_end_matches('\0').to_string();
        out.insert(name, (BASE + le32(bytes, at + 12)?, le32(bytes, at + 8)?));
    }
    Ok(out)
}

// .pdata's entries: the start, and the length in words in bits 8-29 of the second word.
// A zero start ends the table.
fn functions(bytes: &[u8], (address, size): (u32, u32)) -> BTreeMap<u32, u32> {
    let at = (address - BASE) as usize;
    let mut out = BTreeMap::new();
    for i in 0..size as usize / 8 {
        let start = word_at(bytes, at + i * 8);
        if start == 0 {
            break;
        }
        out.insert(start, ((word_at(bytes, at + i * 8 + 4) >> 8) & 0x3F_FFFF) * 4);
    }
    out
}

// A branch's target: b/bl's 24-bit displacement, from the branch or, with AA, from 0.
fn branch_target(address: u32, x: u32) -> u32 {
    let mut d = (x & 0x03FF_FFFC) as i32;
    if d & 0x0200_0000 != 0 {
        d -= 0x0400_0000;
    }
    if x & 2 != 0 { d as u32 } else { address.wrapping_add(d as u32) }
}

fn is_bl(x: u32) -> bool {
    x >> 26 == 18 && x & 1 != 0
}

fn signed16(x: u32) -> u32 {
    x as u16 as i16 as i32 as u32
}

struct Calls {
    callers: HashMap<u32, BTreeSet<u32>>,
    callees: HashMap<u32, BTreeSet<u32>>,
}

impl Calls {
    // Every relative bl in .text, from the function holding it.
    fn of(image: &Image) -> Calls {
        let mut calls = Calls { callers: HashMap::new(), callees: HashMap::new() };
        for a in image.code() {
            let x = image.word(a);
            if !is_bl(x) || x & 2 != 0 {
                continue;
            }
            let Some(caller) = image.owner(a) else { continue };
            let target = branch_target(a, x);
            calls.callers.entry(target).or_default().insert(caller);
            calls.callees.entry(caller).or_default().insert(target);
        }
        calls
    }

    fn callers_of(&self, address: u32) -> Vec<&u32> {
        self.callers.get(&address).into_iter().flatten().collect()
    }
}

fn cross(image: &Image, calls: &Calls, lo: u32, hi: u32) {
    let mut rows: Vec<(usize, u32)> = calls
        .callers
        .iter()
        .filter(|(target, _)| (lo..hi).contains(*target))
        .map(|(&target, callers)| (callers.iter().filter(|c| !(lo..hi).contains(*c)).count(), target))
        .filter(|&(outside, _)| outside > 0)
        .collect();
    rows.sort_by(|a, b| b.cmp(a));
    println!("{} entry points into [{lo:08X},{hi:08X}) from outside", rows.len());
    for (outside, target) in rows {
        println!("0x{target:08X}  {outside} external callers  {}", image.symbols.label(target));
    }
}

// What a lis at `a` goes on to address: the first of the next nine instructions that adds
// to the register it loaded (addi), or, with `loads`, takes a displacement from it (a
// load or store); a lis into the same register ends the search.
fn lis_target(image: &Image, a: u32, loads: bool) -> Option<u32> {
    let x = image.word(a);
    if x >> 26 != 15 {
        return None;
    }
    let register = (x >> 21) & 31;
    let high = (x & 0xFFFF) << 16;
    for j in 1..10 {
        let y = image.word(a + 4 * j);
        let op = y >> 26;
        let base = (y >> 16) & 31;
        // addi; lwz, stw, lhz, sth, lbz, stb and their update forms.
        if base == register && (op == 14 || loads && matches!(op, 32 | 36 | 40 | 44 | 37 | 45 | 34 | 38)) {
            return Some(high.wrapping_add(signed16(y & 0xFFFF)));
        }
        if op == 15 && (y >> 21) & 31 == register {
            return None;
        }
    }
    None
}

fn xref(image: &Image, lo: u32, hi: u32) -> Result {
    let mut found: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for a in (image.text.0..image.text.0 + image.text.1 - 8).step_by(4) {
        if let Some(value) = lis_target(image, a, true).filter(|v| (lo..hi).contains(v)) {
            found.entry(value).or_default().push(a);
        }
    }
    for (value, sites) in found {
        println!("0x{value:08X}:");
        for site in sites {
            let owner = image.owner(site).map_or("(leaf/unknown)".to_string(), |o| image.symbols.label(o));
            println!("    site 0x{site:08X}  in function {owner}");
        }
    }
    Ok(())
}

// The string at a guest address: at least three bytes before a zero within 200, each
// printable ASCII, a tab or a line break.
fn string_at(image: &Image, address: u32) -> Option<String> {
    let at = address.checked_sub(BASE)? as usize;
    let window = image.bytes.get(at..(at + 200).min(image.bytes.len()))?;
    let text = &window[..window.iter().position(|&b| b == 0)?];
    let printable = text.iter().all(|&c| (32..127).contains(&c) || matches!(c, 9 | 10 | 13));
    (text.len() >= 3 && printable).then(|| String::from_utf8_lossy(text).into_owned())
}

// A string quoted as Python's repr quotes it: single quotes unless it holds one and no double.
pub fn quoted(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') { '"' } else { '\'' };
    let mut out = String::from(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn strings(image: &Image, lo: u32, hi: u32) -> Result {
    let mut seen: HashMap<String, u32> = HashMap::new();
    let mut order = Vec::new();
    for a in (lo..hi).step_by(4) {
        let Some(text) = lis_target(image, a, false).and_then(|v| string_at(image, v)) else { continue };
        if !seen.contains_key(&text) {
            seen.insert(text.clone(), a);
            order.push((a, text));
        }
    }
    order.sort_by_key(|(a, _)| *a);
    for (a, text) in order {
        println!("0x{a:08X}  {}", quoted(&text));
    }
    Ok(())
}

fn info(title: &Title) -> Result {
    let image = Image::load(title)?;
    println!("title {}: {}/{}/{}", title.name, root().display(), title.folder, title.pe);
    println!(
        "  code {:08X} +{:X}, {} functions in .pdata, recompiled output in {}/{}_rs",
        image.text.0,
        image.text.1,
        image.functions.len(),
        root().display(),
        title.ppc
    );
    Ok(())
}

// One recompiled function's PowerPC instructions: XenonRecomp writes each as a comment
// above its Rust. An address in them the symbol map names gets <its name> after it.
fn asm(title: &Title, function: &str) -> Result {
    let symbols = Symbols::load(title);
    let address = symbols.function(function)?;
    let tree = format!("{}_rs/chunks", title.ppc);
    let opening = format!("fn __imp__sub_{address:08X}(");
    let mut files = Vec::new();
    for chunk in fs::read_dir(&tree).map_err(|e| format!("{tree}: {e} (cargo xtask build makes it)"))? {
        let src = chunk.map_err(|e| e.to_string())?.path().join("src");
        for file in fs::read_dir(&src).into_iter().flatten().flatten() {
            if file.path().extension().is_some_and(|e| e == "rs") {
                files.push(file.path());
            }
        }
    }
    files.sort();
    for path in files {
        let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let Some(at) = text.find(&opening) else { continue };
        println!("## {}  ({})", symbols.label(address), path.strip_prefix(root()).unwrap_or(&path).display());
        let body = text[at..].lines().skip(1).take_while(|l| !l.starts_with("pub ") && !l.starts_with("#["));
        for line in body {
            let Some(instruction) = line.trim_start_matches('\t').strip_prefix("// ") else { continue };
            if line.starts_with('\t') {
                println!("    {}", named(&symbols, instruction));
            }
        }
        return Ok(());
    }
    Err(format!("no function sub_{address:08X} in {tree}"))
}

// Each 0x<hex> in a line, followed by <name> where the symbol map has one.
fn named(symbols: &Symbols, line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(at) = rest.find("0x").or_else(|| rest.find("0X")) {
        let digits = rest[at + 2..].bytes().take_while(u8::is_ascii_hexdigit).count();
        out.push_str(&rest[..at + 2 + digits]);
        // No digits: from_str_radix refuses the empty string.
        if let Some(name) =
            u32::from_str_radix(&rest[at + 2..at + 2 + digits], 16).ok().and_then(|a| symbols.names.get(&a))
        {
            out.push_str(&format!(" <{name}>"));
        }
        rest = &rest[at + 2 + digits..];
    }
    out + rest
}

// The campaign and the multiplayer are one engine built twice: a function is in both,
// with the same instructions but for what the linker filled in, branch displacements and
// the halves of absolute addresses. Those masked out, a function's first words find its twin.
fn mask(x: u32) -> u32 {
    match x >> 26 {
        // b, bc: the opcode and the AA and LK bits.
        16 | 18 => x & 0xFC00_0003,
        // lis, addi, addis, loads and stores with a displacement, D-form arithmetic and logic.
        7 | 8 | 10..=15 | 24..=29 | 32..=55 | 58 | 62 => x & 0xFFFF_0000,
        _ => x,
    }
}

struct Masked {
    words: Vec<u32>,
    first: HashMap<u32, Vec<usize>>,
    sizes: BTreeMap<u32, u32>,
}

impl Masked {
    fn of(title: &Title) -> Result<Masked> {
        let path = format!("{}/{}", title.folder, title.pe);
        let bytes = fs::read(&path).map_err(|e| format!("{path}: {e} (cargo xtask build makes it)"))?;
        let sections = sections(&bytes).map_err(|e| format!("{path}: {e}"))?;
        let sizes = functions(&bytes, *sections.get(".pdata").ok_or(format!("{path}: no .pdata"))?);
        let words: Vec<u32> = (0..bytes.len().saturating_sub(3)).step_by(4).map(|i| mask(word_at(&bytes, i))).collect();
        let mut first: HashMap<u32, Vec<usize>> = HashMap::new();
        for (i, &w) in words.iter().enumerate() {
            first.entry(w).or_default().push(i);
        }
        Ok(Masked { words, first, sizes })
    }

    fn signature(&self, address: u32, n: usize) -> &[u32] {
        let i = (address.wrapping_sub(BASE) / 4) as usize;
        self.words.get(i..(i + n).min(self.words.len())).unwrap_or(&[])
    }

    fn find(&self, signature: &[u32]) -> Vec<u32> {
        let Some(head) = signature.first() else { return Vec::new() };
        let n = signature.len();
        let starts = self.first.get(head).map(Vec::as_slice).unwrap_or(&[]);
        starts.iter().filter(|&&i| self.words.get(i..i + n) == Some(signature)).map(|&i| BASE + 4 * i as u32).collect()
    }

    fn size(&self, address: u32) -> String {
        self.sizes.get(&address).map_or("-".into(), u32::to_string)
    }
}

fn twin(options: &Options) -> Result {
    let (from, to) = if options.reverse { ("mp", "sp") } else { ("sp", "mp") };
    let from_title = Title::of(from, options.tu0);
    let functions: Vec<(String, u32)> = if options.table {
        let text = read("src/title.toml")?;
        let tables = crate::title_table::tables(&text)?;
        let name = format!("{from}.{}", from_title.version);
        let table = tables.iter().find(|t| t.name == name).ok_or(format!("src/title.toml: no [{name}]"))?;
        table
            .entries
            .iter()
            .filter_map(|(name, entry)| match entry {
                crate::title_table::Entry::Function(digits) => Some((name.to_string(), hex(digits).ok()?)),
                _ => None,
            })
            .collect()
    } else {
        let symbols = Symbols::load(&from_title);
        let mut out = Vec::new();
        for arg in &options.positional {
            let address = symbols.function(arg)?;
            out.push((format!("{address:08X}"), address));
        }
        out
    };
    if functions.is_empty() {
        return Err(format!("twin: name a function, or --table\n\n{USAGE}"));
    }
    let (a, b) = (Masked::of(&from_title)?, Masked::of(&Title::of(to, options.tu0))?);
    for (name, address) in functions {
        let size = a.sizes.get(&address).copied().filter(|&s| s != 0);
        let n = size.map_or(options.words, |size| (size as usize / 4).min(options.words).max(4));
        let hits = b.find(a.signature(address, n));
        let found = hits.iter().map(|&h| format!("{h:08X} ({} bytes)", b.size(h))).collect::<Vec<_>>().join(", ");
        let found = if found.is_empty() { "no match".to_string() } else { found };
        let note = match (hits.as_slice(), size) {
            ([one], Some(size)) if b.sizes.get(one).is_some_and(|&s| s != size) => "   size differs",
            (hits, _) if hits.len() > 1 => "   ambiguous: try --words",
            _ => "",
        };
        let size = size.map_or("-".into(), |s| s.to_string());
        println!("{name:28} {from} {address:08X} ({size} bytes) -> {to} {found}{note}");
    }
    Ok(())
}

// A switch table as config/mw2*_switch_tables.toml writes it: base = 0x.., default = 0x..,
// and its labels one a line, "    0x...,".
fn switch_tables(text: &str) -> BTreeMap<u32, (Vec<u32>, u32)> {
    let field = |block: &str, key: &str| {
        let at = block.find(key)? + key.len();
        let digits: String =
            block[at..].chars().take_while(|c| c.is_ascii_digit() || ('A'..='F').contains(c)).collect();
        u32::from_str_radix(&digits, 16).ok()
    };
    let mut tables = BTreeMap::new();
    for block in text.split("[[switch]]").skip(1) {
        let (Some(base), Some(default)) = (field(block, "base = 0x"), field(block, "default = 0x")) else { continue };
        let labels = block
            .lines()
            .filter_map(|l| l.strip_prefix("    0x")?.strip_suffix(','))
            .filter(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit() || ('A'..='F').contains(&c)))
            .filter_map(|d| u32::from_str_radix(d, 16).ok())
            .collect();
        tables.insert(base, (labels, default));
    }
    tables
}

// A leaf function holding a jump table may have cases beyond the extent the recompiler
// found for it, and the recompiler says so. Function starts are .pdata's, every bl's target
// in .text, and each word after a run of zero padding; such a function runs from the
// greatest start at or before its bctr to the first start after its highest case label,
// less the padding before it.
fn bounds(image: &Image, tables_text: &str, log: &str) -> Result {
    let mut starts: BTreeSet<u32> = image.functions.keys().copied().collect();
    let (text_start, text_end) = (image.text.0, image.text.0 + image.text.1);
    let mut padding = false;
    for a in image.code() {
        let x = image.word(a);
        if is_bl(x) {
            let target = branch_target(a, x);
            if (text_start..text_end).contains(&target) {
                starts.insert(target);
            }
        }
        if padding && x != 0 {
            starts.insert(a);
        }
        padding = x == 0;
    }
    let starts: Vec<u32> = starts.into_iter().collect();
    let tables = switch_tables(tables_text);
    let bad: BTreeSet<u32> = log
        .lines()
        .filter_map(|l| l.strip_prefix("ERROR: Switch case at ")?.split_once(' '))
        .filter(|(d, _)| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit() || ('A'..='F').contains(&c)))
        .filter_map(|(d, _)| u32::from_str_radix(d, 16).ok())
        .collect();
    let mut best: BTreeMap<u32, u32> = BTreeMap::new();
    for bctr in bad {
        let mut base = bctr.wrapping_sub(0x14);
        if !tables.contains_key(&base) {
            let Some(&near) = tables.keys().filter(|&&b| b < bctr && bctr - b <= 0x30).max() else {
                println!("  !! no table for bctr 0x{bctr:08X}");
                continue;
            };
            base = near;
        }
        let (labels, default) = &tables[&base];
        let targets: Vec<u32> = labels.iter().chain([default]).copied().filter(|&t| t != 0).collect();
        let (Some(&low), Some(&high)) = (targets.iter().min(), targets.iter().max()) else { continue };
        let start = starts[starts.partition_point(|&s| s <= bctr).checked_sub(1).unwrap_or(starts.len() - 1)];
        let next = starts.partition_point(|&s| s <= high);
        let mut end = starts.get(next).copied().unwrap_or(high + 0x100);
        while end - 4 > high && image.word(end - 4) == 0 {
            end -= 4;
        }
        if low < start || high >= end {
            println!(
                "  !! could not bracket bctr 0x{bctr:08X} (start 0x{start:08X} end 0x{end:08X} targets 0x{low:08X}..0x{high:08X})"
            );
            continue;
        }
        let e = best.entry(start).or_insert(0);
        *e = (*e).max(end);
    }
    println!("=== derived boundaries ===");
    for (&s, &e) in &best {
        let absorbed = starts.iter().filter(|&&x| s < x && x < e).count();
        println!("  0x{s:08X}..0x{e:08X} size 0x{:X}   interior starts absorbed: {absorbed}", e - s);
    }
    println!("\n=== TOML ===");
    for (&s, &e) in &best {
        println!("    {{ address = 0x{s:08X}, size = 0x{:X} }},", e - s);
    }
    Ok(())
}

fn header_name(key: u32) -> &'static str {
    match key {
        0x0000_02FF => "RESOURCE_INFO",
        0x0000_03FF => "FILE_FORMAT_INFO",
        0x0000_04FF => "BASE_REFERENCE",
        0x0000_05FF => "DELTA_PATCH_DESCRIPTOR",
        0x0000_80FF => "BOUNDING_PATH",
        0x0000_8105 => "DEVICE_ID",
        0x0001_0001 => "ORIGINAL_BASE_ADDRESS",
        0x0001_0100 => "ENTRY_POINT",
        0x0001_0201 => "IMAGE_BASE_ADDRESS",
        0x0001_03FF => "IMPORT_LIBRARIES",
        0x0001_8002 => "CHECKSUM_TIMESTAMP",
        0x0001_8102 => "ENABLED_FOR_CALLCAP",
        0x0001_8200 => "ENABLED_FOR_FASTCAP",
        0x0001_83FF => "ORIGINAL_PE_NAME",
        0x0002_00FF => "STATIC_LIBRARIES",
        0x0002_0104 => "TLS_INFO",
        0x0002_0200 => "DEFAULT_STACK_SIZE",
        0x0002_0301 => "DEFAULT_FS_CACHE_SIZE",
        0x0002_0401 => "DEFAULT_HEAP_SIZE",
        0x0002_8002 => "PAGE_HEAP_SIZE_FLAGS",
        0x0003_0000 => "SYSTEM_FLAGS",
        0x0004_0006 => "EXECUTION_INFO",
        0x0004_0201 => "TITLE_WORKSPACE_SIZE",
        0x0004_0310 => "GAME_RATINGS",
        0x0004_0404 => "LAN_KEY",
        0x0004_05FF => "XBOX360_LOGO",
        0x0004_06FF => "MULTIDISC_MEDIA_IDS",
        0x0004_07FF => "ALTERNATE_TITLE_IDS",
        0x0004_0801 => "ADDITIONAL_TITLE_MEM",
        0x00E1_0402 => "EXPORTS_BY_NAME",
        _ => "?",
    }
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| b as char).collect()
}

fn hexes(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// An XEX2's headers: its optional headers, the security info, the file format, the
// execution info, the original PE name, the static and the import libraries.
fn xex(path: &str) -> Result {
    let d = fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    if !d.starts_with(b"XEX2") {
        return Err(format!("{path}: not an XEX2"));
    }
    let u32_ = |o: usize| word_at(&d, o);
    let u16_ = |o: usize| d.get(o..o + 2).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]));
    let zstr = |o: usize, end: usize| {
        let text = d.get(o..end.min(d.len())).unwrap_or(&[]);
        latin1(text.split(|&b| b == 0).next().unwrap_or(&[]))
    };
    let (flags, pe, security, count) = (u32_(4), u32_(8), u32_(16), u32_(20));
    println!("module_flags     0x{flags:08X}");
    println!("pe_data_offset   0x{pe:08X}  (file size 0x{:X})", d.len());
    println!("security_offset  0x{security:08X}");
    println!("opt_headers      {count}");
    let mut headers = HashMap::new();
    for i in 0..count as usize {
        let (key, value) = (u32_(0x18 + i * 8), u32_(0x1C + i * 8));
        headers.insert(key, value as usize);
        let kind = if key & 0xFF <= 1 { "value" } else { "off  " };
        println!("  0x{key:08X} {:<24} {kind}=0x{value:08X}", header_name(key));
    }

    // The security info: 0 size, 4 image size, 268 image flags, 272 load address, 296 import
    // tables, 320 media id, 336 the encrypted AES key, 376 region, 380 allowed media, 384 pages.
    let si = security as usize;
    let size = u32_(si + 4);
    println!("\n[security info] header_size=0x{:X} image_size=0x{size:X} ({:.1} MB)", u32_(si), size as f64 / 1e6);
    println!(
        "image_flags=0x{:08X} load_address=0x{:08X} import_tables={} region=0x{:08X} allowed_media=0x{:08X}",
        u32_(si + 268),
        u32_(si + 272),
        u32_(si + 296),
        u32_(si + 376),
        u32_(si + 380)
    );
    println!("media_id={}", hexes(d.get(si + 320..si + 336).unwrap_or(&[])));
    println!("aes_key(enc)={}", hexes(d.get(si + 336..si + 352).unwrap_or(&[])));
    println!("page_descriptors={}", u32_(si + 384));

    if let Some(&o) = headers.get(&0x0000_03FF) {
        let (size, encryption, compression) = (u32_(o), u16_(o + 4), u16_(o + 6));
        let encryption_name = ["NONE", "NORMAL"].get(encryption as usize).unwrap_or(&"?");
        let compression_name =
            ["NONE", "BASIC(raw blocks)", "NORMAL(LZX)", "DELTA"].get(compression as usize).unwrap_or(&"?");
        println!(
            "\n[file format] size=0x{size:X} encryption={encryption}({encryption_name}) compression={compression}({compression_name})"
        );
        if compression == 1 {
            let n = (size as usize).saturating_sub(8) / 8;
            let (mut data, mut zero) = (0u64, 0u64);
            println!("  basic blocks: {n}");
            for i in 0..n {
                let (ds, zs) = (u32_(o + 8 + i * 8), u32_(o + 12 + i * 8));
                data += ds as u64;
                zero += zs as u64;
                if i < 8 {
                    println!("    data=0x{ds:08X} zero=0x{zs:08X}");
                }
            }
            println!("  total data=0x{data:X} zero=0x{zero:X} sum=0x{:X}", data + zero);
        } else if compression == 2 {
            println!("  LZX window=0x{:X} first_block_size=0x{:X}", u32_(o + 8), u32_(o + 12));
            println!("  first_block_hash={}", hexes(d.get(o + 16..o + 36).unwrap_or(&[])));
        }
    }

    if let Some(&o) = headers.get(&0x0004_0006) {
        let (version, base_version, title_id) = (u32_(o + 4), u32_(o + 8), u32_(o + 12));
        let (disc, discs) = (d.get(o + 18).copied().unwrap_or(0), d.get(o + 19).copied().unwrap_or(0));
        println!(
            "\n[exec info] title_id=0x{title_id:08X} ('{}-{}') version=0x{version:08X} base_version=0x{base_version:08X} disc {disc}/{discs}",
            latin1(&title_id.to_be_bytes()[..2]),
            title_id & 0xFFFF
        );
    }
    if let Some(&o) = headers.get(&0x0001_83FF) {
        println!("\n[original pe name] {}", zstr(o + 4, o + u32_(o) as usize));
    }
    if let Some(&o) = headers.get(&0x0002_00FF) {
        let n = (u32_(o) as usize).saturating_sub(4) / 16;
        println!("[static libraries] {n}");
        for i in 0..n {
            let p = o + 4 + i * 16;
            let name = zstr(p, p + 8);
            println!("    {name:<10} {}.{}.{}.{}", u16_(p + 8), u16_(p + 10), u16_(p + 12), u16_(p + 14) >> 8);
        }
    }
    if let Some(&o) = headers.get(&0x0001_03FF) {
        let (size, names_size, count) = (u32_(o), u32_(o + 4) as usize, u32_(o + 8));
        println!("\n[import libraries] size=0x{size:X} count={count}");
        let names = d.get(o + 12..o + 12 + names_size).unwrap_or(&[]);
        let names: Vec<String> = names.split(|&b| b == 0).filter(|n| !n.is_empty()).map(latin1).collect();
        println!("    {}", names.join(", "));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branches_forward_back_and_absolute() {
        // bl +0x10, bl -0x10, bla 0x100.
        assert_eq!(branch_target(0x8200_1000, 0x4800_0011), 0x8200_1010);
        assert_eq!(branch_target(0x8200_1000, 0x4BFF_FFF1), 0x8200_0FF0);
        assert_eq!(branch_target(0x8200_1000, 0x4800_0103), 0x100);
    }

    #[test]
    fn the_linker_s_fields_masked() {
        assert_eq!(mask(0x4BFF_FFF1), 0x4800_0001); // bl
        assert_eq!(mask(0x3D60_8201), 0x3D60_0000); // lis r11,0x8201
        assert_eq!(mask(0x7C08_02A6), 0x7C08_02A6); // mflr r0
    }

    #[test]
    fn a_symbol_map() {
        let symbols = Symbols::parse("# names\n0x82000010  One\n82000020=Two # trailing\nbad line\n82000010 Again\n");
        assert_eq!(symbols.label(0x8200_0010), "sub_82000010 (Again)");
        assert_eq!(symbols.label(0x8200_0030), "sub_82000030");
        assert_eq!(symbols.function("two").unwrap(), 0x8200_0020);
        assert_eq!(symbols.function("0x82000040").unwrap(), 0x8200_0040);
        assert!(symbols.function("three").is_err());
        assert_eq!(named(&symbols, "bl 0x82000020 ; li r3,0x10"), "bl 0x82000020 <Two> ; li r3,0x10");
    }

    #[test]
    fn quoted_as_python_does() {
        assert_eq!(quoted("plain"), "'plain'");
        assert_eq!(quoted("it's"), "\"it's\"");
        assert_eq!(quoted("a'b\"c\n"), "'a\\'b\"c\\n'");
    }
}
