// A mod's patch zone: assets taken from a stock 360 fastfile, changed member by member,
// and written into a zone of their own (map-port show, get and patch).
//
// The campaign loads patch.ff, when there is one, after code_post_gfx and before ui and
// common, and of two zones holding an asset of one name the first loaded keeps it: so a
// mod's patch.ff with an edited copy of a stock asset is what the game uses in its place
// (docs/mods.md). The copy is written from the tree mapport reads the stock zone into.
// What it points at in the stock zone goes with it: a struct it points at the start of
// is written where it is first pointed at (an expression's supporting data, which every
// menu of a file shares) and looked through the same way, and the stock asset holding
// anything else it points at (a
// material's technique set, the menu whose window first held a background, the list
// holding a menu another list shares) is put in the patch too, before it, in the stock
// file's order, and what that one points at in turn. Those copies are the stock assets
// as they are, which the game then takes from the patch.
//
// A patch is read back and written again before it is kept, which must give the same
// bytes, and each asset chosen must read back with the numbers and strings it had (but a
// union's that can hold a pointer, which may be its bytes): one that fails is refused, not
// written. So is one leading to an animation's translation frames, which the stock file is
// read without, and one where a physics preset or an effect's visuals are shared in ways
// not carried over (a weapon leading into the level's effects world).
//
// A member is named by a path from the asset, as `show` prints it:
//
//     items[0].floatExpressions[0].expression.entries[2].data.operand.internals.intVal
//
// a struct's member by name (an unnamed one as _<n>), `[k]` the k-th element of an
// embedded array, of an array of pointers, or of the array a pointer loaded. A pointer to
// something loaded earlier in the stock zone is followed to it. Data the stock file shares
// between assets is one copy: a change to it changes it for every asset of the patch that
// shares it.

use crate::error::{Error, Result};
use crate::query;
use crate::reader::{self, Platform, WriteOptions};
use crate::tree::{NodeId, Store, Tree, Ty};
use mw2_zone::defs::{Kind, Member};
use mw2_zone::schema::Schema;
use std::collections::HashSet;

/// An asset's name: its own name member, or its window's for a menu.
pub fn asset_name(st: &mut Store, a: NodeId) -> Option<String> {
    if let Some(n) = query::name(st, a) {
        return Some(n);
    }
    // A weapon's: its internal name (its definition's too).
    for member in ["szInternalName", "weapDef"] {
        let c = deref(st, st.child(a, member));
        if let Some(t) = st.as_str(c) {
            return Some(t.b.clone());
        }
        if let Some(d) = c.filter(|&d| st.is_struct(Some(d)))
            && let Some(t) = st.as_str(deref(st, st.child(d, "szInternalName")))
        {
            return Some(t.b.clone());
        }
    }
    let window = st.find(a, "window").filter(|m| !m.has_pointer())?;
    let w = st.sub_m(a, window, -1).ok()?;
    query::name(st, w)
}

/// The asset of that type (as `map-port list` names it: menu, rawfile, ...) and name, and
/// its asset list entry. A menu is found in the menu lists that hold it too, and then has
/// an entry made for it.
pub fn find_asset(st: &mut Store, tree: &Tree, ty: &str, name: &str) -> Result<(NodeId, NodeId)> {
    let mut lists = Vec::new();
    for &e in &tree.assets {
        let (t, asset) = {
            let entry = st.entry(e);
            (entry.ty.clone(), entry.asset)
        };
        let Some(a) = asset.filter(|&a| st.is_struct(Some(a))) else { continue };
        if t.eq_ignore_ascii_case(ty) && asset_name(st, a).is_some_and(|n| n.eq_ignore_ascii_case(name)) {
            return Ok((a, e));
        }
        if t == "menufile" {
            lists.push(a);
        }
    }
    if ty.eq_ignore_ascii_case("menu") {
        for list in lists {
            let menus = deref(st, st.child(list, "menus"));
            let items = st.as_ptr_list(menus).map(|p| p.items.clone()).unwrap_or_default();
            for item in items {
                let Some(menu) = deref(st, item).filter(|&m| st.is_struct(Some(m))) else { continue };
                if asset_name(st, menu).is_some_and(|n| n.eq_ignore_ascii_case(name)) {
                    let e = st.make_entry("menu", Some(menu));
                    return Ok((menu, e));
                }
            }
        }
    }
    Err(Error::new(format!("the file has no {ty} {name}")))
}

