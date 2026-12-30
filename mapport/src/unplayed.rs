// Sound alias lists of a map that the game can never play, left out before its sounds are
// made: a map ported from another game can carry hundreds (CoD4's announcer, its faction
// music), whose sounds would take the room the game has for loaded sounds.
//
// The game plays an alias by its name, and finds that name one of three ways: whole, in an
// asset that points at the alias or names it (an effect, a model's physics, the map's
// entities), in a script or in its own code; composed by its code, a prefix and the name of
// the surface underfoot (step_run_plr_ and sand: "%s_%s", else "%s_default"); or composed by
// a script, from strings it holds or reads (the announcer: the team's voice prefix, "1mc_"
// and the line). A composed name begins as one of the strings it is made from begins. So an
// alias is left out when nothing names it whole, no alias that can play chains to it, and
// its first word, up to the first underscore, begins no word of any text the game holds:
// the map's scripts and assets, the stock files' (their scripts, tables and aliases), the
// executable's strings.
//
// Without the game's executable beside the stock files nothing is left out: its strings
// are where the names its code composes begin.

use crate::error::Result;
use crate::porter::Porter;
use crate::query::{alias_name, each_held, rawfile_text};
use crate::stock::{entry_asset, entry_type};
use crate::tree::{NodeId, Roots, Store, for_each};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// The words of a text: its runs of letters, digits and underscores, lower case.
fn words(text: &str, into: &mut BTreeSet<String>) {
    for w in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
        if !w.is_empty() {
            into.insert(w.to_ascii_lowercase());
        }
    }
}

/// A name's first word: up to its first underscore, or to a character no word has (the
/// texts are cut into words there, so a name is too).
fn first_word(name: &str) -> &str {
    name.split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or(name)
}

/// The text runs of a binary, as `strings` finds them (3 printable bytes or more).
fn binary_words(bytes: &[u8], into: &mut BTreeSet<String>) {
    let mut start = None;
    for (i, &b) in bytes.iter().chain(std::iter::once(&0)).enumerate() {
        if (0x20..0x7F).contains(&b) {
            start.get_or_insert(i);
        } else if let Some(s) = start.take()
            && i - s >= 3
        {
            words(&String::from_utf8_lossy(&bytes[s..i]), into);
        }
    }
}

/// What the assets reached from `roots` hold: the words of their strings, and the alias
/// lists they point at.
fn held(st: &mut Store, roots: Roots, words_of: &mut BTreeSet<String>, pointed: &mut HashSet<NodeId>) -> Result<()> {
    for_each(st, roots, |st, n| {
        let Some(ch) = st.as_struct(Some(n)).and_then(|s| s.ch()) else { return Ok(()) };
        for (_, c) in &st.children(ch).items {
            for x in each_held(st, *c) {
                let Some(x) = x else { continue };
                if let Some(s) = st.as_str(Some(x)) {
                    words(&s.b, words_of);
                } else if let Some(r) = st.as_ref(Some(x)) {
                    let mut t = r.target;
                    if let Some(slot) = st.as_slot(t) {
                        t = slot.asset;
                    }
                    if let Some(s) = st.as_str(t) {
                        words(&s.b, words_of);
                    } else if let Some(t) = t.filter(|&t| st.is_struct(Some(t))) {
                        pointed.insert(t);
                    }
                } else if st.as_struct(Some(x)).is_some_and(|o| o.is_asset_named("snd_alias_list_t")) {
                    pointed.insert(x);
                }
            }
        }
        Ok(())
    })
}

