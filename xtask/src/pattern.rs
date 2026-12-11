// A regular expression, as far as the readers of a log need one: literals, `.`, classes
// ([a-z0-9], [^...]), \d \s \w and escaped characters, groups that capture, `|`, the
// quantifiers * + ? (greedy), and ^ $. Matched by backtracking, as Python's re does, so a
// pattern's groups take what they take there.

#[derive(Debug)]
enum Node {
    Char(char),
    Any,
    // Ranges, and whether the class is negated.
    Class(Vec<(char, char)>, bool),
    Group(Box<Node>, Option<usize>),
    Either(Vec<Node>),
    Sequence(Vec<Node>),
    Repeat(Box<Node>, usize, usize),
    Start,
    End,
}

pub struct Pattern {
    node: Node,
    groups: usize,
}

struct Parser<'a> {
    chars: Vec<char>,
    at: usize,
    groups: usize,
    text: &'a str,
}

impl Parser<'_> {
    fn error(&self, what: &str) -> String {
        format!("pattern {:?}: {what} at {}", self.text, self.at)
    }

    fn either(&mut self) -> Result<Node, String> {
        let mut options = vec![self.sequence()?];
        while self.chars.get(self.at) == Some(&'|') {
            self.at += 1;
            options.push(self.sequence()?);
        }
        Ok(if options.len() == 1 { options.pop().unwrap() } else { Node::Either(options) })
    }

    fn sequence(&mut self) -> Result<Node, String> {
        let mut items = Vec::new();
        while let Some(&c) = self.chars.get(self.at) {
            if c == '|' || c == ')' {
                break;
            }
            let atom = self.atom()?;
            let (low, high) = match self.chars.get(self.at) {
                Some('*') => (0, usize::MAX),
                Some('+') => (1, usize::MAX),
                Some('?') => (0, 1),
                _ => {
                    items.push(atom);
                    continue;
                }
            };
            self.at += 1;
            items.push(Node::Repeat(Box::new(atom), low, high));
        }
        Ok(Node::Sequence(items))
    }

    fn escaped(c: char) -> Node {
        match c {
            'd' => Node::Class(vec![('0', '9')], false),
            's' => Node::Class(vec![(' ', ' '), ('\t', '\r')], false),
            'S' => Node::Class(vec![(' ', ' '), ('\t', '\r')], true),
            'w' => Node::Class(vec![('a', 'z'), ('A', 'Z'), ('0', '9'), ('_', '_')], false),
            c => Node::Char(c),
        }
    }

    fn atom(&mut self) -> Result<Node, String> {
        let c = self.chars[self.at];
        self.at += 1;
        Ok(match c {
            '.' => Node::Any,
            '^' => Node::Start,
            '$' => Node::End,
            '\\' => {
                let c = *self.chars.get(self.at).ok_or_else(|| self.error("a \\ at the end"))?;
                self.at += 1;
                Parser::escaped(c)
            }
            '(' => {
                // (?:...) groups without capturing.
                let capture = if self.chars[self.at..].starts_with(&['?', ':']) {
                    self.at += 2;
                    None
                } else {
                    self.groups += 1;
                    Some(self.groups - 1)
                };
                let inner = self.either()?;
                if self.chars.get(self.at) != Some(&')') {
                    return Err(self.error("a ( not closed"));
                }
                self.at += 1;
                Node::Group(Box::new(inner), capture)
            }
            '[' => {
                let negated = self.chars.get(self.at) == Some(&'^');
                if negated {
                    self.at += 1;
                }
                let mut ranges = Vec::new();
                loop {
                    let c = *self.chars.get(self.at).ok_or_else(|| self.error("a [ not closed"))?;
                    self.at += 1;
                    if c == ']' && !ranges.is_empty() {
                        break;
                    }
                    let low = if c == '\\' {
                        let e = self.chars[self.at];
                        self.at += 1;
                        match Parser::escaped(e) {
                            Node::Class(r, false) => {
                                ranges.extend(r);
                                continue;
                            }
                            _ => e,
                        }
                    } else {
                        c
                    };
                    if self.chars.get(self.at) == Some(&'-') && self.chars.get(self.at + 1).is_some_and(|&n| n != ']') {
                        ranges.push((low, self.chars[self.at + 1]));
                        self.at += 2;
                    } else {
                        ranges.push((low, low));
                    }
                }
                Node::Class(ranges, negated)
            }
            c => Node::Char(c),
        })
    }
}

type Groups = Vec<Option<(usize, usize)>>;

impl Pattern {
    pub fn new(text: &str) -> Result<Pattern, String> {
        let mut parser = Parser { chars: text.chars().collect(), at: 0, groups: 0, text };
        let node = parser.either()?;
        if parser.at != parser.chars.len() {
            return Err(parser.error("a ) not opened"));
        }
        Ok(Pattern { node, groups: parser.groups })
    }