// What a pointer leads to: a Ref followed to its target when it points at the start of it
// (a slot to the asset it holds), else, as the converter follows one, to the asset whose
// pointer it points at (query::slot_asset: an asset list entry's, a slot's, a struct
// member's).
fn deref(st: &Store, n: Option<NodeId>) -> Option<NodeId> {
    match st.as_ref(n) {
        Some(r) if r.rel == 0 => match st.as_slot(r.target) {
            Some(slot) => slot.asset,
            None => r.target,
        },
        Some(_) => query::slot_asset(st, n?),
        None => n,
    }
}

// The element of an embedded struct member a view is made for: -1 for one that is not an
// array, as the reader keeps it.
fn embedded_index(m: &Member, index: Option<usize>) -> i64 {
    if m.mods.is_empty() { -1 } else { index.unwrap_or(0) as i64 }
}

// What was streamed after a struct for a member of it (a dynamic array), as the reader
// keeps it: a struct, or an array of them.
fn streamed(st: &Store, n: NodeId, m: &Member) -> Option<NodeId> {
    st.late_at(n, &m.name, &[]).or_else(|| st.late_at(n, &m.name, &[0]))
}

fn streamed_elements(st: &Store, n: NodeId, m: &Member) -> Option<usize> {
    let l = streamed(st, n, m)?;
    st.as_array(Some(l)).map(|a| a.items.len()).or(st.is_struct(Some(l)).then_some(1))
}

// Element k of an embedded struct member, or of what was streamed for it.
fn embedded_at(st: &mut Store, n: NodeId, m: &'static Member, k: usize) -> Result<NodeId> {
    if let Some(l) = streamed(st, n, m) {
        if let Some(a) = st.as_array(Some(l)) {
            return a
                .items
                .get(k)
                .copied()
                .flatten()
                .ok_or_else(|| Error::new(format!("{} has no element {k} (it has {})", m.name, a.items.len())));
        }
        if st.is_struct(Some(l)) && k == 0 {
            return Ok(l);
        }
    }
    st.sub_m(n, m, embedded_index(m, Some(k)))
}

/// A number member of a struct, element `k`.
#[derive(Clone, Copy)]
pub struct Place {
    pub node: NodeId,
    pub member: &'static Member,
    pub k: usize,
}

struct Segment {
    name: String,
    index: Option<usize>,
}

fn segments(path: &str) -> Result<Vec<Segment>> {
    let mut out = Vec::new();
    for part in path.split('.') {
        let (name, index) = match part.find('[') {
            Some(open) if part.ends_with(']') => {
                let k = part[open + 1..part.len() - 1]
                    .parse::<usize>()
                    .map_err(|_| Error::new(format!("{part}: the index is not a number")))?;
                (&part[..open], Some(k))
            }
            Some(_) => return Err(Error::new(format!("{part}: an index is [n]"))),
            None => (part, None),
        };
        if name.is_empty() {
            return Err(Error::new(format!("{path}: an empty member name")));
        }
        out.push(Segment { name: name.to_string(), index });
    }
    Ok(out)
}

fn is_number(m: &Member, schema: &Schema) -> bool {
    matches!(schema.defs.types[m.ty].kind, Kind::Prim | Kind::Enum)
}

// The node a pointer member (element k of an array of pointers) loaded, an index into what
// it loaded taken as well.
fn pointed(st: &Store, n: NodeId, m: &'static Member, seg: &Segment, path: &str) -> Result<NodeId> {
    // An embedded array of pointers is kept as one list of what they loaded, or (one
    // walked element by element) as each element's own.
    let array_of_pointers = !m.is_pointer() && m.has_pointer() && st.child_at(n, &m.name, &[]).is_none();
    let (key, index): (Vec<i32>, Option<usize>) =
        if array_of_pointers { (vec![seg.index.unwrap_or(0) as i32], None) } else { (Vec::new(), seg.index) };
    let child = deref(st, st.child_at(n, &m.name, &key))
        .ok_or_else(|| Error::new(format!("{path}: {} is null or points into the middle of something", seg.name)))?;
    let Some(k) = index else { return Ok(child) };
    let items = if let Some(a) = st.as_array(Some(child)) {
        a.items.clone()
    } else if let Some(p) = st.as_ptr_list(Some(child)) {
        p.items.clone()
    } else if k == 0 {
        return Ok(child);
    } else {
        return Err(Error::new(format!("{path}: {} points at one thing, not an array", seg.name)));
    };
    let item = items
        .get(k)
        .copied()
        .ok_or_else(|| Error::new(format!("{path}: {} has no element {k} (it has {})", seg.name, items.len())))?;
    deref(st, item).ok_or_else(|| Error::new(format!("{path}: {}[{k}] is null", seg.name)))
}

