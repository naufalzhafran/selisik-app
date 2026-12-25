//! Vim keys. Knows nothing about the UI: a key, the text and the cursor go in,
//! and what to do comes out.

use regex::Regex;
use std::collections::HashMap;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Normal,
    Insert,
    Visual,
    VisualLine,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Effect {
    /// Replaces a part of the text, then puts the cursor at a place in the new text.
    Edit(Range<usize>, String, usize),
    Move(usize),
    /// Selects, with the cursor at the start if true.
    Select(Range<usize>, bool),
    Copy(String),
    Undo,
    Redo,
    /// A command such as `w`, which was typed after a colon.
    Run(String),
    QuickSearch,
}

/// Which modes a mapping is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum For {
    All,
    Normal,
    Insert,
    Visual,
}

impl For {
    fn fits(self, mode: Mode) -> bool {
        match self {
            // As in Vim, `map` leaves insert mode alone.
            Self::All => mode != Mode::Insert,
            Self::Normal => mode == Mode::Normal,
            Self::Insert => mode == Mode::Insert,
            Self::Visual => matches!(mode, Mode::Visual | Mode::VisualLine),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Mapping {
    modes: For,
    from: Vec<String>,
    to: Vec<String>,
    /// The result can use other mappings.
    again: bool,
}

/// The mappings of the user's file.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Mappings(Vec<Mapping>);

/// Such as `<C-p>x` as `ctrl-p` and `x`.
fn keys(text: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let special = rest.strip_prefix('<').and_then(|inner| {
            let (name, _) = inner.split_once('>')?;
            let length = name.len() + 2;
            let name = name.to_ascii_lowercase();
            let key = match name.as_str() {
                "cr" | "enter" | "return" => "enter".into(),
                "esc" => "escape".into(),
                "space" => " ".into(),
                "bs" | "backspace" => "backspace".into(),
                "del" => "delete".into(),
                "tab" | "up" | "down" | "left" | "right" | "home" | "end" => name,
                "lt" => "<".into(),
                "bar" => "|".into(),
                "nop" => String::new(),
                _ => format!("ctrl-{}", name.strip_prefix("c-")?),
            };
            Some((key, length))
        });
        let (key, length) = special.unwrap_or((first.into(), first.len_utf8()));
        if !key.is_empty() {
            keys.push(key);
        }
        rest = &rest[length..];
    }
    keys
}

impl Mappings {
    /// Reads a vimrc. Lines that cannot be used are skipped, and listed with
    /// their number and the reason.
    pub fn parse(file: &str) -> (Self, Vec<(usize, String)>) {
        let mut mappings: Vec<Mapping> = Vec::new();
        let mut problems = Vec::new();
        let mut leader = String::from("\\");
        let let_leader = Regex::new(r"^let\s+(?:g:)?mapleader\s*=\s*(.+)$").unwrap();
        for (index, line) in file.lines().enumerate() {
            let line = line.trim();
            let mut problem = |reason: String| problems.push((index + 1, reason));
            if line.is_empty() || line.starts_with('"') {
                continue;
            }
            if let Some(found) = let_leader.captures(line) {
                let value = found[1].trim();
                let inner = ['"', '\'']
                    .into_iter()
                    .find_map(|quote| value.strip_prefix(quote)?.strip_suffix(quote));
                leader = inner.unwrap_or(value).into();
                continue;
            }
            let mut words = line.split_whitespace();
            let command = words.next().unwrap_or_default();
            let words: Vec<_> = words.collect();
            let (modes, name) = match command.split_at_checked(1) {
                Some(("n", rest)) if rest != "oremap" => (For::Normal, rest),
                Some(("i", rest)) => (For::Insert, rest),
                Some(("v" | "x", rest)) => (For::Visual, rest),
                _ => (For::All, command),
            };
            let expand = |text: &str| {
                let mut text = text.to_string();
                while let Some(at) = text.to_ascii_lowercase().find("<leader>") {
                    text.replace_range(at..at + "<leader>".len(), &leader);
                }
                text
            };
            match name {
                "map" | "noremap" => {
                    let [from, to @ ..] = words.as_slice() else {
                        problem(format!("{command} expects a key and what it does"));
                        continue;
                    };
                    if to.is_empty() {
                        problem(format!("{command} expects a key and what it does"));
                        continue;
                    }
                    let (from, to) = (keys(&expand(from)), keys(&expand(&to.join(" "))));
                    let again = name == "map";
                    if again && to.windows(from.len()).any(|part| part == from) {
                        problem(format!("{} maps to itself, which never ends", words[0]));
                        continue;
                    }
                    mappings.retain(|known| (known.modes, &known.from) != (modes, &from));
                    mappings.push(Mapping {
                        modes,
                        from,
                        to,
                        again,
                    });
                }
                "unmap" => match words.as_slice() {
                    [from] => {
                        let from = keys(&expand(from));
                        mappings.retain(|known| {
                            known.from != from || modes != For::All && known.modes != modes
                        });
                    }
                    _ => problem(format!("{command} expects a key")),
                },
                "mapclear" => {
                    mappings.retain(|known| modes != For::All && known.modes != modes);
                }
                // The options of Vim have no use here.
                "set" => {}
                _ => problem(format!("{command} is not supported")),
            }
        }
        (Self(mappings), problems)
    }
}

/// Text that was yanked or deleted, and whether it is whole lines.
type Register = (String, bool);

#[derive(Debug, Default)]
pub(crate) struct Vim {
    pub mode: Mode,
    /// What is typed after `:`, `/` or `?`, with that character.
    pub line: Option<String>,
    /// Keys that wait for more.
    pub pending: String,
    /// The text of the system clipboard, for the registers `+` and `*`.
    pub clipboard: String,
    pub mappings: Mappings,
    /// The start of a mapping.
    held: Vec<String>,
    count: Option<usize>,
    operator_count: Option<usize>,
    operator: Option<char>,
    prefix: Option<char>,
    register: Option<char>,
    registers: HashMap<char, Register>,
    anchor: usize,
    head: usize,
    /// The column that moving up and down goes back to.
    column: Option<usize>,
    find: Option<(char, char)>,
    search: Option<(String, bool)>,
    marks: HashMap<char, usize>,
    last_visual: Option<(Mode, usize, usize)>,
    /// The keys of the command being typed, and of the last one that changed the text.
    typed: Vec<String>,
    change: Vec<String>,
    /// What the last change typed in insert mode.
    inserted: String,
    /// The text when insert mode started.
    before: Option<String>,
    recording: Option<(char, Vec<String>)>,
    macros: HashMap<char, Vec<String>>,
    last_macro: Option<char>,
    /// How many mappings and macros are inside each other.
    depth: usize,
    /// How many keys they can still press, because a macro can start itself.
    budget: usize,
}

fn next(text: &str, at: usize) -> usize {
    char_at(text, at).map_or(at, |char| at + char.len_utf8())
}

fn previous(text: &str, at: usize) -> usize {
    let char = text[..at].chars().next_back();
    char.map_or(at, |char| at - char.len_utf8())
}

fn char_at(text: &str, at: usize) -> Option<char> {
    text[at..].chars().next()
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |found| found + 1)
}

fn line_end(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |found| at + found)
}

