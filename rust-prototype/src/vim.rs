//! A small Vim engine. It knows nothing about the UI: a key plus the current
//! text and cursor goes in, a list of effects comes out.
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Insert,
    Visual,
    VisualLine,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Replace a byte range, then put the cursor at an offset in the new text.
    Edit(Range<usize>, String, usize),
    Move(usize),
    Select(Range<usize>, bool),
    Undo,
    Redo,
}

pub struct Vim {
    pub mode: Mode,
    count: Option<usize>,
    op_count: usize,
    op: Option<char>,
    prefix: Option<char>,
    register: String,
    linewise: bool,
    anchor: usize,
    head: usize,
}

impl Default for Vim {
    fn default() -> Self {
        Self {
            mode: Mode::Normal,
            count: None,
            op_count: 1,
            op: None,
            prefix: None,
            register: String::new(),
            linewise: false,
            anchor: 0,
            head: 0,
        }
    }
}

fn next(t: &str, i: usize) -> usize {
    t[i..].chars().next().map_or(i, |c| i + c.len_utf8())
}
fn prev(t: &str, i: usize) -> usize {
    t[..i].chars().next_back().map_or(i, |c| i - c.len_utf8())
}
fn at(t: &str, i: usize) -> Option<char> {
    t[i..].chars().next()
}
fn sol(t: &str, i: usize) -> usize {
    t[..i].rfind('\n').map_or(0, |p| p + 1)
}
fn eol(t: &str, i: usize) -> usize {
    t[i..].find('\n').map_or(t.len(), |p| i + p)
}
fn indent(t: &str, i: usize) -> usize {
    let (s, e) = (sol(t, i), eol(t, i));
    t[s..e].find(|c: char| !c.is_whitespace()).map_or(s, |p| s + p)
}
fn class(c: char) -> u8 {
    if c.is_whitespace() {
        0
    } else if c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}
fn word_forward(t: &str, mut i: usize) -> usize {
    if let Some(c) = at(t, i) {
        let k = class(c);
        while k != 0 && at(t, i).is_some_and(|c| class(c) == k) {
            i = next(t, i);
        }
        while at(t, i).is_some_and(|c| class(c) == 0) {
            i = next(t, i);
        }
    }
    i
}
fn word_back(t: &str, mut i: usize) -> usize {
    i = prev(t, i);
    while i > 0 && at(t, i).is_some_and(|c| class(c) == 0) {
        i = prev(t, i);
    }
    let k = at(t, i).map(class);
    while i > 0 && at(t, prev(t, i)).map(class) == k {
        i = prev(t, i);
    }
    i
}
fn word_end(t: &str, mut i: usize) -> usize {
    i = next(t, i);
    while at(t, i).is_some_and(|c| class(c) == 0) {
        i = next(t, i);
    }
    let k = at(t, i).map(class);
    while next(t, i) < t.len() && at(t, next(t, i)).map(class) == k {
        i = next(t, i);
    }
    i.min(t.len())
}
fn vertical(t: &str, i: usize, down: bool) -> usize {
    let s = sol(t, i);
    let col = t[s..i].chars().count();
    let target = if down {
        let e = eol(t, i);
        if e == t.len() {
            return i;
        }
        e + 1
    } else {
        if s == 0 {
            return i;
        }
        sol(t, s - 1)
    };
    let e = eol(t, target);
    let mut p = target;
    for _ in 0..col {
        if p >= e {
            break;
        }
        p = next(t, p);
    }
    p
}
fn inner_word(t: &str, i: usize) -> Range<usize> {
    let k = at(t, i).map(class);
    let (s, e) = (sol(t, i), eol(t, i));
    let (mut a, mut b) = (i, i);
    while a > s && at(t, prev(t, a)).map(class) == k {
        a = prev(t, a);
    }
    while b < e && at(t, b).map(class) == k {
        b = next(t, b);
    }
    a..b
}