/// Where a path from a struct ends: a number member.
pub fn resolve(st: &mut Store, root: NodeId, path: &str, schema: &Schema) -> Result<Place> {
    let segs = segments(path)?;
    let mut n = root;
    for (i, seg) in segs.iter().enumerate() {
        if !st.is_struct(Some(n)) {
            return Err(Error::new(format!("{path}: {} is not a struct", seg.name)));
        }
        let m = st.m(n, &seg.name)?;
        let last = i + 1 == segs.len();
        if m.has_pointer() {
            if last {
                return Err(Error::new(format!(
                    "{path}: {} is a pointer; name a member of what it points at",
                    seg.name
                )));
            }
            n = pointed(st, n, m, seg, path)?;
        } else if is_number(m, schema) {
            if !last {
                return Err(Error::new(format!("{path}: {} is a number, it has no members", seg.name)));
            }
            let count = if m.mods.is_empty() { 0 } else { crate::tree::elements(m) };
            let k = match seg.index {
                Some(_) if m.bits >= 0 => {
                    return Err(Error::new(format!("{path}: {} is a bit field, not an array", seg.name)));
                }
                Some(_) if m.mods.is_empty() => {
                    return Err(Error::new(format!("{path}: {} is a number, not an array", seg.name)));
                }
                Some(k) if k >= count => {
                    return Err(Error::new(format!("{path}: {} has no element {k} (it has {count})", seg.name)));
                }
                Some(k) => k,
                None => 0,
            };
            return Ok(Place { node: n, member: m, k });
        } else {
            if seg.index.is_some() && m.mods.is_empty() && streamed(st, n, m).is_none() {
                return Err(Error::new(format!("{path}: {} is a struct, not an array", seg.name)));
            }
            n = embedded_at(st, n, m, seg.index.unwrap_or(0))?;
            if last {
                return Err(Error::new(format!("{path}: {} is a struct; name one of its members", seg.name)));
            }
        }
    }
    Err(Error::new(format!("{path}: names no member")))
}

// A float member's value in as few digits as give it back: a 4-byte one as a float.
fn float_text(v: f64, size: u32) -> String {
    if size == 4 { format!("{}", v as f32) } else { format!("{v}") }
}

fn is_float(p: Place, schema: &Schema) -> bool {
    schema.defs.types[p.member.ty].is_float
}

/// Where a number member's bytes are: the struct holding them (the owner of a view) and
/// the byte there, the same for every way to the member.
pub fn place_key(st: &Store, p: Place, schema: &Schema) -> (NodeId, usize) {
    let s = st.st(p.node);
    let elem = schema.defs.types[p.member.ty].size as usize;
    (s.owner().unwrap_or(p.node), s.at() + p.member.offset as usize + p.k * elem)
}

/// A number member's value, as `show` prints it.
pub fn get(st: &Store, p: Place, schema: &Schema) -> Result<String> {
    if is_float(p, schema) {
        Ok(float_text(st.f_at(p.node, &p.member.name, p.k)?, schema.defs.types[p.member.ty].size))
    } else {
        Ok(format!("{}", st.int_at(p.node, &p.member.name, p.k)?))
    }
}