fn first_char(text: &str, at: usize) -> usize {
    let (start, end) = (line_start(text, at), line_end(text, at));
    let found = text[start..end].find(|char: char| !char.is_whitespace());
    found.map_or(start, |found| start + found)
}

/// In normal mode the cursor is on a character, not after the last one.
fn on_char(text: &str, at: usize) -> usize {
    let at = at.min(text.len());
    if at > line_start(text, at) && at == line_end(text, at) {
        previous(text, at)
    } else {
        at
    }
}

fn class(char: char, big: bool) -> u8 {
    if char.is_whitespace() {
        0
    } else if big || char.is_alphanumeric() || char == '_' {
        1
    } else {
        2
    }
}

fn class_at(text: &str, at: usize, big: bool) -> Option<u8> {
    char_at(text, at).map(|char| class(char, big))
}

fn word_forward(text: &str, mut at: usize, big: bool) -> usize {
    let start = class_at(text, at, big);
    while start != Some(0) && at < text.len() && class_at(text, at, big) == start {
        at = next(text, at);
    }
    while class_at(text, at, big) == Some(0) {
        at = next(text, at);
    }
    at
}

fn word_back(text: &str, mut at: usize, big: bool) -> usize {
    at = previous(text, at);
    while at > 0 && class_at(text, at, big) == Some(0) {
        at = previous(text, at);
    }
    let class = class_at(text, at, big);
    while at > 0 && class_at(text, previous(text, at), big) == class {
        at = previous(text, at);
    }
    at
}

fn word_end(text: &str, mut at: usize, big: bool) -> usize {
    at = next(text, at);
    while class_at(text, at, big) == Some(0) {
        at = next(text, at);
    }
    let class = class_at(text, at, big);
    while next(text, at) < text.len() && class_at(text, next(text, at), big) == class {
        at = next(text, at);
    }
    at
}

/// The same column in the line above or below.
fn vertical(text: &str, at: usize, column: usize, down: bool) -> usize {
    let target = if down {
        let end = line_end(text, at);
        if end == text.len() {
            return at;
        }
        end + 1
    } else {
        let start = line_start(text, at);
        if start == 0 {
            return at;
        }
        line_start(text, start - 1)
    };
    let end = line_end(text, target);
    let line = &text[target..end];
    let offset = line.char_indices().nth(column).map(|(offset, _)| offset);
    target + offset.unwrap_or(line.len())
}

fn paragraph(text: &str, at: usize, forward: bool) -> usize {
    let empty = |at: usize| line_start(text, at) == line_end(text, at);
    let mut at = line_start(text, at);
    let step = |at: usize| match forward {
        true => Some(line_end(text, at) + 1).filter(|next| *next <= text.len()),
        false => at.checked_sub(1).map(|end| line_start(text, end)),
    };
    let mut seen_text = !empty(at);
    while let Some(next) = step(at) {
        at = next;
        if empty(at) && seen_text {
            return at;
        }
        seen_text |= !empty(at);
    }
    if forward { text.len() } else { 0 }
}

/// The bracket that belongs to the first one in the line.
fn matching(text: &str, at: usize) -> Option<usize> {
    let pairs = [('(', ')'), ('[', ']'), ('{', '}')];
    let line = &text[at..line_end(text, at)];
    let found = line.find(|char| "()[]{}".contains(char))?;
    let from = at + found;
    let bracket = char_at(text, from)?;
    let (open, close) = pairs
        .into_iter()
        .find(|pair| pair.0 == bracket || pair.1 == bracket)?;
    let mut depth = 0;
    let mut check = |(offset, char): (usize, char)| {
        if char == bracket {
            depth += 1;
        } else if char == open || char == close {
            depth -= 1;
        }
        (depth == 0).then_some(offset)
    };
    if bracket == open {
        let mut chars = text[from..].char_indices();
        chars.find_map(&mut check).map(|offset| from + offset)
    } else {
        let upto = &text[..from + bracket.len_utf8()];
        upto.char_indices().rev().find_map(&mut check)
    }
}

/// What `iw`, `a(` and others stand for.
fn object(text: &str, at: usize, around: bool, name: char) -> Option<Range<usize>> {
    match name {
        'w' | 'W' => {
            let big = name == 'W';
            let (start, end) = (line_start(text, at), line_end(text, at));
            let class = class_at(text, at, big);
            let mut from = at;
            while from > start && class_at(text, previous(text, from), big) == class {
                from = previous(text, from);
            }
            let mut to = at;
            while to < end && class_at(text, to, big) == class {
                to = next(text, to);
            }
            if around {
                let after = to;
                while to < end && class_at(text, to, big) == Some(0) {
                    to = next(text, to);
                }
                while to == after
                    && from > start
                    && class_at(text, previous(text, from), big) == Some(0)
                {
                    from = previous(text, from);
                }
            }
            Some(from..to)
        }
        '"' | '\'' | '`' => {
            let (start, end) = (line_start(text, at), line_end(text, at));
            let quotes = text[start..end].match_indices(name);
            let quotes: Vec<_> = quotes.map(|(offset, _)| start + offset).collect();
            let pair = quotes
                .as_chunks::<2>()
                .0
                .iter()
                .find(|pair| pair[1] >= at)?;
            Some(match around {
                true => pair[0]..pair[1] + 1,
                false => pair[0] + 1..pair[1],
            })
        }
        '(' | ')' | 'b' | '[' | ']' | '{' | '}' | 'B' => {
            let (open, close) = match name {
                '(' | ')' | 'b' => ('(', ')'),
                '[' | ']' => ('[', ']'),
                _ => ('{', '}'),
            };
            let mut depth = 0;
            let before = text[..next(text, at)].char_indices().rev();
            let mut before = before.filter(|(offset, char)| {
                if *char == close && *offset != at {
                    depth += 1;
                } else if *char == open {
                    depth -= 1;
                }
                *char == open && depth < 0
            });
            let from = before.next()?.0;
            let to = matching(text, from)?;
            Some(match around {
                true => from..to + 1,
                false => from + 1..to,
            })
        }
        'p' => {
            let empty = |at: usize| {
                text[line_start(text, at)..line_end(text, at)]
                    .trim()
                    .is_empty()
            };
            let mut from = line_start(text, at);
            while from > 0 && !empty(from - 1) && !empty(at) {
                from = line_start(text, from - 1);
            }
            let mut to = line_end(text, at);
            while to < text.len() && !empty(to + 1) {
                to = line_end(text, to + 1);
            }
            while around && to < text.len() && empty(to + 1) {
                to = line_end(text, to + 1);
            }
            Some(from..to)
        }
        _ => None,
    }
}

/// A pattern as Vim's: any case if all of it is in lower case.
fn pattern(text: &str) -> Option<Regex> {
    let any = if text.chars().any(char::is_uppercase) {
        "(?m)"
    } else {
        "(?mi)"
    };
    let regex = Regex::new(&format!("{any}{text}"));
    let plain = || Regex::new(&format!("{any}{}", regex::escape(text)));
    regex.or_else(|_| plain()).ok()
}

fn times(count: usize, start: usize, step: impl Fn(usize) -> usize) -> usize {
    (0..count).fold(start, |at, _| step(at))
}

