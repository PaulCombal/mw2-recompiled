// The curated mods the MODS screen's BROWSE lists: index.toml, which the mods repository
// (https://github.com/PaulCombal/mw2-recompiled-mods) builds and GitHub Pages serves, one
// [[mod]] table a mod; a mod installed from it, its zip's SHA-256 checked against the
// index's before anything is unpacked. MW2_MODS_INDEX names another index, a mirror's or
// a test's (file:// needs curl, as download.rs says).
//
// The index and a mod's mod.toml are read by one reader of the TOML they are written in
// and no more: `key = "basic string"` lines, [[mod]] headers, comments and blank lines.
// The repository's build refuses a mod.toml this reader would read otherwise than TOML
// does (its tools/build_site.py).

use crate::download;
use crate::mods::{self, Added};
use crate::setup::Progress;
use mw2_install::crypto::Sha256;
use std::fs;
use std::io::Read;
use std::path::Path;

const INDEX: &str = "https://paulcombal.github.io/mw2-recompiled-mods/index.toml";

fn index_url() -> String {
    std::env::var("MW2_MODS_INDEX").ok().filter(|url| !url.is_empty()).unwrap_or_else(|| INDEX.to_string())
}

/// What a mod.toml says of its mod; empty where it says nothing.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct About {
    pub title: Vec<u8>,
    pub description: Vec<u8>,
    pub author: Vec<u8>,
    pub version: Vec<u8>,
    pub game: Vec<u8>,        // campaign, multiplayer or both
    pub min_version: Vec<u8>, // the oldest release of the game it runs on, "0.9.3"
}

/// A mod the index lists.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Listed {
    pub name: Vec<u8>, // its folder's
    pub about: About,
    pub url: Vec<u8>, // its zip's, made whole
    pub sha256: Vec<u8>,
}

// A basic string's text, its escapes undone; None for one TOML's would refuse.
fn basic_string(text: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let byte = text[i];
        if byte != b'\\' {
            out.push(byte);
            i += 1;
            continue;
        }
        let escape = *text.get(i + 1)?;
        let simple = match escape {
            b'b' => Some(0x08),
            b't' => Some(b'\t'),
            b'n' => Some(b'\n'),
            b'f' => Some(0x0C),
            b'r' => Some(b'\r'),
            b'"' => Some(b'"'),
            b'\\' => Some(b'\\'),
            _ => None,
        };
        if let Some(simple) = simple {
            out.push(simple);
            i += 2;
            continue;
        }
        let digits = match escape {
            b'u' => 4,
            b'U' => 8,
            _ => return None,
        };
        let hex = std::str::from_utf8(text.get(i + 2..i + 2 + digits)?).ok()?;
        let c = char::from_u32(u32::from_str_radix(hex, 16).ok()?)?;
        out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        i += 2 + digits;
    }
    Some(out)
}

// A `key = "text"` line's key and text, or None: the string ends at its first unescaped
// quote, after which only spaces and a comment may follow.
fn key_value(line: &[u8]) -> Option<(&[u8], Vec<u8>)> {
    let equals = line.iter().position(|&byte| byte == b'=')?;
    let key = line[..equals].trim_ascii();
    if key.is_empty() || !key.iter().all(|&byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-') {
        return None;
    }
    let rest = line[equals + 1..].trim_ascii_start().strip_prefix(b"\"")?;
    let mut end = 0;
    loop {
        match rest.get(end)? {
            b'"' => break,
            b'\\' => end += 2,
            _ => end += 1,
        }
    }
    let after = rest[end + 1..].trim_ascii();
    if !after.is_empty() && after[0] != b'#' {
        return None;
    }
    Some((key, basic_string(&rest[..end])?))
}

// The tables a text holds: the top one first, then one a [[mod]] header. A line this
// reader cannot read is passed over.
fn tables(text: &[u8]) -> Vec<Vec<(Vec<u8>, Vec<u8>)>> {
    let mut tables = vec![Vec::new()];
    for line in text.split(|&byte| byte == b'\n') {
        let line = line.trim_ascii();
        if line.is_empty() || line[0] == b'#' {
            continue;
        }
        if line == b"[[mod]]" {
            tables.push(Vec::new());
        } else if let Some((key, value)) = key_value(line) {
            tables.last_mut().unwrap().push((key.to_vec(), value));
        }
    }
    tables
}

fn get(table: &[(Vec<u8>, Vec<u8>)], key: &str) -> Vec<u8> {
    table.iter().rev().find(|(k, _)| k == key.as_bytes()).map(|(_, v)| v.clone()).unwrap_or_default()
}

