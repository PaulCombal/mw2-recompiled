// Materials and shader sets. PC shaders can't run on the 360, so each shader set is
// swapped for the 360's own of the same name (or the nearest one the stock files have),
// and a material's render state comes from a stock material using that set; its draw
// order and face culling stay the PC's.

use crate::error::{Error, Result};
use crate::num::{load, store, store_f32};
use crate::ordered::AssetKey;
use crate::porter::{Porter, SortKeySwap, port_error};
use crate::query;
use crate::tree::{FOLLOWING, NodeId, Roots, Store, collect};
use std::collections::{BTreeMap, BTreeSet, HashSet};

const TECHSET: &str = "MaterialTechniqueSet";


/// The text split at each `sep`, empty parts kept.
fn split(s: &str, sep: char) -> Vec<String> {
    s.split(sep).map(str::to_string).collect()
}

/// MW2's own name for a shader set of a map ported from another of the games: such a map
/// names its sets as that game did, then ".3x" (CoD4's) or ".5x" (MW3's).
fn ported_name(name: &str) -> Option<&str> {
    name.strip_suffix(".3x").or_else(|| name.strip_suffix(".5x"))
}

/// MW2's own name for a PC shader set: without another game's suffix, and with "sm" for the
/// "hsm" that is the same set with the PC's hardware shadow maps.
pub(crate) fn own_name(name: &str) -> String {
    ported_name(name).unwrap_or(name).replacen("_l_hsm_", "_l_sm_", 1)
}

/// loadBits[0]'s blend of the colours (source, destination, operation), and with its alpha
/// test: the same bits on both platforms.
const BLEND: u32 = 0x7FF;
const DRAWN: u32 = 0x3FFF;
const ALPHA_TEST: u32 = 0x3800;
const NO_ALPHA_TEST: u32 = 0x800;

fn has_water(st: &Store, m: NodeId) -> bool {
    const WATER_MAP: i64 = 11;
    let mut table = st.child(m, "textureTable");
    if let Some(r) = st.as_ref(table) {
        table = r.target;
    }
    let items = st.as_array(table).map(|a| a.items.as_slice()).unwrap_or_default();
    items.iter().flatten().any(|&e| st.int(e, "semantic").is_ok_and(|s| s == WATER_MAP))
}

/// How a material draws its colours, the most common over its drawing passes (from
/// technique 4 to the debug views at `end`).
pub(crate) fn drawn_state(st: &Store, m: NodeId, end: usize) -> Option<u32> {
    let words = query::state_words(st, st.child(m, "stateBitsTable"))?;
    let entry = st.bytes(m, "stateBitsEntry").ok()?;
    let votes: Vec<u32> =
        entry.iter().take(end).skip(4).filter_map(|&e| words.get(usize::from(e)).map(|w| w.0 & DRAWN)).collect();
    most_common(&votes)
}

/// loadBits[1]'s own part of the depth test: write, test and polygon offset (which pulls a
/// decal towards the eye). The same bits on both platforms.
const DEPTH: u32 = 0x3F;
const DEPTH_WRITE: u32 = 0x1;
const DEPTH_OFFSET: u32 = 0x30;

/// How a material uses the depth buffer, the most common over its drawing passes.
fn depth_state(st: &Store, m: NodeId, end: usize) -> Option<u32> {
    let words = query::state_words(st, st.child(m, "stateBitsTable"))?;
    let entry = st.bytes(m, "stateBitsEntry").ok()?;
    let votes: Vec<u32> =
        entry.iter().take(end).skip(4).filter_map(|&e| words.get(usize::from(e)).map(|w| w.1 & DEPTH)).collect();
    most_common(&votes)
}