/// Does to a text what the editor would do.
fn perform(text: &mut String, cursor: &mut usize, effect: &Effect) {
    match effect {
        Effect::Edit(range, new, to) => {
            text.replace_range(range.clone(), new);
            *cursor = *to;
        }
        Effect::Move(to) => *cursor = *to,
        Effect::Select(range, back) => *cursor = if *back { range.start } else { range.end },
        _ => {}
    }
}

/// The part of a text that is different, and what is there now.
fn difference(old: &str, new: &str) -> (Range<usize>, String) {
    let same = old.chars().zip(new.chars());
    let start: usize = same
        .take_while(|(a, b)| a == b)
        .map(|(char, _)| char.len_utf8())
        .sum();
    let same = old[start..].chars().rev().zip(new[start..].chars().rev());
    let end: usize = same
        .take_while(|(a, b)| a == b)
        .map(|(char, _)| char.len_utf8())
        .sum();
    (
        start..old.len() - end,
        new[start..new.len() - end].to_string(),
    )
}

impl Vim {
    pub fn new(mode: Mode, mappings: Mappings) -> Self {
        Self {
            mode,
            mappings,
            ..Self::default()
        }
    }

    /// Takes over a selection that was made with the mouse.
    pub fn select(&mut self, range: Range<usize>, text: &str) {
        self.reset();
        self.mode = Mode::Visual;
        self.anchor = range.start;
        self.head = previous(text, range.end).max(range.start);
    }

    /// `None` if the key is not for Vim, so that the editor handles it. Keys
    /// are named as in GPUI, letters are as typed.
    pub fn key(&mut self, key: &str, text: &str, cursor: usize) -> Option<Vec<Effect>> {
        if let Some(effects) = self.mapped(key, text, cursor) {
            return Some(effects);
        }
        self.press(key, text, cursor)
    }

    fn mapped(&mut self, key: &str, text: &str, cursor: usize) -> Option<Vec<Effect>> {
        if self.mappings.0.is_empty() || self.line.is_some() || self.prefix.is_some() {
            return None;
        }
        self.held.push(key.into());
        let mode = self.mode;
        let known = self.mappings.0.iter();
        let mut fits = known
            .filter(|mapping| mapping.modes.fits(mode) && mapping.from.starts_with(&self.held));
        let exact = fits.clone().find(|mapping| mapping.from == self.held);
        if let Some(mapping) = exact.cloned() {
            let typed = std::mem::take(&mut self.held);
            let (mut now, mut at) = (text.to_string(), cursor);
            // The start of it is in the text already.
            if mode == Mode::Insert {
                let length: usize = typed[..typed.len() - 1].iter().map(String::len).sum();
                let from = cursor.saturating_sub(length);
                if now.get(from..cursor) == Some(typed[..typed.len() - 1].concat().as_str()) {
                    now.replace_range(from..cursor, "");
                    at = from;
                }
            }
            return Some(self.feed(&mapping.to, mapping.again, text, now, at));
        }
        if fits.next().is_some() {
            return match mode {
                Mode::Insert => None,
                _ => Some(vec![]),
            };
        }
        let mut held = std::mem::take(&mut self.held);
        if mode == Mode::Insert {
            return self.starts_again(key, text, cursor);
        }
        if held.len() == 1 {
            return None;
        }
        // It was not a mapping after all.
        held.pop();
        let mut effects = self.feed(&held, false, text, text.into(), cursor);
        let (mut now, mut at) = (text.to_string(), cursor);
        for effect in &effects {
            perform(&mut now, &mut at, effect);
        }
        effects.extend(self.key(key, &now, at)?);
        Some(effects)
    }

    /// The last key of a failed mapping can be the first of another one.
    fn starts_again(&mut self, key: &str, text: &str, cursor: usize) -> Option<Vec<Effect>> {
        let mode = self.mode;
        let first = |mapping: &&Mapping| mapping.modes.fits(mode) && mapping.from[0] == key;
        let mapping = self.mappings.0.iter().find(first)?;
        if mapping.from.len() > 1 {
            self.held.push(key.into());
            return None;
        }
        let to = mapping.to.clone();
        Some(self.feed(&to, false, text, text.into(), cursor))
    }

    /// Presses keys on a copy of the text, and returns the change as one.
    fn feed(
        &mut self,
        keys: &[String],
        mapped: bool,
        old: &str,
        mut text: String,
        mut cursor: usize,
    ) -> Vec<Effect> {
        if self.depth > 20 {
            return vec![];
        }
        if self.depth == 0 {
            self.budget = 20_000;
        }
        self.depth += 1;
        let mut others = Vec::new();
        let mut selected = None;
        for key in keys {
            if self.budget == 0 {
                break;
            }
            self.budget -= 1;
            let effects = match mapped {
                true => self.key(key, &text, cursor),
                false => self.press(key, &text, cursor),
            };
            let Some(effects) = effects else {
                let typed = match key.as_str() {
                    "enter" => "\n",
                    "tab" => "\t",
                    "backspace" => {
                        let from = previous(&text, cursor);
                        text.replace_range(from..cursor, "");
                        cursor = from;
                        continue;
                    }
                    key if key.chars().count() == 1 => key,
                    _ => continue,
                };
                text.insert_str(cursor, typed);
                cursor += typed.len();
                continue;
            };
            for effect in effects {
                perform(&mut text, &mut cursor, &effect);
                match effect {
                    Effect::Edit(..) | Effect::Move(_) => selected = None,
                    Effect::Select(..) => selected = Some(effect),
                    _ => others.push(effect),
                }
            }
        }
        self.depth -= 1;
        let mut effects = Vec::new();
        let (range, new) = difference(old, &text);
        match range.is_empty() && new.is_empty() {
            true => effects.push(Effect::Move(cursor)),
            false => effects.push(Effect::Edit(range, new, cursor)),
        }
        effects.extend(selected);
        effects.extend(others);
        effects
    }

    /// A key, without the user's mappings.
    fn press(&mut self, key: &str, text: &str, cursor: usize) -> Option<Vec<Effect>> {
        let cursor = cursor.min(text.len());
        if let Some((_, keys)) = &mut self.recording {
            // Not those of a mapping, which has been recorded itself.
            if self.depth == 0 {
                keys.push(key.into());
            }
        }
        if self.line.is_some() {
            return self.line_key(key, text, cursor);
        }
        if self.mode == Mode::Insert {
            if key != "escape" && key != "ctrl-[" {
                return None;
            }
            self.mode = Mode::Normal;
            if let Some(before) = self.before.take() {
                self.inserted = difference(&before, text).1;
            }
            let left = match cursor > line_start(text, cursor) {
                true => previous(text, cursor),
                false => cursor,
            };
            return Some(vec![Effect::Move(left)]);
        }
        let was = self.mode;
        self.typed.push(key.into());
        let mut effects = self.command(key, text, cursor)?;
        if self.mode == Mode::Normal {
            let mut now = text.to_string();
            for effect in &mut effects {
                match effect {
                    Effect::Edit(range, new, to) => {
                        now.replace_range(range.clone(), new);
                        *to = on_char(&now, *to);
                    }
                    Effect::Move(to) => *to = on_char(&now, *to),
                    _ => {}
                }
            }
        }
        let waits = self.waits();
        self.pending = if waits {
            self.typed.concat()
        } else {
            String::new()
        };
        if !waits {
            let typed = std::mem::take(&mut self.typed);
            let edits = effects
                .iter()
                .any(|effect| matches!(effect, Effect::Edit(..)));
            if was == Mode::Normal && key != "." && (edits || self.mode == Mode::Insert) {
                self.change = typed;
                self.inserted.clear();
            }
            if self.mode == Mode::Insert {
                let (mut now, mut at) = (text.to_string(), cursor);
                for effect in &effects {
                    perform(&mut now, &mut at, effect);
                }
                self.before = Some(now);
            }
        }
        Some(effects)
    }