    // The first match in the text, as Python's re.search: its span and each group's text.
    pub fn search<'t>(&self, text: &'t str) -> Option<Match<'t>> {
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        for start in 0..=chars.len() {
            let mut groups = vec![None; self.groups];
            let mut end = None;
            if matches(&self.node, &chars, start, &mut groups, &mut |at, _| {
                end = Some(at);
                true
            }) {
                let offset = |i: usize| chars.get(i).map_or(text.len(), |c| c.0);
                let found = groups.iter().map(|g| g.map(|(a, b)| &text[offset(a)..offset(b)])).collect();
                return Some(Match { start: offset(start), end: offset(end.unwrap()), groups: found });
            }
        }
        None
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.search(text).is_some()
    }
}

pub struct Match<'t> {
    pub start: usize,
    pub end: usize,
    pub groups: Vec<Option<&'t str>>,
}

impl<'t> Match<'t> {
    // Group i's text ("" for one that took part in no match).
    pub fn group(&self, i: usize) -> &'t str {
        self.groups[i].unwrap_or("")
    }
}

// Whether the node matches at `at`, followed by what `next` accepts (continuation passing,
// so that a quantifier gives back what the rest of the pattern needs).
fn matches(
    node: &Node,
    chars: &[(usize, char)],
    at: usize,
    groups: &mut Groups,
    next: &mut dyn FnMut(usize, &mut Groups) -> bool,
) -> bool {
    let one = |at: usize, test: &dyn Fn(char) -> bool| chars.get(at).is_some_and(|&(_, c)| test(c));
    match node {
        Node::Char(c) => one(at, &|x| x == *c) && next(at + 1, groups),
        Node::Any => one(at, &|x| x != '\n') && next(at + 1, groups),
        Node::Class(ranges, negated) => {
            one(at, &|x| ranges.iter().any(|&(lo, hi)| lo <= x && x <= hi) != *negated) && next(at + 1, groups)
        }
        Node::Start => at == 0 && next(at, groups),
        Node::End => at == chars.len() && next(at, groups),
        Node::Group(inner, capture) => matches(inner, chars, at, groups, &mut |end, groups| {
            let before = capture.map(|i| groups[i]);
            if let Some(i) = *capture {
                groups[i] = Some((at, end));
            }
            if next(end, groups) {
                return true;
            }
            if let (Some(i), Some(before)) = (*capture, before) {
                groups[i] = before;
            }
            false
        }),
        Node::Either(options) => options.iter().any(|option| matches(option, chars, at, groups, next)),
        Node::Sequence(items) => sequence(items, chars, at, groups, next),
        Node::Repeat(inner, low, high) => repeat(inner, *low, *high, chars, at, groups, next),
    }
}

fn sequence(
    items: &[Node],
    chars: &[(usize, char)],
    at: usize,
    groups: &mut Groups,
    next: &mut dyn FnMut(usize, &mut Groups) -> bool,
) -> bool {
    match items.split_first() {
        None => next(at, groups),
        Some((first, rest)) => {
            matches(first, chars, at, groups, &mut |after, groups| sequence(rest, chars, after, groups, next))
        }
    }
}

// Greedy: as many as it can, then gives them back one at a time.
fn repeat(
    inner: &Node,
    low: usize,
    high: usize,
    chars: &[(usize, char)],
    at: usize,
    groups: &mut Groups,
    next: &mut dyn FnMut(usize, &mut Groups) -> bool,
) -> bool {
    if high > 0
        && matches(inner, chars, at, groups, &mut |after, groups| {
            // An empty match ends the repeat, else it would never end.
            after != at && repeat(inner, low.saturating_sub(1), high - 1, chars, after, groups, next)
        })
    {
        return true;
    }
    low == 0 && next(at, groups)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groups<'t>(pattern: &str, text: &'t str) -> Option<Vec<&'t str>> {
        let m = Pattern::new(pattern).unwrap().search(text)?;
        Some((0..m.groups.len()).map(|i| m.group(i)).collect())
    }

    #[test]
    fn as_python_matches() {
        assert_eq!(groups(r"gpu: (\d+) draws \(", "[I] gpu: 1234 draws (5 kinds)"), Some(vec!["1234"]));
        assert_eq!(
            groups(r"constants\s+(\d+) KB copied,\s+(\d+) KB reused", "  constants   12 KB copied,   7 KB reused"),
            Some(vec!["12", "7"])
        );
        assert_eq!(
            groups(r"renderer:\s+(\d+) draws skipped: (.*)$", "renderer:   3 draws skipped: no shader"),
            Some(vec!["3", "no shader"])
        );
        assert_eq!(groups(r"frame (\d+) hash ([0-9a-f]+)", "renderer: frame 7 hash 00ff"), Some(vec!["7", "00ff"]));
        assert_eq!(groups(r"a (.*) in (\d+)", "a x in 1 in 22"), Some(vec!["x in 1", "22"]));
        assert_eq!(groups(r"FLASH (?:F7|pad Y) (\d)", "FLASH pad Y 4"), Some(vec!["4"]));
        assert_eq!(groups(r"^x", "ax"), None);
        assert_eq!(groups(r"(a|ab)(c|bcd)(d*)", "abcd"), Some(vec!["a", "bcd", ""]));
        assert!(Pattern::new(r"Draw|Execute").unwrap().is_match("ring::Execute(x)"));
        assert!(Pattern::new(r"^[^:]+::[a-z_]+$").unwrap().is_match("shader::alu_op"));
        assert!(Pattern::new("(a").is_err());
    }
}