/// Sets a number member from text: a float member takes a decimal number, any other an
/// integer (0x for hexadecimal).
pub fn set(st: &mut Store, p: Place, value: &str, schema: &Schema) -> Result<()> {
    let bad = || Error::new(format!("{value} is not a value for {}", p.member.name));
    if is_float(p, schema) {
        let v: f64 = value.trim().parse().map_err(|_| bad())?;
        st.set_f_at(p.node, &p.member.name, v, p.k)
    } else {
        let t = value.trim();
        let (neg, digits) = t.strip_prefix('-').map_or((false, t), |d| (true, d));
        let v = match digits.strip_prefix("0x").or_else(|| digits.strip_prefix("0X")) {
            Some(hex) => i64::from_str_radix(hex, 16),
            None => digits.parse::<i64>(),
        }
        .map_err(|_| bad())?;
        let v = if neg { -v } else { v };
        // What the member can hold: a bit field its width, unsigned; a number its size.
        let t = &schema.defs.types[p.member.ty];
        let (bits, signed) = if p.member.bits >= 0 { (p.member.bits as u32, false) } else { (t.size * 8, t.is_signed) };
        let (low, high) = match (bits, signed) {
            (64.., true) => (i64::MIN, i64::MAX),
            (64.., false) => (0, i64::MAX),
            (b, true) => (-(1i64 << (b - 1)), (1i64 << (b - 1)) - 1),
            (b, false) => (0, (1i64 << b) - 1),
        };
        // An unsigned member also takes its pattern as a negative number (-1 for all ones).
        let fits = (low..=high).contains(&v) || (!signed && bits < 64 && v < 0 && v >= -(1i64 << (bits - 1)));
        if !fits {
            return Err(Error::new(format!("{value} does not fit {} ({low} to {high})", p.member.name)));
        }
        st.set_at(p.node, &p.member.name, v, p.k)
    }
}

/// Every number and string an asset holds, one `path = value` line each, as a path names
/// them. Other assets it points at are named, not entered.
pub fn show(st: &mut Store, asset: NodeId, schema: &Schema) -> Result<Vec<String>> {
    let mut cx = Show { schema, lines: Vec::new(), seen: HashSet::new(), root: asset, check: false, depth: 0 };
    show_struct(st, asset, "", &mut cx)?;
    Ok(cx.lines)
}

// The numbers and strings an asset holds as a patch's check compares them: a union that
// can hold a pointer is left out, since its numbers may be that pointer's bytes, which differ
// from one file to another (a shader argument's literal or code constant), and the bytes
// written back again check it.
fn values_to_check(st: &mut Store, asset: NodeId, schema: &Schema) -> Result<Vec<String>> {
    let mut cx = Show { schema, lines: Vec::new(), seen: HashSet::new(), root: asset, check: true, depth: 0 };
    show_struct(st, asset, "", &mut cx)?;
    Ok(cx.lines.into_iter().filter(|l| l.contains(" = ")).collect())
}

// How deep show goes: a model's trees of nodes go deeper than a thread's stack would.
const DEEPEST: u32 = 64;

struct Show<'a> {
    schema: &'a Schema,
    lines: Vec<String>,
    seen: HashSet<NodeId>,
    root: NodeId,
    check: bool,
    depth: u32,
}

// Whether a type can hold a pointer, in it or in a struct embedded in it.
fn can_hold_pointer(ty: Ty, depth: u32) -> bool {
    depth < 16
        && ty.members().iter().any(|m| {
            m.has_pointer() || {
                let t = ty.of(m).unwrapped();
                t.is_record() && can_hold_pointer(t, depth + 1)
            }
        })
}

fn join(prefix: &str, name: &str) -> String {
    if prefix.is_empty() { name.to_string() } else { format!("{prefix}.{name}") }
}

fn member_name(m: &Member, k: usize) -> String {
    if m.name.is_empty() { format!("_{k}") } else { m.name.clone() }
}

fn show_struct(st: &mut Store, n: NodeId, prefix: &str, cx: &mut Show) -> Result<()> {
    if cx.depth >= DEEPEST {
        cx.lines.push(format!("{prefix} -> (deeper, not shown)"));
        return Ok(());
    }
    cx.depth += 1;
    let done = show_members(st, n, prefix, cx);
    cx.depth -= 1;
    done
}