    fn waits(&self) -> bool {
        self.operator.is_some()
            || self.prefix.is_some()
            || self.count.is_some()
            || self.register.is_some()
    }

    fn visual(&self) -> bool {
        matches!(self.mode, Mode::Visual | Mode::VisualLine)
    }

    fn reset(&mut self) {
        self.count = None;
        self.operator_count = None;
        self.operator = None;
        self.prefix = None;
        self.register = None;
    }

    fn store(&mut self, text: &str, lines: bool, effects: &mut Vec<Effect>) {
        let register = self.register.take();
        match register {
            Some('+' | '*') => effects.push(Effect::Copy(text.into())),
            Some('_') => return,
            Some(name) if name.is_ascii_uppercase() => {
                let known = self.registers.entry(name.to_ascii_lowercase()).or_default();
                known.0.push_str(text);
                return;
            }
            Some(name) => {
                self.registers.insert(name, (text.into(), lines));
            }
            None => {}
        }
        self.registers.insert('"', (text.into(), lines));
    }

    fn stored(&self) -> Register {
        match self.register {
            Some('+' | '*') => {
                let lines = self.clipboard.ends_with('\n');
                let text = self.clipboard.strip_suffix('\n');
                (text.unwrap_or(&self.clipboard).into(), lines)
            }
            name => {
                let name = name.unwrap_or('"').to_ascii_lowercase();
                self.registers.get(&name).cloned().unwrap_or_default()
            }
        }
    }

    fn command(&mut self, key: &str, text: &str, cursor: usize) -> Option<Vec<Effect>> {
        let visual = self.visual();
        let at = if visual {
            self.head.min(text.len())
        } else {
            cursor
        };
        if key == "escape" || key == "ctrl-[" {
            if !visual && !self.waits() {
                self.typed.clear();
                return None;
            }
            self.leave_visual();
            self.reset();
            return Some(vec![Effect::Move(at)]);
        }
        let char = match key {
            "ctrl-r" => {
                self.reset();
                return Some(vec![Effect::Redo]);
            }
            "ctrl-p" => return Some(vec![Effect::QuickSearch]),
            "ctrl-d" | "ctrl-u" => {
                let count = self.take_count() * 15;
                let column = self.column(text, at);
                let down = key == "ctrl-d";
                let to = times(count, at, |at| vertical(text, at, column, down));
                return Some(self.motion(to, false, true, text, at));
            }
            "left" | "backspace" => 'h',
            "right" => 'l',
            "up" => 'k',
            "down" => 'j',
            "home" => '0',
            "end" => '$',
            "delete" => 'x',
            "enter" => '+',
            "tab" => {
                self.typed.clear();
                return Some(vec![]);
            }
            _ => {
                let mut chars = key.chars();
                let (Some(char), None) = (chars.next(), chars.next()) else {
                    self.typed.clear();
                    return None;
                };
                char
            }
        };
        if let Some(prefix) = self.prefix.take() {
            return Some(self.prefixed(prefix, char, text, at));
        }
        if char.is_ascii_digit() && (char != '0' || self.count.is_some()) {
            let digit = char as usize - '0' as usize;
            self.count = Some((self.count.unwrap_or(0) * 10 + digit).min(99_999));
            return Some(vec![]);
        }
        let object = self.operator.is_some() || visual;
        if matches!(char, 'g' | 'f' | 't' | 'F' | 'T' | '"' | '\'' | '`')
            || object && matches!(char, 'i' | 'a')
            || !object && matches!(char, 'm' | '@')
            || char == 'r'
            || char == 'q' && self.recording.is_none()
        {
            self.prefix = Some(char);
            return Some(vec![]);
        }
        if let ':' | '/' | '?' = char {
            self.line = Some(char.into());
            return Some(vec![]);
        }
        if visual && let Some(effects) = self.visual_command(char, text, at) {
            return Some(effects);
        }
        if let Some(operator) = self.operator
            && char == operator
        {
            let count = self.take_count();
            let end = times(count - 1, line_end(text, at), |end| {
                line_end(text, (end + 1).min(text.len()))
            });
            return Some(self.operate(operator, line_start(text, at)..end, true, text, at));
        }
        if let Some((to, inclusive, lines)) = self.target(char, text, at) {
            return Some(self.motion(to, inclusive, lines, text, at));
        }
        Some(self.normal_command(char, text, at))
    }

    /// The count before the operator times the one after it.
    fn take_count(&mut self) -> usize {
        self.count.take().unwrap_or(1) * self.operator_count.take().unwrap_or(1)
    }

    fn column(&mut self, text: &str, at: usize) -> usize {
        let now = text[line_start(text, at)..at].chars().count();
        let column = self.column.unwrap_or(now);
        // Clamped at the end of a shorter line.
        let column = match on_char(text, line_end(text, at)) == at {
            true => column.max(now),
            false => now,
        };
        self.column = Some(column);
        column
    }