fn about_of(table: &[(Vec<u8>, Vec<u8>)]) -> About {
    About {
        title: get(table, "title"),
        description: get(table, "description"),
        author: get(table, "author"),
        version: get(table, "version"),
        game: get(table, "game"),
        min_version: get(table, "min_version"),
    }
}

/// A mod folder's mod.toml, read; else its mod.arena, CoD Xe's description of a mod
/// (arena); nothing when it has neither.
pub fn about(folder: &Path) -> About {
    if let Ok(text) = fs::read(folder.join("mod.toml")) {
        return about_of(&tables(&text)[0]);
    }
    fs::read(folder.join("mod.arena")).ok().and_then(|text| arena(&text)).unwrap_or_default()
}

// A mod.arena as CoD Xe reads one: a block of key-value pairs between braces, a value quoted
// or a bare word, with // and /* */ comments; its longname, description, author and revision.
// CoD Xe takes a name, an author or a revision on one line, without the title's colour codes
// (^), and not longer than 64, 40 and 24 bytes; a mod.arena has no game.
fn arena(text: &[u8]) -> Option<About> {
    let fields = arena_fields(text)?;
    let field = |key: &str| fields.iter().rev().find(|(k, _)| k == key.as_bytes()).map(|(_, v)| v.as_slice());
    let line = |key: &str, longest: usize| {
        let value = field(key).unwrap_or_default().trim_ascii();
        let plain = value.len() <= longest && !value.iter().any(|&byte| byte < b' ' || byte == 0x7F || byte == b'^');
        if plain { value.to_vec() } else { Vec::new() }
    };
    Some(About {
        title: line("longname", 64),
        description: field("description").unwrap_or_default().to_vec(),
        author: line("author", 40),
        version: line("revision", 24),
        game: Vec::new(),
        min_version: Vec::new(),
    })
}

// The first block's pairs, keys lowercase; None for text that is not one.
fn arena_fields(text: &[u8]) -> Option<Vec<(Vec<u8>, Vec<u8>)>> {
    let mut tokens = ArenaTokens { text: text.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(text), at: 0 };
    if tokens.next()? != (b"{".to_vec(), false) {
        return None;
    }
    let mut fields = Vec::new();
    loop {
        let (key, quoted) = tokens.next()?;
        if !quoted && key == b"}" {
            return Some(fields);
        }
        if (!quoted && key == b"{") || key.is_empty() {
            return None;
        }
        let (value, quoted) = tokens.next()?;
        if !quoted && (value == b"{" || value == b"}") {
            return None;
        }
        fields.push((key.to_ascii_lowercase(), value));
    }
}

struct ArenaTokens<'a> {
    text: &'a [u8],
    at: usize,
}

impl ArenaTokens<'_> {
    // The next token and whether it was quoted; None at the end or at text CoD Xe refuses
    // (a comment or a quote not closed).
    fn next(&mut self) -> Option<(Vec<u8>, bool)> {
        let text = self.text;
        loop {
            if self.at >= text.len() {
                return None;
            } else if text[self.at].is_ascii_whitespace() {
                self.at += 1;
            } else if text[self.at..].starts_with(b"//") {
                self.at =
                    text[self.at..].iter().position(|&byte| byte == b'\n').map_or(text.len(), |end| self.at + end);
            } else if text[self.at..].starts_with(b"/*") {
                let end = text[self.at + 2..].windows(2).position(|pair| pair == b"*/")?;
                self.at += 2 + end + 2;
            } else {
                break;
            }
        }
        let first = text[self.at];
        self.at += 1;
        if first == b'{' || first == b'}' {
            return Some((vec![first], false));
        }
        if first == b'"' {
            let mut token = Vec::new();
            while self.at < text.len() {
                let mut byte = text[self.at];
                self.at += 1;
                if byte == b'"' {
                    return Some((token, true));
                }
                if byte == b'\\' && self.at < text.len() {
                    let escaped = match text[self.at] {
                        b'"' => Some(b'"'),
                        b'\\' => Some(b'\\'),
                        b'n' => Some(b'\n'),
                        b'r' => Some(b'\r'),
                        b't' => Some(b'\t'),
                        _ => None,
                    };
                    if let Some(escaped) = escaped {
                        byte = escaped;
                        self.at += 1;
                    }
                }
                token.push(byte);
            }
            return None;
        }
        let mut token = vec![first];
        while self.at < text.len() && !text[self.at].is_ascii_whitespace() && !b"{}".contains(&text[self.at]) {
            token.push(text[self.at]);
            self.at += 1;
        }
        Some((token, false))
    }
}