/// The first `n` characters of a name.
fn head(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// A lit world or model shader set's name in parts: wc_l_sm_t0c0s0_nocast is kind
/// "wc_l_sm_", inputs t0 c0 s0, extra "_nocast".
struct TechsetCodes {
    kind: String,
    inputs: Vec<String>,
    extra: String,
}

/// The parts of a name of the form `(wc|mc)_l_[sm_][ua_]` then one or more of a letter
/// and a digit, then nothing or `_` and anything but line breaks.
fn codes_of(name: &str) -> Option<TechsetCodes> {
    let b = name.as_bytes();
    if !(b.starts_with(b"wc_l_") || b.starts_with(b"mc_l_")) {
        return None;
    }
    let mut at = 5;
    // (Neither "sm_" nor "ua_" can start the inputs: their second letter is no digit.)
    if b[at..].starts_with(b"sm_") {
        at += 3;
    }
    if b[at..].starts_with(b"ua_") {
        at += 3;
    }
    let kind = name[..at].to_string();
    let start = at;
    while at + 1 < b.len() && b[at].is_ascii_lowercase() && b[at + 1].is_ascii_digit() {
        at += 2;
    }
    if at == start {
        return None;
    }
    let rest = &name[at..];
    if !rest.is_empty() && (!rest.starts_with('_') || rest.contains(['\n', '\r'])) {
        return None;
    }
    let inputs = (start..at).step_by(2).map(|i| name[i..i + 2].to_string()).collect();
    Some(TechsetCodes { kind, inputs, extra: rest.to_string() })
}

/// How many distinct values the two lists share.
fn common(a: &[String], b: &[String]) -> usize {
    let sa: BTreeSet<&String> = a.iter().collect();
    b.iter().collect::<BTreeSet<&String>>().into_iter().filter(|x| sa.contains(x)).count()
}

/// The value seen most often, the first seen of those tied.
fn most_common(values: &[u32]) -> Option<u32> {
    let mut counts: Vec<(u32, i32)> = Vec::new();
    for &v in values {
        match counts.iter_mut().find(|c| c.0 == v) {
            Some(c) => c.1 += 1,
            None => counts.push((v, 1)),
        }
    }
    let mut best = counts.first()?;
    for c in &counts {
        if c.1 > best.1 {
            best = c;
        }
    }
    Some(best.0)
}

/// The draw order (sort key) from which a lit material is a decal or see-through: the
/// world's sortKeyLitDecal, 6 in every file. Below it, it is solid.
pub(crate) const LIT_DECAL: i64 = 6;
// MaterialStateFlags that say what the depth bits of the drawing passes do.
const FLAG_DECAL: i64 = 0x4;
const FLAG_WRITES_DEPTH: i64 = 0x8;

/// The value with which a constant, by the name in its entry, does nothing, from what the
/// game's shaders that read it compute; a constant that always does something has none.
fn idle_constant(name: &[u8]) -> Option<[f32; 4]> {
    // (Its fade is that number times a depth difference, held under 1; only it is read.)
    const NO_FEATHER: f32 = 1e6;
    Some(match name {
        // Turns and moves the picture by the time.
        b"uvAnimParms\0" => [0.0; 4],
        // Added to the depth, and to where the picture behind is read.
        b"eyeOffsetPar" | b"distortionSc" => [0.0; 4],
        // The colour goes from the one to the other and multiplies the picture's.
        b"falloffBegin" | b"falloffEndCo" => [1.0; 4],
        // Scale and offset of how far that is, by distance, then by angle.
        b"falloffParms" => [0.0, 1.0, 0.0, 1.0],
        b"featherParms" => [NO_FEATHER, 0.0, 0.0, 0.0],
        b"colorTint\0\0\0" => [1.0; 4],
        _ => return None,
    })
}

/// A constant's name in its entry without the number a merged ground's set gives those of
/// its layers, and that number (0: the ground's, or no merged one).
fn layer_constant(name: &[u8]) -> ([u8; 12], usize) {
    let mut base: [u8; 12] = name.try_into().unwrap();
    let end = base.iter().position(|&b| b == 0).unwrap_or(12);
    match end.checked_sub(1).map(|last| (last, base[last])) {
        Some((last, digit @ b'1'..=b'9')) => {
            base[last] = 0;
            (base, usize::from(digit - b'0'))
        }
        _ => (base, 0),
    }
}

/// A material as the stock files have it.
#[derive(Clone)]
pub(crate) struct StockMaterial {
    /// Its shader set.
    pub(crate) set: String,
    /// Its draw order (sort key).
    pub(crate) sort: i64,
    /// Its constants: the name in the entry -> the four numbers, big-endian.
    pub(crate) constants: BTreeMap<[u8; 12], [u8; 16]>,
}

/// (shader set, constant) -> the value most of these materials with that set have for it.
pub(crate) fn usual_constants(
    materials: &BTreeMap<String, StockMaterial>,
) -> BTreeMap<(String, [u8; 12]), [u8; 16]> {
    let mut counts: BTreeMap<_, BTreeMap<[u8; 16], usize>> = BTreeMap::new();
    for m in materials.values() {
        for (name, value) in &m.constants {
            *counts.entry((m.set.clone(), *name)).or_default().entry(*value).or_default() += 1;
        }
    }
    let most = |values: BTreeMap<[u8; 16], usize>| values.into_iter().max_by_key(|v| v.1).unwrap().0;
    counts.into_iter().map(|(key, values)| (key, most(values))).collect()
}

impl Porter<'_> {
    // ---- shader sets ----------------------------------------------------------------------

    // Whether a stock file given has the shader set: one a stock material uses, which is
    // loaded, copied in or named.
    fn stock_has_techset(&self, name: &str) -> bool {
        let key = AssetKey::new(TECHSET, name);
        self.resident.has(&key) || self.library.has(&key) || self.named.contains(&(key.ty, key.name))
    }

    fn have(&self, name: &str) -> bool {
        self.material_templates.has(&name.to_string()) && self.stock_has_techset(name)
    }

    pub(crate) fn have_techset(&mut self, name: &str) -> Result<bool> {
        Ok(self.have(name))
    }

    /// Radiant's tool shader sets (wc_tools, mc_tools), which draw nothing in game, and the
    /// HDR portal sets (hidden like them).
    fn is_tools(name: &str) -> bool {
        // (by the name this game has it: wc_tools.3x is wc_tools)
        let name = own_name(name);
        name.split('_').nth(1) == Some("tools") || name.contains("_distfalloff")
    }

    pub(crate) fn is_tools_techset(&mut self, name: &str) -> Result<bool> {
        Ok(Self::is_tools(name))
    }

    /// A stock alpha tested shader set of the same kind (wc_/mc_) with a colour picture
    /// and as few other inputs as there are: given a see-through picture, it draws nothing
    /// (no shadow either, which reads the same picture).
    pub(crate) fn invisible_techset(&self, name: &str) -> Option<String> {
        // Fewest inputs, then a plain lit one, then the last name.
        let prefix = head(name, 3);
        let mut best: Option<(i32, bool, String)> = None;
        for (cand, _) in self.material_templates.iter() {
            let Some(got) = codes_of(cand) else { continue };
            if !got.kind.starts_with(&prefix)
                || !got.extra.is_empty()
                || !got.inputs[0].starts_with('t')
                || !got.inputs.iter().any(|i| i == "c0")
                || !self.have(cand)
            {
                continue;
            }
            let score = (-(got.inputs.len() as i32), got.kind == format!("{prefix}l_sm_"), cand.clone());
            if best.as_ref().is_none_or(|b| score > *b) {
                best = Some(score);
            }
        }
        best.map(|b| b.2)
    }

    fn hiding(&self, name: &str, near: &str) -> bool {
        Self::is_tools(name) && self.invisible_techset(name).as_deref() == Some(near)
    }

    pub(crate) fn hides(&mut self, name: &str, near: &str) -> Result<bool> {
        Ok(self.hiding(name, near))
    }

    /// The same kind, blend and extras as `name`, with the fewest inputs added (dropping
    /// one is harmless: a picture the shader doesn't read).
    pub(crate) fn similar_techset(&self, name: &str) -> Option<String> {
        let want = codes_of(name)?;
        // Fewest inputs added, then most kept, then the last name.
        let mut best: Option<(i32, usize, String)> = None;
        for (cand, _) in self.material_templates.iter() {
            let Some(got) = codes_of(cand) else { continue };
            if got.kind != want.kind || got.extra != want.extra || got.inputs[0] != want.inputs[0] || !self.have(cand) {
                continue;
            }
            let kept = common(&got.inputs, &want.inputs);
            let extra = got.inputs.iter().collect::<BTreeSet<_>>().len() - kept;
            let score = (-(extra as i32), kept, cand.clone());
            if best.as_ref().is_none_or(|b| score > *b) {
                best = Some(score);
            }
        }
        best.map(|b| b.2)
    }

    /// A stock shader set to use in place of `name`: lit world and model sets keep their
    /// kind and blend and drop or add inputs (the material's missing pictures are filled
    /// in); tool sets one that draws nothing; others the one sharing the most leading name
    /// parts, and a wc_/mc_ one sharing only that the plain lit set.
    pub(crate) fn nearest_techset(&mut self, name: &str) -> Result<Option<String>> {
        if let Some(swapped) = self.techset_swaps.find(&name.to_string()) {
            return Ok(Some(swapped.clone()));
        }
        // Another game's set, or the PC's: MW2's own of that name, or the nearest to it,
        // stands in.
        let own = own_name(name);
        if own != name {
            let best = if self.have(&own) { Some(own) } else { self.nearest_techset(&own)? };
            if let Some(b) = &best {
                self.techset_swaps.set(name.to_string(), b.clone());
            }
            return Ok(best);
        }
        let mut best = if Self::is_tools(name) { self.invisible_techset(name) } else { None };
        if best.is_none() {
            best = self.similar_techset(name);
        }
        if let Some(b) = best {
            self.techset_swaps.set(name.to_string(), b.clone());
            return Ok(Some(b));
        }
        let want = split(name, '_');
        let want_set: BTreeSet<&String> = want.iter().collect();
        let mut score: (usize, i64) = (0, 0);
        for (cand, _) in self.material_templates.iter() {
            if !self.stock_has_techset(cand) {
                continue;
            }
            let parts = split(cand, '_');
            let mut lead = 0;
            while lead < want.len().min(parts.len()) && want[lead] == parts[lead] {
                lead += 1;
            }
            let part_set: BTreeSet<&String> = parts.iter().collect();
            let missing = part_set.iter().filter(|p| !want_set.contains(*p)).count() as i64;
            let sc = (lead, common(&want, &parts) as i64 - missing);
            if lead != 0 && sc > score {
                best = Some(cand.clone());
                score = sc;
            }
        }
        if (name.starts_with("wc_") || name.starts_with("mc_")) && score.0 < 2 {
            // Only "wc"/"mc" in common: plain lit.
            let lit = format!("{}l_sm_r0c0", head(name, 3));
            if self.have(&lit) {
                best = Some(lit);
            }
        }
        if let Some(b) = &best {
            self.techset_swaps.set(name.to_string(), b.clone());
        }
        Ok(best)
    }

    /// The stock shader set for a material of PC set `name` that draws its colours as `state`
    /// (drawn_state), where no stock file has a set of its own name. A name from CoD4 does
    /// not say how the set blends ("effect", "wc_unlit"), and a set that blends otherwise
    /// draws another thing: of those that blend as the material does, the one sharing the most
    /// leading name parts, then with the same alpha test, then the most parts in all.
    fn techset_drawing(&mut self, name: &str, state: Option<u32>) -> Result<Option<String>> {
        let own = own_name(name);
        if self.have(&own) {
            return Ok(Some(own));
        }
        if Self::is_tools(&own) {
            return self.nearest_techset(name);
        }
        if let Some(similar) = self.similar_techset(&own) {
            return Ok(Some(similar));
        }
        let Some(state) = state else { return self.nearest_techset(&own) };
        let want = split(&own, '_');
        let want_set: BTreeSet<&String> = want.iter().collect();
        let mut best: Option<((usize, bool, i64), String)> = None;
        for ((cand, theirs), &m) in self.templates_drawing.iter() {
            // (A water's picture is one the game makes, which another material has none of.)
            if theirs & BLEND != state & BLEND || !self.stock_has_techset(cand) || has_water(self.st, m) {
                continue;
            }
            let parts = split(cand, '_');
            let lead = want.iter().zip(&parts).take_while(|(a, b)| a == b).count();
            let missing = parts.iter().collect::<BTreeSet<_>>().iter().filter(|p| !want_set.contains(**p)).count();
            let score = (lead, *theirs == state, common(&want, &parts) as i64 - missing as i64);
            if lead != 0 && best.as_ref().is_none_or(|b| score > b.0) {
                best = Some((score, cand.clone()));
            }
        }
        match best {
            Some((_, name)) => Ok(Some(name)),
            None => self.nearest_techset(&own),
        }
    }

    /// Gives material `d` a stock shader set of its own, where the one its PC set `ts` became
    /// is another.
    fn give_techset(&mut self, d: NodeId, name: &str) -> Result<()> {
        let made = match self.given_techsets.get(name) {
            Some(&made) => made,
            None => {
                let key = AssetKey::new(TECHSET, name);
                let made = if self.resident.has(&key) || self.named.contains(&(key.ty.clone(), key.name.clone())) {
                    self.reference(TECHSET, name)?
                } else {
                    let src = self.library.find(&key);
                    let src = *src.ok_or_else(|| port_error(format!("no stock shader set {name}")))?;
                    self.stock_copy(src)?
                };
                self.done.insert(made);
                self.given_techsets.insert(name.to_string(), made);
                made
            }
        };
        self.st.set_child(d, "techniqueSet", Some(made));
        self.st.set_ptr(d, "techniqueSet", FOLLOWING)
    }

    pub(crate) fn pre_material_technique_set(&mut self, d: NodeId) -> Result<bool> {
        let mut name = query::asset_name(self.st, d).unwrap_or_default();
        if name.starts_with(',') {
            name.remove(0); // the PC file only names it too
        }
        self.pc_techsets.entry(d).or_insert_with(|| name.clone());
        loop {
            let key = AssetKey::new(TECHSET, name.clone());
            if self.resident.has(&key) || self.named.contains(&(key.ty.clone(), name.clone())) {
                let made = self.reference(TECHSET, &name)?;
                self.replace(d, made)?;
                return Ok(true);
            }
            if let Some(&src) = self.library.find(&key) {
                let made = self.copy_in(src)?;
                self.replace(d, made)?;
                return Ok(true);
            }
            let near = self.nearest_techset(&name)?;
            let Some(near) = near.filter(|n| *n != name) else {
                return Err(port_error(format!("no 360 shader set {name} in the stock files given")));
            };
            if self.hiding(&name, &near) {
                self.invisible_ts.insert(d);
            }
            let s = self.st.make_str(near.clone());
            self.st.set_child(d, "name", Some(s));
            name = near;
        }
    }

    // A shader set's techniques, or None for a set that is only a name (most stock maps
    // only name the sets common_mp has: every technique empty). `seen`: the sets it was
    // remapped from.
    fn techniques(&mut self, ts: Option<NodeId>, seen: &mut HashSet<NodeId>) -> Result<Option<NodeId>> {
        let Some(ts) = ts else { return Ok(None) };
        if !seen.insert(ts) {
            return Err(Error::new("a shader set is remapped to itself"));
        }
        let c = self.st.child(ts, "remappedTechniqueSet");
        if let Some(rm) = query::deref_struct(self.st, c)?
            && let Some(t) = self.techniques(Some(rm), seen)?
        {
            return Ok(Some(t));
        }
        let c = self.st.child(ts, "techniques");
        let techs = query::deref(self.st, c)?;
        match self.st.as_ptr_list(techs) {
            Some(list) if list.items.iter().any(Option::is_some) => Ok(techs),
            _ => Ok(None),
        }
    }

    /// Whether stock shader set `name` (or the one it is remapped to) has the technique, or
    /// nothing when no stock file given has it.
    pub(crate) fn techset_has(&mut self, name: &str, technique: i32) -> Result<Option<bool>> {
        if name.is_empty() {
            return Ok(None);
        }
        let name = query::without_commas(name);
        if let Some(&known) = self.techset_has_cache.get(&(name.clone(), technique)) {
            return Ok(known);
        }
        if self.stock_techniques.is_none() {
            // Stock shader sets by name, the copies that carry their techniques: reached
            // through the stock materials using them.
            self.stock_techniques = Some(Default::default());
            let stock: Vec<(AssetKey, NodeId)> = self
                .library
                .iter()
                .chain(self.resident.iter())
                .chain(self.common_materials.iter())
                .map(|(k, &v)| (k.clone(), v))
                .collect();
            for (k, v) in stock {
                let ts = match k.ty.as_str() {
                    "Material" => {
                        let c = self.st.child(v, "techniqueSet");
                        query::deref_struct(self.st, c)?
                    }
                    TECHSET => Some(v),
                    _ => None,
                };
                if let Some(techs) = self.techniques(ts, &mut HashSet::new())? {
                    let n = ts.and_then(|ts| query::asset_name(self.st, ts)).unwrap_or_default();
                    let n = query::without_commas(&n);
                    let items = self.st.ptr_list(techs).items.clone();
                    if let Some(map) = self.stock_techniques.as_mut() {
                        map.entry(n).or_insert(items);
                    }
                }
            }
        }
        let out = self.stock_techniques.as_ref().and_then(|map| map.get(&name)).map(|items| {
            usize::try_from(technique).ok().and_then(|t| items.get(t)).is_some_and(Option::is_some)
        });
        self.techset_has_cache.insert((name, technique), out);
        Ok(out)
    }

    // ---- materials ------------------------------------------------------------------------

    /// The face culling a PC material draws itself with (the most common over its drawing
    /// passes: 4 up to the debug views at 44; 0-3 are depth and shadow passes, which some
    /// materials draw two-sided), or nothing.
    pub(crate) fn pc_cull_of(&mut self, d: NodeId) -> Result<Option<u32>> {
        let words = query::state_words(self.st, self.st.child(d, "stateBitsTable"));
        let Some(words) = words.filter(|w| !w.is_empty()) else { return Ok(None) };
        let entry = self.st.bytes(d, "stateBitsEntry")?;
        let mut votes = Vec::new();
        for &e in entry.iter().take(44).skip(4) {
            if let Some(w) = words.get(usize::from(e)) {
                votes.push((w.0 >> 14) & 3);
            }
        }
        Ok(most_common(&votes))
    }

    pub(crate) fn pre_material(&mut self, d: NodeId) -> Result<bool> {
        // (Name: one shared with another asset.)
        let own_name = query::asset_name(self.st, d);
        let shared = query::name(self.st, d);
        let name = own_name.or(shared).unwrap_or_default();
        if let Some(loaded) = name.strip_prefix(',') {
            // The PC file only names it (the game has it loaded): so does the 360 file.
            let made = self.reference("Material", loaded)?;
            self.replace(d, made)?;
            return Ok(true);
        }
        let mut own = false;
        let table = self.st.child(d, "textureTable");
        if let Some(tt) = self.st.as_array(table) {
            for t in tt.items.clone().into_iter().flatten() {
                if !self.st.is_struct(Some(t)) {
                    continue;
                }
                if let Some(u) = query::embedded(self.st, t, "u") {
                    let c = self.st.child(u, "image");
                    if let Some(image) = query::deref_struct(self.st, c)? {
                        let iname = query::asset_name(self.st, image).unwrap_or_default();
                        own |= self.in_iwd(&iname);
                    }
                }
            }
        }
        if self.resident.has(&AssetKey::new("Material", name.clone())) && !own {
            // The game has it loaded and the map brings no pictures of its own for it (a
            // map's $levelbriefing does, so it gets its own copy).
            let made = self.reference("Material", &name)?;
            self.replace(d, made)?;
            return Ok(true);
        }
        let c = self.st.child(d, "techniqueSet");
        let ts = query::deref_struct(self.st, c)?;
        let mut tsname = match ts {
            Some(ts) => query::asset_name(self.st, ts).unwrap_or_default(),
            None => String::new(),
        };
        if tsname.starts_with(',') {
            tsname.remove(0); // converted to a reference already
        }
        // (The PC's name: the set may have become a stock one already.)
        let orig_ts = ts.and_then(|ts| self.pc_techsets.get(&ts)).unwrap_or(&tsname).clone();
        self.pc_material_sets.insert(d, self::own_name(&orig_ts));
        let state = drawn_state(self.st, d, 44);
        let mut tpl = None;
        if let Some(ts) = ts
            && !orig_ts.is_empty()
            && let Some(near) = self.techset_drawing(&orig_ts, state)?
        {
            let hidden = self.hiding(&orig_ts, &near);
            if near != tsname {
                let c = self.st.child(d, "techniqueSet");
                if tsname == orig_ts && c == Some(ts) && !self.done.contains(&ts) {
                    // Not converted yet, and held here: it becomes that set.
                    self.pc_techsets.insert(ts, orig_ts.clone());
                    let s = self.st.make_str(near.clone());
                    self.st.set_child(ts, "name", Some(s));
                } else {
                    self.give_techset(d, &near)?;
                }
            }
            if hidden {
                self.invisible.insert(d);
            }
            if near != orig_ts {
                self.material_swaps.insert((orig_ts.clone(), near.clone()));
            }
            tsname = near;
            // One drawn with the solid things too, or as this one with the see-through: the two
            // draw their passes otherwise, and the game's list of the see-through models a view
            // has is an eighth of the solid ones' (1024 bytes) and leaves out what does not fit.
            let info = self.st.sub(d, "info")?;
            let solid = self.st.int(info, "sortKey")? < LIT_DECAL;
            tpl = state
                .and_then(|state| {
                    self.templates_ordered
                        .find(&(tsname.clone(), state, solid))
                        .or_else(|| self.templates_drawing.find(&(tsname.clone(), state)))
                })
                .or_else(|| self.material_templates.find(&tsname))
                .copied();
        }
        // A stock material of the same name and shader set: its own render state (culling,
        // draw order), not that of another one sharing the set.
        let key = AssetKey::new("Material", name.clone());
        let same = self.library.find(&key).or_else(|| self.common_materials.find(&key)).copied();
        if let Some(same) = same
            && !tsname.is_empty()
        {
            let c = self.st.child(same, "techniqueSet");
            if let Some(sts) = query::deref_struct(self.st, c)? {
                let sn = query::without_commas(&query::asset_name(self.st, sts).unwrap_or_default());
                if sn == tsname {
                    tpl = Some(same);
                }
            }
        }
        if ts.is_some_and(|ts| self.invisible_ts.contains(&ts)) {
            self.invisible.insert(d);
        }
        let Some(tpl) = tpl else {
            return Err(port_error(format!("material {name}: no stock 360 material uses shader set {tsname}")));
        };
        // PC render state means nothing to the 360: it comes from the template, all but its
        // face culling and its use of the depth buffer (the same bits on both). A solid thing
        // with a decal's offset shows through what is in front of it, and glass that writes
        // depth hides what is drawn after it.
        // (An invisible one is drawn as its template is: its alpha test is what hides it.)
        let hidden = self.invisible.contains(&d);
        if let Some(depth) = depth_state(self.st, d, 44).filter(|_| !hidden) {
            self.pc_depth.insert(d, depth);
        }
        if let Some(cull) = self.pc_cull_of(d)?
            && (cull == 1 || cull == 3)
        {
            self.pc_cull.insert(d, cull);
        }
        // Nor its alpha test, where the PC has none and the template blends the same.
        if !hidden
            && let (Some(ours), Some(theirs)) = (state, drawn_state(self.st, tpl, 33))
            && ours & BLEND == theirs & BLEND
            && ours & ALPHA_TEST == NO_ALPHA_TEST
            && theirs & ALPHA_TEST != NO_ALPHA_TEST
        {
            self.not_alpha_tested.insert(d);
        }
        self.st.pop_child(d, "stateBitsTable");
        self.material_template.insert(d, tpl);
        // The PC's draw order (sort key) means the same on the 360. Kept unless the shader
        // set hides it, or stock uses the key only for the other kind of set (with the lit
        // technique: sort keys 0-33; without: 34 and up; the game sorts one key's materials
        // by that technique's shaders).
        if self.stock_sort_keys.is_none() {
            self.stock_sort_keys = Some(Default::default());
            let stock: Vec<(AssetKey, NodeId)> = self
                .library
                .iter()
                .chain(self.resident.iter())
                .chain(self.common_materials.iter())
                .map(|(k, &v)| (k.clone(), v))
                .collect();
            for (k, v) in stock {
                if k.ty != "Material" {
                    continue;
                }
                let c = self.st.child(v, "techniqueSet");
                let sts = query::deref_struct(self.st, c)?;
                let sname = match sts {
                    Some(sts) => query::asset_name(self.st, sts).unwrap_or_default(),
                    None => String::new(),
                };
                let lit = self.techset_has(&sname, 9)?;
                let info = self.st.sub(v, "info")?;
                let sort = self.st.int(info, "sortKey")?;
                if let Some(keys) = self.stock_sort_keys.as_mut() {
                    keys.entry(sort).or_default().insert(lit.map_or(-1, i32::from));
                }
            }
        }
        let info = self.st.sub(d, "info")?;
        let mut sort = self.st.int(info, "sortKey")?;
        if let Some(stock) = self.stock_drawn.get(&name.to_ascii_lowercase())
            && stock.set == self::own_name(&orig_ts)
            && (sort < LIT_DECAL) == (stock.sort < LIT_DECAL)
        {
            sort = stock.sort;
        }
        let sides = self.stock_sort_keys.as_ref().and_then(|keys| keys.get(&sort)).cloned();
        if !self.invisible.contains(&d)
            && !orig_ts.contains("_distfalloff")
            && let Some(mut known) = sides
        {
            let ours = self.techset_has(&tsname, 9)?;
            known.remove(&-1);
            match ours {
                Some(ours) if !known.is_empty() && known != BTreeSet::from([i32::from(ours)]) => {
                    let tinfo = self.st.sub(tpl, "info")?;
                    let theirs = self.st.int(tinfo, "sortKey")?;
                    if sort != theirs {
                        self.sort_key_kind_swapped.push(SortKeySwap { material: name, pc: sort, stock: theirs });
                    }
                }
                _ => {
                    self.pc_sort.insert(d, sort);
                }
            }
        }
        Ok(false)
    }

    pub(crate) fn post_material(&mut self, d: NodeId) -> Result<()> {
        let tpl =
            self.material_template.remove(&d).ok_or_else(|| Error::new("a material converted without its template"))?;
        for k in ["stateBitsEntry", "stateBitsCount", "stateFlags", "cameraRegion", "stateBitsTable", "unknown"] {
            let from = self.st.bytes(tpl, k)?.to_vec();
            copy_into(self.st.bytes_mut(d, k)?, &from)?;
        }
        let info = self.st.sub(d, "info")?;
        let tinfo = self.st.sub(tpl, "info")?;
        let sort = match self.pc_sort.remove(&d) {
            Some(sort) => sort,
            None => self.st.int(tinfo, "sortKey")?,
        };
        self.st.set(info, "sortKey", sort)?;
        // The game builds drawSurf itself when it registers the material; stock 360 files
        // always hold zero here (the PC keeps its own bit layout).
        {
            let from = self.st.bytes(tinfo, "drawSurf")?.to_vec();
            copy_into(self.st.bytes_mut(info, "drawSurf")?, &from)?;
        }
        let mut c = self.st.child(tpl, "stateBitsTable");
        if let Some(r) = self.st.as_ref(c) {
            c = if r.rel == 0 { r.target } else { None };
        }
        let Some(mut c) = c else {
            return Err(port_error("a template material's render state can't be copied"));
        };
        let words = query::state_words(self.st, Some(c)).unwrap_or_default();
        let culls: Vec<u32> = self
            .st
            .bytes(d, "stateBitsEntry")?
            .iter()
            .filter_map(|&e| words.get(usize::from(e)).map(|w| (w.0 >> 14) & 3))
            .collect();
        let main = most_common(&culls);
        // (Only where the template draws mostly otherwise: a same-named stock material
        // drawing two-sided already keeps its own state.)
        if let Some(cull) = self.pc_cull.remove(&d)
            && main.is_some_and(|m| m != cull)
        {
            c = query::with_cull(self.st, Some(c), cull)?;
            self.two_sided += 1;
        }
        if self.not_alpha_tested.remove(&d) {
            c = query::with_state(self.st, Some(c), ALPHA_TEST, NO_ALPHA_TEST)?;
        }
        if let (Some(ours), Some(theirs)) = (self.pc_depth.remove(&d), depth_state(self.st, tpl, 33))
            && ours != theirs
        {
            c = self.with_depth(d, c, theirs, ours)?;
            let mut flags = self.st.int(d, "stateFlags")? & !(FLAG_DECAL | FLAG_WRITES_DEPTH);
            if ours & DEPTH_OFFSET != 0 {
                flags |= FLAG_DECAL;
            }
            if ours & DEPTH_WRITE != 0 {
                flags |= FLAG_WRITES_DEPTH;
            }
            self.st.set(d, "stateFlags", flags)?;
            self.depth_kept += 1;
        }
        self.st.set_child(d, "stateBitsTable", Some(c));
        self.st.set_ptr(d, "stateBitsTable", FOLLOWING)?;
        let hidden = self.invisible.remove(&d);
        let name = query::asset_name(self.st, d).unwrap_or_default();
        if hidden {
            // Its own pictures go: every one the shader set reads is a stand-in, the colour
            // one see-through.
            let empty = self.st.make_array(Vec::new());
            self.st.set_child(d, "textureTable", Some(empty));
            self.st.set_ptr(d, "textureTable", FOLLOWING)?;
            self.st.set(d, "textureCount", 0)?;
            if !self.invisible_materials.contains(&name) {
                self.invisible_materials.push(name.clone());
            }
        }
        self.fill_constants(d, tpl)?;
        self.cube_stand_ins(d, tpl)?;
        self.fill_textures(d, tpl, &name, hidden)
    }

    // A copy of state table `c` of converted material `d` whose drawing passes with depth bits
    // `from` have `to`. A state the depth and shadow passes (0-3) use as well stays theirs,
    // and the drawing passes get one of their own.
    fn with_depth(&mut self, d: NodeId, c: NodeId, from: u32, to: u32) -> Result<NodeId> {
        let lf = self.st.as_leaf(Some(c)).ok_or_else(|| Error::new("a render state table that is not plain data"))?;
        let (t, big) = (lf.t, lf.big);
        let mut raw = lf.raw.clone();
        let mut entry = self.st.bytes(d, "stateBitsEntry")?.to_vec();
        for state in 0..raw.len() / 8 {
            let word = load(&raw[state * 8 + 4..], 4, big) as u32;
            let uses = |e: &u8| usize::from(*e) == state;
            if word & DEPTH != from || !entry.iter().skip(4).any(uses) {
                continue;
            }
            let mut at = state;
            if entry.iter().take(4).any(uses) {
                at = raw.len() / 8;
                raw.extend_from_within(state * 8..state * 8 + 8);
                let new = u8::try_from(at).map_err(|_| Error::new("a material with too many render states"))?;
                entry.iter_mut().skip(4).filter(|e| usize::from(**e) == state).for_each(|e| *e = new);
            }
            store(&mut raw[at * 8 + 4..at * 8 + 8], 4, u64::from(word & !DEPTH | to), big);
        }
        self.st.bytes_mut(d, "stateBitsEntry")?.copy_from_slice(&entry);
        let states = raw.len() / 8;
        self.st.set(d, "stateBitsCount", states as i64)?;
        Ok(self.st.make_leaf(t, states as i64, raw, big))
    }

    // The name hashes of the material constants the shader set of stock material `tpl` reads.
    fn constants_read(&mut self, tpl: NodeId) -> Result<BTreeSet<u32>> {
        let c = self.st.child(tpl, "techniqueSet");
        let Some(ts) = query::deref_struct(self.st, c)? else { return Ok(BTreeSet::new()) };
        let name = query::without_commas(&query::asset_name(self.st, ts).unwrap_or_default());
        if let Some(known) = self.shader_constants.get(&name) {
            return Ok(known.clone());
        }
        self.techset_has(&name, 0)?; // (finds the stock sets' techniques)
        let techniques = self.stock_techniques.as_ref().and_then(|map| map.get(&name)).cloned();
        let mut read = BTreeSet::new();
        for technique in techniques.unwrap_or_default() {
            let Some(technique) = query::deref(self.st, technique)? else { continue };
            let passes: Vec<NodeId> = collect(self.st, Roots::One(Some(technique)))?
                .into_iter()
                .filter(|&n| self.st.as_struct(Some(n)).is_some_and(|s| s.ty.name() == "MaterialPass"))
                .collect();
            if passes.is_empty() {
                return Err(port_error(format!("shader set {name}: a technique without its passes")));
            }
            for pass in passes {
                let args = self.st.child(pass, "args");
                let args = query::deref(self.st, args)?;
                for n in collect(self.st, Roots::One(args))? {
                    if !self.st.as_struct(Some(n)).is_some_and(|s| s.ty.name() == "MaterialShaderArgument") {
                        continue;
                    }
                    // A material's constant, for the vertex (0) or the pixel shader (6).
                    if matches!(self.st.int(n, "type")?, 0 | 6) {
                        let u = self.st.sub(n, "u")?;
                        let big = self.st.st(u).big;
                        let hash = self.st.data(u).get(..4).ok_or_else(|| Error::new("a shader argument cut short"))?;
                        read.insert(load(hash, 4, big) as u32);
                    }
                }
            }
        }
        self.shader_constants.insert(name, read.clone());
        Ok(read)
    }

    /// The constants the shader set of stock material `tpl` reads and `have` (name hashes)
    /// lacks, for converted material `of[0]` with the decal layers after it: entries of 32
    /// bytes (name hash, 12 of name, four numbers), big-endian. The game looks a constant up
    /// by its hash from where the last was found and checks no end: without it, it reads on
    /// through memory to whatever holds that number, which takes milliseconds a draw and
    /// gives the shader what comes after.
    pub(crate) fn constants_lacking(
        &mut self,
        have: &BTreeSet<u32>,
        tpl: NodeId,
        of: &[NodeId],
    ) -> Result<Vec<[u8; 32]>> {
        let mut lacking = self.constants_read(tpl)?;
        lacking.retain(|h| !have.contains(h));
        if lacking.is_empty() {
            return Ok(Vec::new());
        }
        let theirs = self.constant_table(tpl)?.map(|t| self.st.leaf(t).raw.clone()).unwrap_or_default();
        let c = self.st.child(tpl, "techniqueSet");
        let tpl_set = query::deref_struct(self.st, c)?.and_then(|ts| query::asset_name(self.st, ts));
        let tpl_set = query::without_commas(&tpl_set.unwrap_or_default());
        let mut out = Vec::new();
        for entry in theirs.chunks_exact(32) {
            if lacking.remove(&(load(entry, 4, true) as u32)) {
                let mut entry: [u8; 32] = entry.try_into().unwrap();
                let (constant, layer) = layer_constant(&entry[4..16]);
                if let Some(&m) = of.get(layer)
                    && let Some(value) = self.lacking_value(m, &tpl_set, constant)
                {
                    entry[16..].copy_from_slice(&value);
                }
                out.push(entry);
            }
        }
        if let Some(hash) = lacking.first() {
            return Err(port_error(format!("a stock material lacks constant {hash:08X}, which its shader set reads")));
        }
        self.constants_filled.0 += 1;
        self.constants_filled.1 += out.len();
        Ok(out)
    }

    // A constant converted material `m` lacks: as the game's own material of that name has it,
    // if its shader set is the one the PC material had; else the value that does nothing; else
    // the one most stock materials have with the set (the PC material's, else `tpl_set`).
    fn lacking_value(&mut self, m: NodeId, tpl_set: &str, constant: [u8; 12]) -> Option<[u8; 16]> {
        let set = self.pc_material_sets.get(&m).cloned().unwrap_or_default();
        let name = query::asset_name(self.st, m).unwrap_or_default().to_ascii_lowercase();
        let same = self.stock_drawn.get(&name).filter(|s| s.set == set);
        if let Some(value) = same.and_then(|s| s.constants.get(&constant)) {
            return Some(*value);
        }
        if let Some(idle) = idle_constant(&constant) {
            let mut value = [0; 16];
            for (at, number) in value.chunks_exact_mut(4).zip(idle) {
                store_f32(at, number, true);
            }
            return Some(value);
        }
        let usual = |set: &str| self.stock_usual.get(&(set.to_string(), constant)).copied();
        usual(&set).or_else(|| usual(tpl_set))
    }

    pub(crate) fn constant_table(&mut self, m: NodeId) -> Result<Option<NodeId>> {
        let c = self.st.child(m, "constantTable");
        Ok(query::deref(self.st, c)?.filter(|&n| self.st.is_leaf(Some(n))))
    }

    // Gives converted material `d` every constant its shader set reads, its table in the
    // order of the hashes, in which the game looks them up.
    fn fill_constants(&mut self, d: NodeId, tpl: NodeId) -> Result<()> {
        let table = self.constant_table(d)?;
        let raw = table.map(|t| self.st.leaf(t).raw.clone()).unwrap_or_default();
        let mut entries: Vec<[u8; 32]> = raw.chunks_exact(32).map(|e| e.try_into().unwrap()).collect();
        let hash = |e: &[u8; 32]| load(e, 4, true) as u32;
        let have = entries.iter().map(hash).collect();
        let lacking = self.constants_lacking(&have, tpl, &[d])?;
        if lacking.is_empty() && entries.is_sorted_by_key(hash) {
            return Ok(());
        }
        entries.extend(lacking);
        entries.sort_by_key(hash);
        let like = match table {
            Some(t) => Some(t),
            None => self.constant_table(tpl)?,
        };
        let t = like.and_then(|l| self.st.leaf(l).t);
        let made = self.st.make_leaf(t, entries.len() as i64, entries.concat(), true);
        self.st.set_child(d, "constantTable", Some(made));
        self.st.set_ptr(d, "constantTable", FOLLOWING)?;
        self.st.set(d, "constantCount", entries.len() as i64)
    }

    /// Gives material `d` every picture its shader set reads (as stock material `tpl`, of
    /// the same set, has them) that it lacks: a swapped-in set can want one the PC material
    /// never had, and a shader without its picture draws nothing. Stand-ins: a flat normal
    /// map, no shine, magenta colour.
    pub(crate) fn fill_textures(&mut self, d: NodeId, tpl: NodeId, name: &str, invisible: bool) -> Result<()> {
        let table = self.st.child(d, "textureTable");
        let mut items: Vec<Option<NodeId>> = self.st.as_array(table).map(|a| a.items.clone()).unwrap_or_default();
        let mut have = BTreeSet::new();
        for e in items.iter().flatten().copied() {
            if self.st.is_struct(Some(e)) {
                have.insert(self.st.u(e, "nameHash")? as u32);
            }
        }
        let image_info = self.x.infos.get("GfxImage").map(|&i| &self.x.structs[i]);
        let image_info = image_info.ok_or_else(|| Error::new("the 360's rules have no GfxImage"))?;
        let image_type = crate::tree::Ty::new(self.x, image_info.ctype);
        let image_asset: &'static str = &image_info.name;
        let mut added = Vec::new();
        let theirs = self.st.child(tpl, "textureTable");
        let theirs = self.st.as_array(theirs).map(|a| a.items.clone()).unwrap_or_default();
        for e in theirs.into_iter().flatten() {
            if !self.st.is_struct(Some(e)) || have.contains(&(self.st.u(e, "nameHash")? as u32)) {
                continue;
            }
            let u = query::embedded(self.st, e, "u");
            let img = match u {
                Some(u) => {
                    let c = self.st.child(u, "image");
                    query::deref_struct(self.st, c)?
                }
                None => None,
            };
            let iname = match img {
                Some(img) => query::asset_name(self.st, img).unwrap_or_default(),
                None => String::new(),
            };
            let iname = query::without_commas(&iname);
            let semantic = self.st.int(e, "semantic")?;
            let made = if semantic == 5 {
                self.reference("GfxImage", "$identitynormalmap")?
            } else if semantic == 8 {
                self.reference("GfxImage", "$black")?
            } else if invisible {
                let blank = self.st.zero(image_type, true);
                let made = self.see_through(blank, &format!("~invisible_{}", self.invisible_materials.len()))?;
                self.st.st_mut(made).asset = image_asset;
                made
            } else if iname.starts_with('$')
                && (self.resident.has(&AssetKey::new("GfxImage", iname.clone()))
                    || self.named.contains(&("GfxImage".to_string(), iname.clone())))
            {
                self.reference("GfxImage", &iname)?
            } else {
                let blank = self.st.zero(image_type, true);
                let made = self.magenta(blank, Some(format!("~magenta_{}", self.magenta_materials.len())))?;
                self.st.st_mut(made).asset = image_asset;
                if !self.magenta_materials.iter().any(|m| m == name) {
                    self.magenta_materials.push(name.to_string());
                }
                made
            };
            let entry = self.st.copy(e)?;
            let mu = self.st.sub(entry, "u")?;
            let big = self.st.st(mu).big;
            let data = self.st.data_mut(mu);
            data.fill(0);
            if data.len() < 4 {
                return Err(Error::new("a material's picture slot is too small"));
            }
            store(data, 4, u64::from(FOLLOWING), big);
            self.st.st_mut(mu).used.clear();
            let ch = self.st.make_children();
            self.st.children_mut(ch).set("image", Some(made), &[]);
            self.st.st_mut(mu).set_ch(Some(ch));
            added.push(Some(entry));
        }
        if added.is_empty() {
            return Ok(());
        }
        items.extend(added);
        let mut keyed = Vec::with_capacity(items.len());
        for item in items {
            let hash = match item.filter(|&n| self.st.is_struct(Some(n))) {
                Some(n) => self.st.u(n, "nameHash")?,
                None => return Err(Error::new("a material's picture table holds something else")),
            };
            keyed.push((hash, item));
        }
        keyed.sort_by_key(|k| k.0); // stable: ties keep their order
        let items: Vec<Option<NodeId>> = keyed.into_iter().map(|(_, item)| item).collect();
        let count = items.len() as i64;
        let out = self.st.make_array(items);
        self.st.set_child(d, "textureTable", Some(out));
        self.st.set_ptr(d, "textureTable", FOLLOWING)?;
        self.st.set(d, "textureCount", count)
    }
}