    /// Where a motion goes, whether the character there is a part of it, and
    /// whether it is about whole lines.
    fn target(&mut self, char: char, text: &str, at: usize) -> Option<(usize, bool, bool)> {
        let explicit = self.count;
        let count = explicit.unwrap_or(1) * self.operator_count.unwrap_or(1);
        if !matches!(char, 'j' | 'k') {
            self.column = None;
        }
        Some(match char {
            'h' => {
                let start = line_start(text, at);
                (
                    times(count, at, |at| previous(text, at).max(start)),
                    false,
                    false,
                )
            }
            'l' | ' ' => {
                let end = line_end(text, at);
                (times(count, at, |at| next(text, at).min(end)), false, false)
            }
            'j' | 'k' => {
                let column = self.column(text, at);
                let to = times(count, at, |at| vertical(text, at, column, char == 'j'));
                (to, false, true)
            }
            '+' | '-' => {
                let to = times(count, at, |at| vertical(text, at, 0, char == '+'));
                (first_char(text, to), false, true)
            }
            // `cw` leaves the space after the word.
            'w' | 'W' if self.operator == Some('c') && class_at(text, at, true) != Some(0) => {
                let big = char == 'W';
                let class = class_at(text, at, big);
                let ends = class_at(text, next(text, at), big) != class;
                let to = match ends {
                    true => times(count - 1, at, |at| word_end(text, at, big)),
                    false => times(count, at, |at| word_end(text, at, big)),
                };
                (to, true, false)
            }
            'w' | 'W' => {
                let mut to = times(count, at, |at| word_forward(text, at, char == 'W'));
                // `dw` on the last word leaves the line break.
                if self.operator.is_some() && to > line_end(text, at) {
                    let gap = text[..to].trim_end().len();
                    to = gap.max(line_end(text, at));
                }
                (to, false, false)
            }
            'b' | 'B' => {
                let to = times(count, at, |at| word_back(text, at, char == 'B'));
                (to, false, false)
            }
            'e' | 'E' => {
                let to = times(count, at, |at| word_end(text, at, char == 'E'));
                (to, true, false)
            }
            '0' => (line_start(text, at), false, false),
            '^' | '_' => (first_char(text, at), false, false),
            '$' => {
                self.column = Some(usize::MAX);
                let end = times(count - 1, at, |at| (line_end(text, at) + 1).min(text.len()));
                (line_end(text, end), false, false)
            }
            'G' => {
                let to =
                    explicit.map_or(line_start(text, text.len()), |line| line_number(text, line));
                (first_char(text, to), false, true)
            }
            '{' | '}' => {
                let to = times(count, at, |at| paragraph(text, at, char == '}'));
                (to, false, false)
            }
            '%' => (matching(text, at)?, true, false),
            ';' | ',' => {
                let (kind, wanted) = self.find?;
                let flipped = match kind.is_lowercase() {
                    true => kind.to_ascii_uppercase(),
                    false => kind.to_ascii_lowercase(),
                };
                let kind = if char == ';' { kind } else { flipped };
                let (to, inclusive) = find(text, at, kind, wanted, count, true)?;
                (to, inclusive, false)
            }
            'n' | 'N' => {
                let (_, forward) = self.search.clone()?;
                (
                    self.found(text, at, forward == (char == 'n'), count)?,
                    false,
                    false,
                )
            }
            '*' | '#' => {
                let word = object(text, at, false, 'w')?;
                let word = format!(r"\b{}\b", regex::escape(&text[word]));
                self.search = Some((word, char == '*'));
                (self.found(text, at, char == '*', count)?, false, false)
            }
            _ => return None,
        })
    }

    fn found(&self, text: &str, at: usize, forward: bool, count: usize) -> Option<usize> {
        let regex = pattern(&self.search.as_ref()?.0)?;
        let places: Vec<_> = regex.find_iter(text).map(|found| found.start()).collect();
        let last = places.len().checked_sub(1)?;
        let index = match forward {
            true => places.partition_point(|place| *place <= at) + count - 1,
            false => {
                let before = places.partition_point(|place| *place < at);
                (before + places.len() - count % places.len()) % places.len()
            }
        };
        places.get(index % (last + 1)).copied()
    }

    fn motion(
        &mut self,
        to: usize,
        inclusive: bool,
        lines: bool,
        text: &str,
        at: usize,
    ) -> Vec<Effect> {
        if let Some(operator) = self.operator {
            let (from, to) = (at.min(to), at.max(to));
            let range = match (lines, inclusive) {
                (true, _) => line_start(text, from)..line_end(text, to),
                (_, true) => from..next(text, to),
                _ => from..to,
            };
            return self.operate(operator, range, lines, text, from);
        }
        self.reset();
        if self.visual() {
            self.head = to;
            vec![self.selection(text)]
        } else {
            vec![Effect::Move(to)]
        }
    }

    /// The selected part, whole characters or lines.
    fn selected(&self, text: &str) -> Range<usize> {
        let (from, to) = (self.anchor.min(self.head), self.anchor.max(self.head));
        let (from, to) = (from.min(text.len()), to.min(text.len()));
        match self.mode {
            Mode::VisualLine => line_start(text, from)..line_end(text, to),
            _ => from..next(text, to),
        }
    }

    fn selection(&self, text: &str) -> Effect {
        Effect::Select(self.selected(text), self.head < self.anchor)
    }

    fn leave_visual(&mut self) {
        if self.visual() {
            self.last_visual = Some((self.mode, self.anchor, self.head));
        }
        self.mode = Mode::Normal;
    }

    fn visual_command(&mut self, char: char, text: &str, at: usize) -> Option<Vec<Effect>> {
        let lines = self.mode == Mode::VisualLine;
        let range = self.selected(text);
        let operator = match char {
            'x' => 'd',
            's' => 'c',
            'd' | 'c' | 'y' | '>' | '<' | '~' | 'u' | 'U' => char,
            'D' | 'X' | 'Y' | 'C' | 'S' | 'R' => {
                self.leave_visual();
                let operator = match char {
                    'Y' => 'y',
                    'D' | 'X' => 'd',
                    _ => 'c',
                };
                let range = line_start(text, range.start)..line_end(text, range.end);
                return Some(self.operate(operator, range, true, text, at));
            }
            'v' | 'V' => {
                let mode = if char == 'v' {
                    Mode::Visual
                } else {
                    Mode::VisualLine
                };
                self.reset();
                if self.mode == mode {
                    self.leave_visual();
                    return Some(vec![Effect::Move(at)]);
                }
                self.mode = mode;
                return Some(vec![self.selection(text)]);
            }
            'o' => {
                std::mem::swap(&mut self.anchor, &mut self.head);
                return Some(vec![self.selection(text)]);
            }
            'p' | 'P' => {
                let (new, new_lines) = self.stored();
                self.leave_visual();
                self.reset();
                let mut effects = Vec::new();
                self.store(&text[range.clone()], lines, &mut effects);
                let new = match (new_lines, lines) {
                    (true, false) => format!("\n{new}\n"),
                    _ => new,
                };
                let to = range.start + usize::from(new_lines && !lines);
                effects.push(Effect::Edit(range, new, to));
                return Some(effects);
            }
            'J' => {
                let count = text[range.clone()].matches('\n').count();
                self.leave_visual();
                self.reset();
                return Some(join(text, range.start, count.max(1)));
            }
            _ => return None,
        };
        self.leave_visual();
        let from = if lines && operator == 'y' {
            at.min(self.anchor)
        } else {
            range.start
        };
        Some(self.operate(operator, range, lines, text, from))
    }