fn show_members(st: &mut Store, n: NodeId, prefix: &str, cx: &mut Show) -> Result<()> {
    let schema = cx.schema;
    if !cx.seen.insert(n) {
        cx.lines.push(format!("{prefix} -> (shown above)"));
        return Ok(());
    }
    let ty = st.st(n).ty;
    if n != cx.root && st.st(n).is_asset() {
        let name = asset_name(st, n).unwrap_or_else(|| "?".into());
        cx.lines.push(format!("{prefix} -> {} {name} (another asset)", ty.name()));
        return Ok(());
    }
    // A union whose pointer member loaded something holds that pointer: its numbers are
    // the pointer's bytes, which differ from one file to another, and are not shown.
    let pointer_in_use =
        ty.kind() == Kind::Union && if cx.check { can_hold_pointer(ty, 0) } else { holds_pointer(st, n) };
    for (mi, m) in ty.members().iter().enumerate() {
        let name = member_name(m, mi);
        if m.name.is_empty() && !st.has(n, &name) {
            continue;
        }
        // (Its numbers, and the structs in it that hold no pointer: a code constant.)
        if pointer_in_use && !m.has_pointer() && {
            let t = ty.of(m).unwrapped();
            !(t.is_record() && can_hold_pointer(t, 0))
        } {
            continue;
        }
        let path = join(prefix, &name);
        let count = crate::tree::elements(m).max(1);
        let pointer_array = !m.is_pointer() && m.has_pointer() && st.child_at(n, &m.name, &[]).is_none();
        if m.has_pointer() {
            let keys: Vec<Vec<i32>> =
                if pointer_array { (0..count as i32).map(|k| vec![k]).collect() } else { vec![Vec::new()] };
            for key in keys {
                let p = if key.is_empty() { path.clone() } else { format!("{path}[{}]", key[0]) };
                let child = st.child_at(n, &m.name, &key);
                show_pointed(st, child, &p, cx)?;
            }
        } else if is_number(m, schema) {
            if !st.has(n, &name) {
                continue;
            }
            let float = schema.defs.types[m.ty].is_float;
            let shown = count.min(64);
            for k in 0..shown {
                let size = schema.defs.types[m.ty].size;
                let v = if float {
                    st.f_at(n, &name, k).map(|v| float_text(v, size))
                } else {
                    st.int_at(n, &name, k).map(|v| format!("{v}"))
                };
                let Ok(v) = v else { break };
                cx.lines.push(if count > 1 { format!("{path}[{k}] = {v}") } else { format!("{path} = {v}") });
            }
            if count > shown {
                cx.lines.push(format!("{path}[{shown}..{count}] (not shown)"));
            }
        } else {
            // A dynamic member (streamed after the struct) has as many as were streamed.
            let streamed = streamed_elements(st, n, m);
            let count = streamed.unwrap_or(count);
            let many = count > 1 || streamed.is_some();
            for k in 0..count.min(64) {
                let Ok(sub) = embedded_at(st, n, m, k) else { break };
                let p = if many { format!("{path}[{k}]") } else { path.clone() };
                show_struct(st, sub, &p, cx)?;
            }
        }
    }
    Ok(())
}

// Whether a struct, or a struct embedded in it (a union's string member), loaded something
// through a pointer.
fn holds_pointer(st: &Store, n: NodeId) -> bool {
    let s = st.st(n);
    st.ch(n).is_some_and(|c| c.items.iter().any(|(_, v)| v.is_some()))
        || s.lates().iter().any(|l| l.n.is_some())
        || s.views().iter().any(|v| holds_pointer(st, v.s))
}

fn show_pointed(st: &mut Store, child: Option<NodeId>, path: &str, cx: &mut Show) -> Result<()> {
    if cx.depth >= DEEPEST {
        cx.lines.push(format!("{path} -> (deeper, not shown)"));
        return Ok(());
    }
    cx.depth += 1;
    let done = show_target(st, child, path, cx);
    cx.depth -= 1;
    done
}