impl Vim {
    /// `None` means the key is not Vim's: the editor handles it as usual.
    pub fn key(&mut self, key: &str, t: &str, cursor: usize) -> Option<Vec<Effect>> {
        if self.mode == Mode::Insert {
            if key != "escape" {
                return None;
            }
            self.mode = Mode::Normal;
            let left = if cursor > sol(t, cursor) { prev(t, cursor) } else { cursor };
            return Some(vec![Effect::Move(left)]);
        }
        let visual = matches!(self.mode, Mode::Visual | Mode::VisualLine);
        let cur = if visual { self.head.min(t.len()) } else { cursor };
        if key == "escape" {
            self.reset();
            self.mode = Mode::Normal;
            return Some(vec![Effect::Move(cur)]);
        }
        if key == "ctrl-r" {
            return Some(vec![Effect::Redo]);
        }
        let mut chars = key.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            return None;
        };
        if let Some(p) = self.prefix.take() {
            return Some(self.prefixed(p, c, t, cur, visual));
        }
        if c.is_ascii_digit() && (c != '0' || self.count.is_some()) {
            let n = self.count.unwrap_or(0) * 10 + c as usize - '0' as usize;
            self.count = Some(n.min(9999));
            return Some(vec![]);
        }
        if (self.op.is_some() || visual) && c == 'i' || matches!(c, 'g' | 'f' | 't') {
            self.prefix = Some(c);
            return Some(vec![]);
        }
        let explicit = self.count;
        let n = explicit.unwrap_or(1) * self.op_count;

        if visual {
            if let 'd' | 'x' | 'c' | 'y' = c {
                let (a, b) = (self.anchor.min(cur), self.anchor.max(cur));
                let line = self.mode == Mode::VisualLine;
                self.mode = Mode::Normal;
                let range = if line { sol(t, a)..eol(t, b) } else { a..next(t, b) };
                return Some(self.apply(if c == 'x' { 'd' } else { c }, range, line, t, a));
            }
            if c == 'v' || c == 'V' {
                self.mode = Mode::Normal;
                return Some(vec![Effect::Move(cur)]);
            }
        } else if let Some(op) = self.op {
            if c == op {
                let mut e = eol(t, cur);
                for _ in 1..n {
                    if e < t.len() {
                        e = eol(t, e + 1);
                    }
                }
                return Some(self.apply(op, sol(t, cur)..e, true, t, cur));
            }
        }