    fn prefixed(&mut self, prefix: char, char: char, text: &str, at: usize) -> Vec<Effect> {
        let count = self.count.unwrap_or(1) * self.operator_count.unwrap_or(1);
        match (prefix, char) {
            ('g', 'g') => {
                let to = self.count.map_or(0, |line| line_number(text, line));
                return self.motion(first_char(text, to), false, true, text, at);
            }
            ('g', 'e') => {
                let back = |at: usize| {
                    let start = word_back(text, next(text, at), false);
                    let mut at = previous(text, start);
                    while at > 0 && class_at(text, at, false) == Some(0) {
                        at = previous(text, at);
                    }
                    at
                };
                let to = times(count, at, back);
                return self.motion(to, true, false, text, at);
            }
            ('g', 'v') => {
                self.reset();
                let Some((mode, anchor, head)) = self.last_visual else {
                    return vec![];
                };
                let last = text.len();
                (self.mode, self.anchor, self.head) = (mode, anchor.min(last), head.min(last));
                return vec![self.selection(text)];
            }
            ('g', 'u' | 'U' | '~') if self.visual() => {
                return self.visual_command(char, text, at).unwrap_or_default();
            }
            ('g', 'u' | 'U' | '~') => {
                self.operator_count = self.count.take();
                self.operator = Some(char);
                return vec![];
            }
            ('i' | 'a', _) => {
                let Some(range) = object(text, at, prefix == 'a', char) else {
                    self.reset();
                    return vec![];
                };
                if self.visual() {
                    self.anchor = range.start;
                    self.head = previous(text, range.end).max(range.start);
                    return vec![self.selection(text)];
                }
                let operator = self.operator.unwrap_or('y');
                return self.operate(operator, range, char == 'p', text, at);
            }
            ('f' | 't' | 'F' | 'T', _) => {
                self.find = Some((prefix, char));
                if let Some((to, inclusive)) = find(text, at, prefix, char, count, false) {
                    return self.motion(to, inclusive, false, text, at);
                }
            }
            ('"', _) => {
                self.register = Some(char);
                return vec![];
            }
            ('m', _) => {
                self.marks.insert(char, at);
            }
            ('\'' | '`', _) => {
                if let Some(mark) = self.marks.get(&char) {
                    let mark = mark.min(&text.len()).to_owned();
                    if text.is_char_boundary(mark) {
                        let lines = prefix == '\'';
                        let to = if lines { first_char(text, mark) } else { mark };
                        return self.motion(to, false, lines, text, at);
                    }
                }
            }
            ('r', _) => {
                let range = match self.visual() {
                    true => self.selected(text),
                    false => at..times(count, at, |at| next(text, at)),
                };
                let old = &text[range.clone()];
                self.leave_visual();
                self.reset();
                if old.is_empty() || old.contains('\n') && old.chars().count() == count {
                    return vec![];
                }
                let new: String = old
                    .chars()
                    .map(|old| if old == '\n' { old } else { char })
                    .collect();
                let to = previous(&new, new.len()) + range.start;
                return vec![Effect::Edit(range, new, to)];
            }
            ('q', _) => self.recording = Some((char, Vec::new())),
            ('@', _) => {
                let name = if char == '@' {
                    self.last_macro
                } else {
                    Some(char)
                };
                self.reset();
                self.typed.clear();
                let keys = name.and_then(|name| self.macros.get(&name).cloned());
                let Some(keys) = keys else {
                    return vec![];
                };
                self.last_macro = name;
                return self.feed(
                    &vec![keys; count.min(1000)].concat(),
                    true,
                    text,
                    text.into(),
                    at,
                );
            }
            _ => {}
        }
        self.reset();
        vec![]
    }

    fn operate(
        &mut self,
        operator: char,
        range: Range<usize>,
        lines: bool,
        text: &str,
        at: usize,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        let old = &text[range.clone()];
        match operator {
            'y' => {
                self.store(old, lines, &mut effects);
                effects.push(Effect::Move(if lines { at } else { range.start }));
            }
            'c' => {
                self.store(old, lines, &mut effects);
                self.mode = Mode::Insert;
                let from = if lines {
                    first_char(text, range.start)
                } else {
                    range.start
                };
                effects.push(Effect::Edit(from..range.end, String::new(), from));
            }
            'd' => {
                self.store(old, lines, &mut effects);
                // Whole lines go with one line break.
                let range = match lines {
                    false => range,
                    true if range.end < text.len() => range.start..range.end + 1,
                    true => range.start.saturating_sub(1)..range.end,
                };
                let left = format!("{}{}", &text[..range.start], &text[range.end..]);
                let to = range.start.min(left.len());
                let to = if lines { first_char(&left, to) } else { to };
                effects.push(Effect::Edit(range, String::new(), to));
            }
            '>' | '<' => {
                let range = line_start(text, range.start)..line_end(text, range.end);
                let shift = |line: &str| match (operator, line.is_empty()) {
                    ('>', false) => format!("  {line}"),
                    ('>', true) => String::new(),
                    _ => {
                        let spaces = line
                            .bytes()
                            .take(2)
                            .take_while(|byte| *byte == b' ')
                            .count();
                        let tab = usize::from(line.starts_with('\t'));
                        line[spaces.max(tab)..].into()
                    }
                };
                let new: Vec<_> = text[range.clone()].split('\n').map(shift).collect();
                let new = new.join("\n");
                let to = range.start + first_char(&new, 0);
                effects.push(Effect::Edit(range, new, to));
            }
            _ => {
                let flip = |char: char| -> String {
                    match (operator, char.is_lowercase()) {
                        ('U', _) | ('~', true) => char.to_uppercase().collect(),
                        _ => char.to_lowercase().collect(),
                    }
                };
                let new = old.chars().map(flip).collect();
                let to = if lines { at } else { range.start };
                effects.push(Effect::Edit(range, new, to));
            }
        }
        self.reset();
        effects
    }

    fn normal_command(&mut self, char: char, text: &str, at: usize) -> Vec<Effect> {
        if matches!(char, 'd' | 'c' | 'y' | '>' | '<') && self.operator.is_none() {
            self.operator = Some(char);
            self.operator_count = self.count.take();
            return vec![];
        }
        if self.operator.is_some() {
            self.reset();
            return vec![];
        }
        let count = self.count.take().unwrap_or(1);
        let (start, end) = (line_start(text, at), line_end(text, at));
        let right = times(count, at, |at| next(text, at).min(end));
        let effects = match char {
            'i' | 'a' | 'I' | 'A' => {
                self.mode = Mode::Insert;
                vec![Effect::Move(match char {
                    'i' => at,
                    'a' => next(text, at).min(end),
                    'I' => first_char(text, at),
                    _ => end,
                })]
            }
            'o' | 'O' => {
                self.mode = Mode::Insert;
                let indent = &text[start..first_char(text, at)];
                match char {
                    'o' => {
                        let new = format!("\n{indent}");
                        let to = end + new.len();
                        vec![Effect::Edit(end..end, new, to)]
                    }
                    _ => {
                        let to = start + indent.len();
                        vec![Effect::Edit(start..start, format!("{indent}\n"), to)]
                    }
                }
            }
            'v' | 'V' => {
                self.mode = if char == 'v' {
                    Mode::Visual
                } else {
                    Mode::VisualLine
                };
                (self.anchor, self.head) = (at, at);
                vec![self.selection(text)]
            }
            'x' if at == right => vec![],
            'x' => self.operate('d', at..right, false, text, at),
            'X' => {
                let from = times(count, at, |at| previous(text, at).max(start));
                self.operate('d', from..at, false, text, at)
            }
            's' => self.operate('c', at..right, false, text, at),
            'S' => self.operate('c', start..end, true, text, at),
            'D' => self.operate('d', at..end, false, text, at),
            'C' => self.operate('c', at..end, false, text, at),
            'Y' => self.operate('y', start..end, true, text, at),
            '~' if at < right => {
                let mut effects = self.operate('~', at..right, false, text, at);
                if let Some(Effect::Edit(_, new, to)) = effects.last_mut() {
                    *to = at + new.len();
                }
                effects
            }
            'J' => join(text, at, (count - 1).max(1)),
            'p' | 'P' => {
                let (new, lines) = self.stored();
                if new.is_empty() && !lines {
                    vec![]
                } else if lines {
                    let new = vec![new; count].join("\n");
                    let (place, new, to) = match char {
                        'p' => (end, format!("\n{new}"), end + 1),
                        _ => (start, format!("{new}\n"), start),
                    };
                    let mut now = text.to_string();
                    now.insert_str(place, &new);
                    vec![Effect::Edit(place..place, new, first_char(&now, to))]
                } else {
                    let new = new.repeat(count);
                    let place = if char == 'p' {
                        next(text, at).min(end)
                    } else {
                        at
                    };
                    let to = place + previous(&new, new.len());
                    vec![Effect::Edit(place..place, new, to)]
                }
            }
            'u' => vec![Effect::Undo; count.min(100)],
            '.' => {
                let mut keys = self.change.clone();
                if keys.is_empty() {
                    return vec![];
                }
                let inserted = self.inserted.clone();
                self.typed.clear();
                self.recording_off(|vim| {
                    let (mut now, mut to) = (text.to_string(), at);
                    for effect in vim.feed(&keys, false, text, text.into(), at) {
                        perform(&mut now, &mut to, &effect);
                    }
                    if vim.mode == Mode::Insert {
                        now.insert_str(to, &inserted);
                        to += inserted.len();
                        vim.mode = Mode::Normal;
                        vim.before = None;
                        to = previous(&now, to).max(line_start(&now, to));
                    }
                    vim.change = std::mem::take(&mut keys);
                    vim.inserted.clone_from(&inserted);
                    let (range, new) = difference(text, &now);
                    vec![Effect::Edit(range, new, to)]
                })
            }
            'q' => {
                if let Some((name, mut keys)) = self.recording.take() {
                    // The key that ends it.
                    keys.pop();
                    self.macros.insert(name, keys);
                }
                vec![]
            }
            _ => vec![],
        };
        self.reset();
        effects
    }