fn show_target(st: &mut Store, child: Option<NodeId>, path: &str, cx: &mut Show) -> Result<()> {
    let Some(c) = deref(st, child) else {
        let what = match st.as_ref(child) {
            Some(r) if r.target.is_some() => format!("byte {} of something loaded earlier", r.rel),
            Some(_) => "something not in the file".to_string(),
            None => "null".to_string(),
        };
        cx.lines.push(format!("{path} -> {what}"));
        return Ok(());
    };
    if let Some(s) = st.as_str(Some(c)) {
        cx.lines.push(format!("{path} = \"{}\"", s.b));
    } else if st.is_struct(Some(c)) {
        show_struct(st, c, path, cx)?;
    } else if (st.is_array(Some(c)) || st.is_ptr_list(Some(c))) && !cx.seen.insert(c) {
        cx.lines.push(format!("{path} -> (shown above)"));
    } else if let Some(items) =
        st.as_array(Some(c)).map(|a| a.items.clone()).or_else(|| st.as_ptr_list(Some(c)).map(|p| p.items.clone()))
    {
        for (k, item) in items.into_iter().enumerate() {
            show_pointed(st, item, &format!("{path}[{k}]"), cx)?;
        }
    } else if let Some(l) = st.as_leaf(Some(c)) {
        cx.lines.push(format!("{path} -> {} bytes of data", l.raw.len()));
    } else if let Some(sl) = st.as_slot(Some(c)) {
        let a = sl.asset;
        show_pointed(st, a, path, cx)?;
    } else {
        cx.lines.push(format!("{path} -> ?"));
    }
    Ok(())
}

/// A patch file holding the given asset list entries of a stock zone's tree, as they now
/// are, with the stock zone's script strings: what they point at elsewhere in the stock
/// zone is written with them, and a picture streamed from the disc's picture packs keeps
/// its pak entries (the stock file read with crate::port::mark_streamed). `chosen`: the
/// entries asked for, whose values are checked again once written. `language`: the stock
/// file's (crate::fastfile::disc_language). The zone's length and the file.
pub fn patch_file(
    st: &mut Store,
    stock: &Tree,
    entries: Vec<NodeId>,
    chosen: &[NodeId],
    schema: &'static Schema,
    plat: &'static Platform,
    language: u32,
) -> Result<(usize, Vec<u8>)> {
    let tree = Tree {
        platform: stock.platform.clone(),
        header: stock.header.clone(),
        script_strings: stock.script_strings,
        assets: entries,
    };
    // An animation's translation frames, a union streamed member by member, are passed over
    // when the stock file is read (reader::read_tree's lenient), so are not there to write.
    let written =
        reader::write_tree(st, &tree, schema, plat, &WriteOptions::default(), Some(&stock.header)).map_err(|e| {
            if e.text().contains("XAnimPartTransData") {
                Error::new(format!(
                    "these assets lead to an animation's translation frames, which a patch cannot carry yet ({})",
                    e.text()
                ))
            } else {
                e
            }
        })?;
    let table = crate::port::pak_table(st, written.written)?;
    // Not every way a stock zone shares data between assets is carried over yet (a
    // technique set's passes can point into others'): a patch that does not read back is
    // refused rather than written.
    let refuse = |why: String| {
        if why.contains("unions streamed member by member") {
            // Animation data, which the stock file was read without.
            return Error::new(format!("these assets lead to animation data, which a patch cannot carry yet ({why})"));
        }
        Error::new(format!(
            "the patch made of these assets does not read back ({why}): they share data with others of the file in a \
             way a patch cannot carry yet"
        ))
    };
    let mut check = Store::new();
    let (back, _) = reader::read_tree(&mut check, schema, plat, written.zone.clone(), false)
        .map_err(|e| refuse(e.text().to_string()))?;
    let again = WriteOptions { keep_bytes: true, ..WriteOptions::default() };
    let rewritten = reader::write_tree(&mut check, &back, schema, plat, &again, Some(&back.header))
        .map_err(|e| refuse(e.text().to_string()))?;
    if rewritten.zone != written.zone {
        return Err(refuse("written back, it differs".to_string()));
    }
    // And each asset chosen, read back, holds every number and string it held as changed
    // here. (The stock assets put in with them are as they were read, which the bytes
    // written back again check; a level's effects world, which a weapon can lead to, is
    // too large to print.)
    let mut back_st = check;
    for (k, (&e, &b)) in tree.assets.iter().zip(&back.assets).enumerate() {
        if !chosen.contains(&e) {
            continue;
        }
        let (Some(a), Some(ab)) = (st.entry(e).asset, back_st.entry(b).asset) else { continue };
        if !st.is_struct(Some(a)) || !back_st.is_struct(Some(ab)) {
            continue;
        }
        let ours = values_to_check(st, a, schema)?;
        let theirs = values_to_check(&mut back_st, ab, schema)?;
        if ours != theirs {
            let first = ours.iter().zip(&theirs).find(|(x, y)| x != y).map(|(x, y)| format!("{x} became {y}"));
            return Err(refuse(format!(
                "asset {k} reads back with other values: {}",
                first.unwrap_or_else(|| format!("{} values became {}", ours.len(), theirs.len()))
            )));
        }
    }
    Ok((written.zone.len(), crate::fastfile::xbox_fastfile(&written.zone, &table, language)))
}