/// `from` over the start of `to`.
fn copy_into(to: &mut [u8], from: &[u8]) -> Result<()> {
    to.get_mut(..from.len())
        .ok_or_else(|| Error::new("a material's render state is larger than its room"))?
        .copy_from_slice(from);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_constant_that_can_do_nothing_has_the_value_for_it() {
        assert_eq!(idle_constant(b"uvAnimParms\0"), Some([0.0; 4]));
        assert_eq!(idle_constant(b"falloffParms"), Some([0.0, 1.0, 0.0, 1.0]));
        assert_eq!(idle_constant(b"envMapParms\0"), None);
    }

    #[test]
    fn a_merged_grounds_constant_is_its_layers() {
        assert_eq!(layer_constant(b"envMapParms\0"), (*b"envMapParms\0", 0));
        assert_eq!(layer_constant(b"envMapParms2"), (*b"envMapParms\0", 2));
        assert_eq!(layer_constant(b"colorTint1\0\0"), (*b"colorTint\0\0\0", 1));
    }

    #[test]
    fn the_usual_constant_is_what_most_materials_of_the_set_have() {
        let one = |set: &str, value: u8| StockMaterial {
            set: set.to_string(),
            sort: 0,
            constants: BTreeMap::from([(*b"envMapParms\0", [value; 16])]),
        };
        let all = [("a", one("s", 9)), ("b", one("s", 4)), ("c", one("s", 4)), ("d", one("t", 7))];
        let usual = usual_constants(&all.map(|(n, m)| (n.to_string(), m)).into());
        assert_eq!(usual[&("s".to_string(), *b"envMapParms\0")], [4; 16]);
        assert_eq!(usual[&("t".to_string(), *b"envMapParms\0")], [7; 16]);
    }
}