    /// Does something whose keys are not a part of a macro.
    fn recording_off<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        let recording = self.recording.take();
        let result = run(self);
        self.recording = recording;
        result
    }

    /// A key while a command or a search is typed.
    fn line_key(&mut self, key: &str, text: &str, cursor: usize) -> Option<Vec<Effect>> {
        let line = self.line.as_mut()?;
        let at = if matches!(self.mode, Mode::Visual | Mode::VisualLine) {
            self.head.min(text.len())
        } else {
            cursor
        };
        match key {
            "enter" => {}
            "escape" | "ctrl-[" => {
                self.line = None;
                self.typed.clear();
                self.reset();
                return Some(vec![]);
            }
            "backspace" => {
                line.pop();
                if line.is_empty() {
                    self.line = None;
                    self.typed.clear();
                    self.reset();
                }
                return Some(vec![]);
            }
            key if key.chars().count() == 1 => {
                line.push_str(key);
                return Some(vec![]);
            }
            // Such as pasting, which the editor must not do meanwhile.
            _ => return Some(vec![]),
        }
        let line = self.line.take().unwrap_or_default();
        self.typed.clear();
        let (kind, typed) = line.split_at(1);
        if kind == ":" {
            self.reset();
            return Some(self.run_line(typed.trim(), text, at));
        }
        let forward = kind == "/";
        if !typed.is_empty() {
            self.search = Some((typed.into(), forward));
        }
        let count = self.count.unwrap_or(1);
        let Some(to) = self.found(text, at, forward, count) else {
            self.reset();
            return Some(vec![]);
        };
        Some(self.motion(to, false, false, text, at))
    }

    fn run_line(&mut self, line: &str, text: &str, at: usize) -> Vec<Effect> {
        let selected = self.visual().then(|| self.selected(text));
        self.leave_visual();
        if let Ok(number) = line.parse() {
            return vec![Effect::Move(first_char(text, line_number(text, number)))];
        }
        let (range, rest) = if let Some(rest) = line.strip_prefix('%') {
            (0..text.len(), rest)
        } else {
            let range = selected.unwrap_or(at..at);
            let range = line_start(text, range.start)..line_end(text, range.end);
            (range, line)
        };
        if let Some(rest) = rest.strip_prefix('s')
            && let Some(mark) = rest
                .chars()
                .next()
                .filter(|char| char.is_ascii_punctuation())
        {
            let mut parts = rest[1..].split(mark);
            let (from, to) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            let flags = parts.next().unwrap_or("");
            let Some(regex) = pattern(from).filter(|_| !from.is_empty()) else {
                return vec![];
            };
            let limit = usize::from(!flags.contains('g'));
            let lines = text[range.clone()].split('\n');
            let new: Vec<_> = lines.map(|line| regex.replacen(line, limit, to)).collect();
            let start = range.start;
            return vec![Effect::Edit(range, new.join("\n"), start)];
        }
        match line {
            "" | "noh" | "nohl" | "nohlsearch" => vec![],
            "u" | "undo" => vec![Effect::Undo],
            "red" | "redo" => vec![Effect::Redo],
            line => vec![Effect::Run(line.into())],
        }
    }
}

/// Where a line starts, counted from 1. The last one if there are fewer.
fn line_number(text: &str, line: usize) -> usize {
    let mut starts = text.match_indices('\n').map(|(at, _)| at + 1);
    match line {
        0 | 1 => 0,
        line => starts
            .nth(line - 2)
            .unwrap_or_else(|| line_start(text, text.len())),
    }
}

/// Where a character is in the line, and whether it is a part of the motion.
fn find(
    text: &str,
    at: usize,
    kind: char,
    wanted: char,
    count: usize,
    again: bool,
) -> Option<(usize, bool)> {
    let till = matches!(kind, 't' | 'T');
    if kind.is_lowercase() {
        let mut from = next(text, at);
        // Repeating `t` must not find the same one.
        if till && again {
            from = next(text, from);
        }
        let line = text.get(from..line_end(text, at))?;
        let found = from + line.match_indices(wanted).nth(count - 1)?.0;
        Some((if till { previous(text, found) } else { found }, true))
    } else {
        let mut end = at;
        if till && again {
            end = previous(text, end);
        }
        let start = line_start(text, at);
        let line = text.get(start..end)?;
        let found = start + line.rmatch_indices(wanted).nth(count - 1)?.0;
        Some((if till { next(text, found) } else { found }, false))
    }
}

