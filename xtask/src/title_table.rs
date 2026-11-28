// Reads src/title.toml, the guest addresses the runtime names, for build.rs (which
// includes this file by its path) and cargo xtask. It takes the file's own shape and
// no more of TOML: [title.version] headers, NAME = "sub_XXXXXXXX" for a function,
// NAME = a decimal or 0x number for a datum, and # comments.

pub enum Entry<'a> {
    // The function's address, eight hex digits: its symbols are sub_ and __imp__sub_ of it.
    Function(&'a str),
    // The number as the file writes it, which is also how Rust writes it (build.rs reads it,
    // cargo xtask does not).
    #[allow(dead_code)]
    Datum(&'a str),
}

pub struct Table<'a> {
    // "mp.tu6", "sp.tu0", ...
    pub name: &'a str,
    pub entries: Vec<(&'a str, Entry<'a>)>,
}

pub fn tables(text: &str) -> Result<Vec<Table<'_>>, String> {
    let mut tables: Vec<Table> = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let error = |what: &str| format!("src/title.toml:{}: {what}", number + 1);
        // No value has a '#' in it.
        let line = line.split('#').next().unwrap().trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
            tables.push(Table { name: name.trim(), entries: Vec::new() });
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            return Err(error("neither a [table] nor NAME = value"));
        };
        let (name, value) = (name.trim(), value.trim());
        let hex = |digits: &str, upper: bool| {
            !digits.is_empty()
                && digits
                    .chars()
                    .all(|c| c.is_ascii_digit() || if upper { ('A'..='F').contains(&c) } else { c.is_ascii_hexdigit() })
        };
        let entry = if let Some(address) = value.strip_prefix("\"sub_").and_then(|value| value.strip_suffix('"')) {
            if address.len() != 8 || !hex(address, true) {
                return Err(error("a function is \"sub_\" and eight upper-case hex digits"));
            }
            Entry::Function(address)
        } else if value.strip_prefix("0x").is_some_and(|digits| hex(digits, false))
            || (!value.is_empty() && value.chars().all(|c| c.is_ascii_digit()))
        {
            Entry::Datum(value)
        } else {
            return Err(error("a value is \"sub_XXXXXXXX\" or a number"));
        };
        let Some(table) = tables.last_mut() else {
            return Err(error("an entry before any [table]"));
        };
        if table.entries.iter().any(|(seen, _)| *seen == name) {
            return Err(error(&format!("{name} twice in [{}]", table.name)));
        }
        table.entries.push((name, entry));
    }
    Ok(tables)
}