// Every pointer to something loaded earlier that the nodes under a root hold, without
// following any.
fn refs_under(st: &mut Store, root: Root) -> Result<Vec<NodeId>> {
    let mut out = Vec::new();
    let nodes = match root {
        Root::Entry(e) => crate::tree::collect(st, crate::tree::Roots::Entries(&[e]))?,
        Root::Node(n) => crate::tree::collect(st, crate::tree::Roots::One(Some(n)))?,
    };
    for n in nodes {
        match st.node(n) {
            crate::tree::Node::Struct(s) => {
                if let Some(c) = s.ch() {
                    out.extend(st.children(c).items.iter().filter_map(|(_, v)| *v).filter(|&v| st.is_ref(Some(v))));
                }
                out.extend(s.lates().iter().filter_map(|l| l.n).filter(|&v| st.is_ref(Some(v))));
            }
            crate::tree::Node::Array(a) => {
                out.extend(a.items.iter().flatten().copied().filter(|&v| st.is_ref(Some(v))))
            }
            crate::tree::Node::PtrList(p) => {
                out.extend(p.items.iter().flatten().copied().filter(|&v| st.is_ref(Some(v))))
            }
            _ => {}
        }
    }
    Ok(out)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Root {
    Entry(NodeId),
    Node(NodeId),
}

/// The asset list entries a patch of `chosen` needs: those, and every stock entry holding
/// something they point at (a material's technique set, the menu whose window first held
/// a background), and what those point at in turn, in the stock file's order. Entries made
/// for menus found in a menu list come last, unless their list is needed, which holds them.
pub fn with_what_they_need(st: &mut Store, stock: &Tree, chosen: &[NodeId]) -> Result<Vec<NodeId>> {
    // Which stock entry holds each node, through what it holds itself (not what it points at).
    let mut owner: std::collections::HashMap<NodeId, NodeId> = std::collections::HashMap::new();
    for &e in &stock.assets {
        owner.insert(e, e);
        for n in crate::tree::collect(st, crate::tree::Roots::Entries(&[e]))? {
            owner.entry(n).or_insert(e);
        }
    }
    let made: Vec<NodeId> = chosen.iter().copied().filter(|e| !owner.contains_key(e)).collect();
    let mut need: HashSet<NodeId> = chosen.iter().copied().filter(|e| owner.contains_key(e)).collect();
    let mut todo: Vec<Root> = chosen.iter().map(|&e| Root::Entry(e)).collect();
    let mut scanned: HashSet<Root> = todo.iter().copied().collect();
    while let Some(root) = todo.pop() {
        for r in refs_under(st, root)? {
            // A pointer to the start of a struct the writer writes there itself, and what
            // that struct points at is looked through as well; one to another asset or to
            // another's array (a menu two lists hold), or into the middle of something (a
            // pointer the stock zone already held), needs what holds it.
            let x = st.reference(r);
            let Some(t) = x.target else { continue };
            if x.rel == 0 && st.as_struct(Some(t)).is_some_and(|s| !s.is_asset()) {
                if scanned.insert(Root::Node(t)) {
                    todo.push(Root::Node(t));
                }
                continue;
            }
            let Some(&o) = owner.get(&t) else { continue };
            if need.insert(o) && scanned.insert(Root::Entry(o)) {
                todo.push(Root::Entry(o));
            }
        }
    }
    let mut out: Vec<NodeId> = stock.assets.iter().copied().filter(|e| need.contains(e)).collect();
    for m in made {
        let held_by = st.entry(m).asset.and_then(|a| owner.get(&a).copied());
        if held_by.is_none_or(|l| !need.contains(&l)) {
            out.push(m);
        }
    }
    Ok(out)
}