fn join(text: &str, at: usize, count: usize) -> Vec<Effect> {
    let start = line_end(text, at);
    if start == text.len() {
        return vec![];
    }
    let end = times(count, start, |end| {
        line_end(text, (end + 1).min(text.len()))
    });
    let lines = text[start + 1..end].split('\n').map(str::trim);
    let mut new = String::new();
    let mut last = start;
    for line in lines {
        last = start + new.len();
        if !line.is_empty() && !line.starts_with(')') {
            new.push(' ');
        }
        new.push_str(line);
    }
    vec![Effect::Edit(start..end, new, last)]
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Editor {
        vim: Vim,
        text: String,
        cursor: usize,
        others: Vec<Effect>,
    }

    impl Editor {
        fn new(text: &str, cursor: usize) -> Self {
            Self {
                vim: Vim::default(),
                text: text.into(),
                cursor,
                others: vec![],
            }
        }

        /// Types as in a vimrc. In insert mode, text goes in as it is.
        fn press(&mut self, typed: &str) -> &mut Self {
            for key in keys(typed) {
                match self.vim.key(&key, &self.text, self.cursor) {
                    None if key.chars().count() == 1 => {
                        self.text.insert_str(self.cursor, &key);
                        self.cursor += key.len();
                    }
                    None => {}
                    Some(effects) => {
                        for effect in effects {
                            perform(&mut self.text, &mut self.cursor, &effect);
                            if !matches!(
                                effect,
                                Effect::Edit(..) | Effect::Move(_) | Effect::Select(..)
                            ) {
                                self.others.push(effect);
                            }
                        }
                    }
                }
            }
            self
        }
    }

    /// The text with `|` as the cursor, before and after typing.
    #[track_caller]
    fn check(before: &str, typed: &str, after: &str) {
        let cursor = before.find('|').unwrap();
        let mut editor = Editor::new(&before.replacen('|', "", 1), cursor);
        editor.press(typed);
        editor.text.insert(editor.cursor, '|');
        assert_eq!(editor.text, after, "{before} {typed}");
    }

    #[test]
    fn moves() {
        check("|select id, name", "w", "select |id, name");
        check("|select id, name", "3w", "select id, |name");
        check("|a.b c", "W", "a.b |c");
        check("|select id", "e", "selec|t id");
        check("select i|d", "ge", "selec|t id");
        check("select id|", "bb", "|select id");
        check("ab|cd\nx\nabcd", "jj", "abcd\nx\nab|cd");
        check("|a\nb\nc", "G", "a\nb\n|c");
        check("|a\nb\nc", "2G", "a\n|b\nc");
        check("a\nb\n|c", "gg", "|a\nb\nc");
        check("|ab", "$", "a|b");
        check("|a,b,c", "f,", "a|,b,c");
        check("|a,b,c", "f,;", "a,b|,c");
        check("|a,b,c", "t,", "|a,b,c");
        check("|a,b,c", "t,;", "a,|b,c");
        check("a,b,|c", "F,", "a,b|,c");
        check("a,b,|c", "2F,;", "a|,b,c");
        check("|a\n\nb", "}", "a\n|\nb");
        check("|f(a(b))", "%", "f(a(b)|)");
        check("f(a(b)|)", "%", "f|(a(b))");
    }

    #[test]
    fn changes_text() {
        check("|select id", "dw", "|id");
        check("a |b\nc", "dw", "a| \nc");
        check("a\n|b\nc", "dd", "a\n|c");
        check("|a\nb\nc", "2dd", "|c");
        check("|a\nb\nc", "dj", "|c");
        check("select |id from", "cwname<Esc>", "select nam|e from");
        check("f(|a, b)", "ci(x<Esc>", "f(|x)");
        check("a = 'x|y'", "ci'z<Esc>", "a = '|z'");
        check("a |b c", "daw", "a |c");
        check("|ab c", "D", "|");
        check("a|b c", "xx", "a|c");
        check("|abc", "rx", "|xbc");
        check("|abc", "~~", "AB|c");
        check("a |abc d", "gUiw", "a |ABC d");
        check("|a\n  b", "J", "a| b");
        check("|a\nb", ">>", "  |a\nb");
        check("    |a", "<<", "  |a");
        check("  |a", "ob<Esc>", "  a\n  |b");
        check("|a", "Ob<Esc>", "|b\na");
        check("|a b a", ":s/a/x/g<CR>", "|x b x");
        check("|a\na", ":%s/a/x/<CR>", "|x\nx");
    }

    #[test]
    fn yanks_and_selects() {
        check("|a\nb", "yyp", "a\n|a\nb");
        check("|a\nb", "ddp", "b\n|a");
        check("|one two", "ved", "| two");
        check("|a\nb\nc", "Vjd", "|c");
        check("|ab cd", "yiwwviwp", "ab |ab");
        check("|ab cd", "\"ayiww\"byiw\"aP", "ab a|bcd");
        check("|a b", "vyvlogv<Esc>", "|a b");
        check("|é x", "x", "| x");
        let mut editor = Editor::new("a b", 0);
        editor.press("\"+yiw");
        assert_eq!(editor.others, [Effect::Copy("a".into())]);
        editor.vim.clipboard = "z".into();
        editor.press("\"+P");
        assert_eq!(editor.text, "za b");
    }

    #[test]
    fn repeats_and_records() {
        check("|a b c", "dw.", "|c");
        check("|a b c", "cwx<Esc>w.", "x |x c");
        check("|a\nb\nc", "A,<Esc>j.j.", "a,\nb,\nc|,");
        check("|a\nb\nc", "qqA;<Esc>jq2@q", "a;\nb;\nc|;");
    }

    #[test]
    fn searches() {
        check("|a b A b", "/b<CR>", "a |b A b");
        check("|a b A b", "/b<CR>n", "a b A |b");
        check("|a b A b", "/b<CR>nn", "a |b A b");
        check("|a b A b", "?b<CR>", "a b A |b");
        check("|a b a", "*", "a b |a");
        check("|a b c", "d/c<CR>", "|c");
        check("|a(b", "/(<CR>", "a|(b");
        let mut editor = Editor::new("a\nb", 0);
        editor.press(":w<CR>:tabnew x<CR>:2<CR>");
        assert_eq!(editor.cursor, 2);
        let run = |name: &str| Effect::Run(name.into());
        assert_eq!(editor.others, [run("w"), run("tabnew x")]);
        // Nothing to leave: the key is for the app.
        assert_eq!(editor.vim.key("escape", "a", 0), None);
        editor.press("/ab<BS><BS><BS>x");
        assert_eq!(editor.text, "a\n");
    }

    #[test]
    fn maps_keys() {
        let file = "\" mine\nlet mapleader = \" \"\nimap jk <Esc>\nnnoremap <leader>w :w<CR>\n\
                    nnoremap j gj\nnoremap H ^\nnmap x\nmap a ab\nfoo\nset nu\nnnoremap ; :\nnunmap ;";
        let (mappings, problems) = Mappings::parse(file);
        let lines: Vec<_> = problems.iter().map(|(line, _)| *line).collect();
        assert_eq!(lines, [7, 8, 9]);
        assert_eq!(mappings.0.len(), 4);
        let mut editor = Editor::new("  a", 2);
        editor.vim.mappings = mappings;
        editor.press("ijijk");
        assert_eq!(
            (editor.text.as_str(), editor.vim.mode),
            ("  jia", Mode::Normal)
        );
        editor.press("$H w");
        assert_eq!(editor.cursor, 2);
        assert_eq!(editor.others, [Effect::Run("w".into())]);
        editor.press("ijx<Esc>");
        assert_eq!(editor.text, "  jxjia");
    }

    #[test]
    fn never_panics() {
        let typed = "hjklwbeWBEge0^$GxDpPddyyvldVdo<Esc>O<Esc>cc<Esc>99jfziwgg{}%;,nN*#~J>><<\
                     ciwé<Esc>.u<C-r>@aqaqgvd:9<CR>:s/x/y<CR>/x<CR>rxdapyi(\"_dwX<C-d><C-u>ma'a`aVjJgUU";
        for text in ["", "\n", "\n\n", "é", "a\n", "日本 語\né", "(a\n\n b)"] {
            for cursor in [0, text.len()] {
                Editor::new(text, cursor).press(typed).press(typed);
            }
        }
    }
}