        let (target, inclusive, linewise) = match c {
            'h' => (rep(n, cur, |i| if i > sol(t, i) { prev(t, i) } else { i }), false, false),
            'l' | ' ' => (rep(n, cur, |i| if i < eol(t, i) { next(t, i) } else { i }), false, false),
            'j' => (rep(n, cur, |i| vertical(t, i, true)), false, true),
            'k' => (rep(n, cur, |i| vertical(t, i, false)), false, true),
            'w' if self.op == Some('c') => {
                (next(t, rep(n, prev(t, cur), |i| word_end(t, i))), false, false)
            }
            'w' => (rep(n, cur, |i| word_forward(t, i)), false, false),
            'b' => (rep(n, cur, |i| word_back(t, i)), false, false),
            'e' => (rep(n, cur, |i| word_end(t, i)), true, false),
            '0' => (sol(t, cur), false, false),
            '^' => (indent(t, cur), false, false),
            '$' => (eol(t, cur), false, false),
            'G' => {
                let line = explicit.map_or(usize::MAX, |n| n - 1);
                let start = (0..line)
                    .try_fold(0, |i, _| t[i..].find('\n').map(|p| i + p + 1).ok_or(i))
                    .unwrap_or_else(|i| i);
                (indent(t, start), false, true)
            }
            _ => return Some(self.command(c, n, t, cur)),
        };
        Some(self.motion(target, inclusive, linewise, t, cur))
    }

    fn motion(&mut self, to: usize, inclusive: bool, line: bool, t: &str, cur: usize) -> Vec<Effect> {
        if let Some(op) = self.op {
            let (a, b) = (cur.min(to), cur.max(to));
            let range = if line {
                sol(t, a)..eol(t, b)
            } else {
                a..if inclusive { next(t, b) } else { b }
            };
            return self.apply(op, range, line, t, a);
        }
        self.reset();
        match self.mode {
            Mode::Visual | Mode::VisualLine => {
                self.head = to;
                vec![self.selection(t)]
            }
            _ => vec![Effect::Move(to)],
        }
    }

    fn selection(&self, t: &str) -> Effect {
        let (a, b) = (self.anchor.min(self.head), self.anchor.max(self.head));
        let range = if self.mode == Mode::VisualLine {
            sol(t, a)..eol(t, b)
        } else {
            a..next(t, b)
        };
        Effect::Select(range, self.head < self.anchor)
    }

    fn prefixed(&mut self, p: char, c: char, t: &str, cur: usize, visual: bool) -> Vec<Effect> {
        match (p, c) {
            ('g', 'g') => self.motion(indent(t, 0), false, true, t, cur),
            ('i', 'w') => {
                let r = inner_word(t, cur);
                if visual {
                    self.anchor = r.start;
                    self.head = prev(t, r.end);
                    vec![self.selection(t)]
                } else {
                    let op = self.op.unwrap_or('y');
                    self.apply(op, r, false, t, cur)
                }
            }
            ('f' | 't', c) => {
                let from = next(t, cur);
                match t[from..eol(t, from)].find(c) {
                    Some(o) if p == 'f' => self.motion(from + o, true, false, t, cur),
                    Some(o) => self.motion(prev(t, from + o), true, false, t, cur),
                    None => {
                        self.reset();
                        vec![]
                    }
                }
            }
            _ => {
                self.reset();
                vec![]
            }
        }
    }

    fn apply(&mut self, op: char, r: Range<usize>, line: bool, t: &str, cur: usize) -> Vec<Effect> {
        self.reset();
        self.register = t[r.clone()].to_string();
        self.linewise = line;
        match op {
            'y' => vec![Effect::Move(if line { cur } else { r.start })],
            'c' => {
                self.mode = Mode::Insert;
                vec![Effect::Edit(r.clone(), String::new(), r.start)]
            }
            _ => {
                // A deleted line takes one line break with it.
                let r = if !line {
                    r
                } else if r.end < t.len() {
                    r.start..r.end + 1
                } else {
                    r.start.saturating_sub(1)..r.end
                };
                let left = format!("{}{}", &t[..r.start], &t[r.end..]);
                let at = r.start.min(left.len());
                vec![Effect::Edit(r, String::new(), if line { indent(&left, at) } else { at })]
            }
        }
    }

    fn command(&mut self, c: char, n: usize, t: &str, cur: usize) -> Vec<Effect> {
        if matches!(c, 'd' | 'c' | 'y') && self.op.is_none() {
            self.op = Some(c);
            self.op_count = n;
            self.count = None;
            return vec![];
        }
        self.reset();
        let insert = |vim: &mut Self, at: usize| {
            vim.mode = Mode::Insert;
            vec![Effect::Move(at)]
        };
        match c {
            'i' => insert(self, cur),
            'a' => insert(self, if cur < eol(t, cur) { next(t, cur) } else { cur }),
            'I' => insert(self, indent(t, cur)),
            'A' => insert(self, eol(t, cur)),
            'o' => {
                self.mode = Mode::Insert;
                let e = eol(t, cur);
                vec![Effect::Edit(e..e, "\n".into(), e + 1)]
            }
            'O' => {
                self.mode = Mode::Insert;
                let s = sol(t, cur);
                vec![Effect::Edit(s..s, "\n".into(), s)]
            }
            'v' | 'V' => {
                self.mode = if c == 'v' { Mode::Visual } else { Mode::VisualLine };
                (self.anchor, self.head) = (cur, cur);
                vec![self.selection(t)]
            }
            'x' => {
                let e = rep(n, cur, |i| if i < eol(t, i) { next(t, i) } else { i });
                self.apply('d', cur..e, false, t, cur)
            }
            'D' => self.apply('d', cur..eol(t, cur), false, t, cur),
            'C' => self.apply('c', cur..eol(t, cur), false, t, cur),
            'p' | 'P' if !self.register.is_empty() => {
                let text = self.register.repeat(if self.linewise { 1 } else { n });
                if self.linewise && c == 'p' {
                    let e = eol(t, cur);
                    vec![Effect::Edit(e..e, format!("\n{text}"), e + 1)]
                } else if self.linewise {
                    let s = sol(t, cur);
                    vec![Effect::Edit(s..s, format!("{text}\n"), s)]
                } else {
                    let i = if c == 'p' && cur < eol(t, cur) { next(t, cur) } else { cur };
                    let end = i + text.len();
                    let last = end - text.chars().next_back().map_or(0, char::len_utf8);
                    vec![Effect::Edit(i..i, text, last)]
                }
            }
            'u' => vec![Effect::Undo],
            _ => vec![],
        }
    }

    fn reset(&mut self) {
        self.count = None;
        self.op_count = 1;
        self.op = None;
        self.prefix = None;
    }
}