// The index's mods; one without a name the MODS screen could list, a zip or a SHA-256 is
// left out. A zip's address is made whole from the index's.
fn read_index(text: &[u8], index_url: &[u8]) -> Vec<Listed> {
    let base = &index_url[..index_url.iter().rposition(|&byte| byte == b'/').map_or(0, |at| at + 1)];
    let mut listed = Vec::new();
    for table in tables(text).iter().skip(1) {
        let (name, zip, sha256) = (get(table, "name"), get(table, "zip"), get(table, "sha256"));
        let name_ok = !name.is_empty()
            && name.len() <= 64
            && name[0] != b'.'
            && name.iter().all(|&byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'));
        let sha_ok = sha256.len() == 64 && sha256.iter().all(|byte| byte.is_ascii_hexdigit());
        if !name_ok || zip.is_empty() || !sha_ok {
            continue;
        }
        // A local file only from a local index (a test's): a list from the web names the web.
        let local_index = index_url.starts_with(b"file://");
        if zip.starts_with(b"file://") && !local_index {
            continue;
        }
        let url = if mods::is_url(&zip) || zip.starts_with(b"file://") { zip } else { [base, &zip[..]].concat() };
        listed.push(Listed { name, about: about_of(table), url, sha256: sha256.to_ascii_lowercase() });
    }
    listed
}

/// The index downloaded and read.
pub fn fetch(progress: Option<&Progress>) -> Result<Vec<Listed>, Vec<u8>> {
    let url = index_url();
    // Asked for afresh: Windows' download keeps what it fetched in the system's web cache,
    // and the index's address never changes. The server ignores the query.
    let asked = if mods::is_url(url.as_bytes()) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs());
        format!("{url}{}t={now}", if url.contains('?') { '&' } else { '?' })
    } else {
        url.clone()
    };
    if let Some(progress) = progress {
        progress.begin(1);
        progress.step(1, b"Downloading the list of mods");
        progress.detail(url.as_bytes());
    }
    fs::create_dir_all(mods::folder()).map_err(|error| error.to_string().into_bytes())?;
    let file = mods::folder().join(".index.toml");
    download::download(&asked, &file)
        .map_err(|why| format!("The list of mods could not be downloaded: {why}.").into_bytes())?;
    let text = fs::read(&file).map_err(|error| error.to_string().into_bytes());
    let _ = fs::remove_file(&file);
    let listed = read_index(&text?, url.as_bytes());
    if listed.is_empty() {
        return Err(b"The list of mods lists none.".to_vec());
    }
    Ok(listed)
}

pub fn sha256_of(path: &Path) -> Option<Vec<u8>> {
    let mut file = fs::File::open(path).ok()?;
    let mut hash = Sha256::new();
    let mut block = vec![0u8; 1 << 20];
    loop {
        match file.read(&mut block) {
            Ok(0) => return Some(hash.finish_hex().into_bytes()),
            Ok(read) => hash.update(&block[..read]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
}

/// A listed mod downloaded, checked against the index's SHA-256, and added as a zip is.
pub fn install(listed: &Listed, progress: Option<&Progress>) -> Result<Added, Vec<u8>> {
    // The zip's folder names the mod; the index's name is what BROWSE matches it by.
    let expected = mods::Expected { sha256: &listed.sha256, name: &listed.name };
    mods::add_url_checked(&listed.url, Some(expected), progress)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_as_toml_reads_them() {
        assert_eq!(
            key_value(br#"a = "x \"y\" \\ \n \u00e9""#),
            Some((&b"a"[..], "x \"y\" \\ \n é".as_bytes().to_vec()))
        );
        assert_eq!(key_value(br#"a="x" # note"#), Some((&b"a"[..], b"x".to_vec())));
        assert_eq!(key_value(br#"a = "x" y"#), None);
        assert_eq!(key_value(br#"a = "x"#), None);
        assert_eq!(key_value(br#"a = 'x'"#), None);
        assert_eq!(key_value(br#"a = "\q""#), None);
    }

    #[test]
    fn an_index() {
        let sha = "ef452a0d16ef6ceb1e739612a60a55d9338fb4dfd247f6942eec9f84c5fa227d";
        let text = format!(
            "# head\n\n[[mod]]\nname = \"a\"\ntitle = \"A\"\nzip = \"a-1.zip\"\nsha256 = \"{sha}\"\n\n\
             [[mod]]\nname = \"../b\"\nzip = \"b.zip\"\nsha256 = \"{sha}\"\n\n\
             [[mod]]\nname = \"c\"\nzip = \"https://x/c.zip\"\nsha256 = \"{}\"\n",
            sha.to_uppercase()
        );
        let listed = read_index(text.as_bytes(), b"https://h/mods/index.toml");
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].url, b"https://h/mods/a-1.zip");
        assert_eq!(listed[0].about.title, b"A");
        assert_eq!(listed[1].url, b"https://x/c.zip");
        assert_eq!(listed[1].sha256, sha.as_bytes());
    }
}