impl Porter<'_> {
    pub(crate) fn drop_unplayable_aliases(&mut self) -> Result<()> {
        // The map's own, but for its alias lists and their sounds, which would name
        // themselves.
        let mut aliases: Vec<(NodeId, NodeId, String)> = Vec::new();
        let mut others: Vec<NodeId> = Vec::new();
        for &e in &self.root.assets {
            let asset = entry_asset(self.st, e).filter(|&a| self.st.is_struct(Some(a)));
            match asset {
                Some(a) if self.st.as_struct(Some(a)).is_some_and(|o| o.is_asset_named("snd_alias_list_t")) => {
                    if let Some(name) = alias_name(self.st, a).filter(|n| !n.is_empty() && !n.starts_with(',')) {
                        aliases.push((e, a, name));
                    }
                }
                _ if entry_type(self.st, e) == "loaded_sound" => {}
                _ => others.push(e),
            }
        }
        if aliases.is_empty() {
            return Ok(());
        }
        let Some(game) = self.refs.iter().find(|f| f.resident).and_then(|f| f.path.parent()) else {
            return Ok(());
        };
        let Ok(exe) = std::fs::read(game.join("default_mp.xex")) else {
            self.say("  sound aliases: the game's executable isn't with the stock files, so none is left out")?;
            return Ok(());
        };
        let mut known: BTreeSet<String> = BTreeSet::new();
        binary_words(&exe, &mut known);
        let mut pointed: HashSet<NodeId> = HashSet::new();
        // The stock files': the resident ones run with the map, every one's aliases tell
        // the names the game composes.
        for f in self.refs.clone() {
            if f.resident {
                held(self.st, Roots::Entries(&f.tree.assets), &mut known, &mut pointed)?;
                for &e in &f.tree.assets {
                    if entry_type(self.st, e) == "rawfile"
                        && let Some(a) = entry_asset(self.st, e).filter(|&a| self.st.is_struct(Some(a)))
                    {
                        words(&rawfile_text(self.st, a)?, &mut known);
                    }
                }
            }
        }
        for (name, _) in self.stock_aliases.iter() {
            words(name, &mut known);
        }
        held(self.st, Roots::Entries(&others), &mut known, &mut pointed)?;
        for &e in &others {
            if entry_type(self.st, e) == "rawfile"
                && let Some(a) = entry_asset(self.st, e).filter(|&a| self.st.is_struct(Some(a)))
            {
                words(&rawfile_text(self.st, a)?, &mut known);
            }
        }
        let starts: BTreeSet<&str> = known.iter().map(|w| first_word(w)).collect();
        // The aliases that can play, and those they chain to, until no more are found.
        let mut live: Vec<bool> = aliases
            .iter()
            .map(|(_, a, name)| {
                let name = name.to_ascii_lowercase();
                pointed.contains(a) || known.contains(&name) || starts.contains(first_word(&name))
            })
            .collect();
        let by_name: BTreeMap<String, usize> =
            aliases.iter().enumerate().map(|(i, (_, _, n))| (n.to_ascii_lowercase(), i)).collect();
        let mut todo: Vec<usize> = (0..aliases.len()).filter(|&i| live[i]).collect();
        while let Some(i) = todo.pop() {
            let mut linked = BTreeSet::new();
            let head = self.st.child(aliases[i].1, "head");
            let head = self.st.as_ref(head).map_or(head, |r| r.target);
            for h in each_held(self.st, head).into_iter().flatten() {
                for k in ["secondaryAliasName", "chainAliasName"] {
                    if let Some(s) = self.st.as_str(self.st.child(h, k)) {
                        linked.insert(s.b.to_ascii_lowercase());
                    }
                }
            }
            for n in linked {
                if let Some(&j) = by_name.get(&n)
                    && !live[j]
                {
                    live[j] = true;
                    todo.push(j);
                }
            }
        }
        let gone: HashSet<NodeId> = aliases.iter().zip(&live).filter(|(_, l)| !**l).map(|(x, _)| x.0).collect();
        if gone.is_empty() {
            return Ok(());
        }
        let mut by_word: BTreeMap<String, usize> = BTreeMap::new();
        for ((_, _, name), _) in aliases.iter().zip(&live).filter(|(_, l)| !**l) {
            *by_word.entry(first_word(name).to_ascii_lowercase()).or_insert(0) += 1;
        }
        self.root.assets.retain(|e| !gone.contains(e));
        let words: Vec<String> = by_word.iter().map(|(w, n)| format!("{w}_ {n}")).collect();
        self.say(&format!(
            "  {} sound aliases left out, which the game never plays: nothing names them, nor begins a name as they begin ({})",
            gone.len(),
            words.join(", ")
        ))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_and_first_words() {
        let mut w = BTreeSet::new();
        words(r#"level.voice = getteamvoiceprefix( "axis" ) + "1mc_"; playSound("Elm_Metal_Stress");"#, &mut w);
        assert!(w.contains("1mc_") && w.contains("elm_metal_stress") && w.contains("getteamvoiceprefix"));
        assert_eq!(first_word("iw3_ru_1mc_attack"), "iw3");
        assert_eq!(first_word("rocket"), "rocket");
        assert_eq!(first_word("_default"), "");
    }

    #[test]
    fn a_binary_s_text_runs() {
        let mut w = BTreeSet::new();
        binary_words(b"\x00\x01step_run_plr\x00ab\x00%s_%s\x90land_plr", &mut w);
        assert!(w.contains("step_run_plr") && w.contains("land_plr") && w.contains("s_"));
        assert!(!w.contains("ab"));
    }
}