fn rep(n: usize, start: usize, f: impl Fn(usize) -> usize) -> usize {
    (0..n).fold(start, |i, _| f(i))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Types keys into a plain string. Text typed in insert mode goes in as is.
    fn run(text: &str, cursor: usize, keys: &str) -> (String, usize, Mode) {
        let (mut t, mut cur, mut vim) = (text.to_string(), cursor, Vim::default());
        for key in keys.split(' ') {
            let key = if key == "esc" { "escape" } else { key };
            match vim.key(key, &t, cur) {
                None => {
                    t.insert_str(cur, key);
                    cur += key.len();
                }
                Some(effects) => {
                    for e in effects {
                        match e {
                            Effect::Edit(r, s, c) => {
                                t.replace_range(r, &s);
                                cur = c;
                            }
                            Effect::Move(c) => cur = c,
                            Effect::Select(r, _) => cur = r.end,
                            _ => {}
                        }
                    }
                }
            }
        }
        (t, cur, vim.mode)
    }

    #[test]
    fn motions_and_counts() {
        let t = "select id, name\nfrom users\nwhere id = 1";
        assert_eq!(run(t, 0, "w").1, 7);
        assert_eq!(run(t, 0, "3 w").1, 11);
        assert_eq!(run(t, 0, "e").1, 5);
        assert_eq!(run(t, 11, "b b").1, 7);
        assert_eq!(run(t, 7, "j").1, 23);
        assert_eq!(run(t, 0, "G").1, 27);
        assert_eq!(run(t, 0, "2 G").1, 16);
        assert_eq!(run(t, 30, "g g").1, 0);
        assert_eq!(run(t, 0, "f ,").1, 9);
        assert_eq!(run(t, 0, "$").1, 15);
    }

    #[test]
    fn operators() {
        let t = "select id\nfrom users\nwhere x";
        assert_eq!(run(t, 0, "d w").0, "id\nfrom users\nwhere x");
        assert_eq!(run(t, 0, "d d").0, "from users\nwhere x");
        assert_eq!(run(t, 0, "2 d d").0, "where x");
        assert_eq!(run(t, 21, "d d").0, "select id\nfrom users");
        assert_eq!(run(t, 7, "c w name esc").0, "select name\nfrom users\nwhere x");
        assert_eq!(run(t, 17, "c i w film esc").0, "select id\nfrom film\nwhere x");
        assert_eq!(run(t, 6, "D").0, "select\nfrom users\nwhere x");
        assert_eq!(run(t, 0, "d j").0, "where x");
    }

    #[test]
    fn yank_paste_visual_and_open() {
        assert_eq!(run("a\nb", 0, "y y p").0, "a\na\nb");
        assert_eq!(run("a\nb", 0, "d d p").0, "b\na");
        assert_eq!(run("one two", 0, "v e d").0, " two");
        assert_eq!(run("a\nb\nc", 0, "V j d").0, "c");
        assert_eq!(run("a", 0, "o b esc"), ("a\nb".into(), 2, Mode::Normal));
        assert_eq!(run("é x", 0, "x").0, " x");
    }

    #[test]
    fn empty_and_odd_input_never_panics() {
        let keys = "h j k l w b e 0 $ G x D p P d d y y v l d V d o esc O esc c c esc 9 9 j f z i w g g";
        for t in ["", "\n", "\n\n", "é", "a\n", "日本 語\né"] {
            run(t, 0, keys);
            run(t, t.len(), keys);
        }
    }
}
