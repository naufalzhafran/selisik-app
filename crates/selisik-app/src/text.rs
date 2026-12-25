//! Small pieces of text.

/// Such as `5 minutes ago`.
pub fn time_ago(seconds: i64) -> String {
    let units = [
        (31_556_952, "year"),
        (2_629_746, "month"),
        (604_800, "week"),
        (86_400, "day"),
        (3_600, "hour"),
        (60, "minute"),
    ];
    for (length, name) in units {
        let count = seconds / length;
        if count > 0 {
            let plural = if count == 1 { "" } else { "s" };
            return format!("{count} {name}{plural} ago");
        }
    }
    "just now".into()
}

/// Whether the letters and digits of `query` are in `text`, in order. Returns a
/// score, better if higher, and which bytes of `text` matched.
pub fn fuzzy(query: &str, text: &str) -> Option<(i64, Vec<usize>)> {
    let wanted: Vec<char> = lower(query).map(|(_, letter)| letter).collect();
    if wanted.is_empty() {
        return None;
    }
    let letters: Vec<_> = lower(text).collect();
    // The matches that start at each place, because the first is often not the best.
    let starts = letters
        .iter()
        .enumerate()
        .filter(|(_, (_, letter))| *letter == wanted[0]);
    let mut best: Option<(i64, Vec<usize>)> = None;
    for (start, _) in starts {
        let mut matched = Vec::with_capacity(wanted.len());
        let mut score = 0;
        let mut previous = None;
        let mut index = start;
        for letter in &wanted {
            let Some(found) = letters[index..].iter().position(|(_, l)| l == letter) else {
                break;
            };
            index += found;
            let place = letters[index].0;
            let word_start =
                place == 0 || !text[..place].ends_with(|before: char| before.is_alphanumeric());
            score += match previous {
                Some(previous) if previous + 1 == index => 8,
                _ if word_start => 6,
                _ => 0,
            };
            matched.push(place);
            previous = Some(index);
            index += 1;
        }
        if matched.len() < wanted.len() {
            break;
        }
        score -= letters.len() as i64 / 4 + start as i64 / 4;
        if best.as_ref().is_none_or(|(highest, _)| score > *highest) {
            best = Some((score, matched));
        }
    }
    best
}

fn lower(text: &str) -> impl Iterator<Item = (usize, char)> + '_ {
    text.char_indices()
        .filter(|(_, letter)| letter.is_alphanumeric())
        .map(|(index, letter)| (index, letter.to_lowercase().next().unwrap_or(letter)))
}

/// A number of bytes, such as `1.5 MB`.
pub fn file_size(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1000. && unit + 1 < units.len() {
        size /= 1000.;
        unit += 1;
    }
    // Three digits, without zeros at the end.
    let digits = match size {
        size if size < 10. => 2,
        size if size < 100. => 1,
        _ => 0,
    };
    let number = format!("{size:.digits$}");
    let number = match number.contains('.') {
        true => number.trim_end_matches('0').trim_end_matches('.'),
        false => &number,
    };
    format!("{number} {}", units[unit])
}

/// The last two folders of a path, as `…/a/b`.
pub fn short_folder(path: &str) -> String {
    let parts: Vec<_> = path.split(['/', '\\']).collect();
    let folders = &parts[..parts.len() - 1];
    match folders.len() {
        0 => path.into(),
        1..=3 => folders.join("/"),
        count => format!("…/{}", folders[count - 2..].join("/")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_how_long_ago() {
        let texts = [0, 59, 60, 7200, 86_400, 1_300_000, 70_000_000].map(time_ago);
        assert_eq!(
            texts,
            [
                "just now",
                "just now",
                "1 minute ago",
                "2 hours ago",
                "1 day ago",
                "2 weeks ago",
                "2 years ago"
            ]
        );
    }

    #[test]
    fn finds_letters_in_order() {
        assert!(fuzzy("ord", "public.orders").is_some());
        assert!(fuzzy("xyz", "public.orders").is_none());
        assert!(fuzzy("", "public.orders").is_none());
        // Signs do not matter, and whole words win.
        let score = |text| fuzzy("order_items", text).unwrap().0;
        assert!(score("order_items") > score("old_reminder_item_sizes_order_items_x"));
        let (_, matched) = fuzzy("or", "color.orders").unwrap();
        assert_eq!(matched, [6, 7]);
    }

    #[test]
    fn writes_file_sizes() {
        assert_eq!(file_size(0), "0 B");
        assert_eq!(file_size(999), "999 B");
        assert_eq!(file_size(1500), "1.5 KB");
        assert_eq!(file_size(16_384), "16.4 KB");
        assert_eq!(file_size(250_000_000), "250 MB");
    }

    #[test]
    fn shortens_folders() {
        assert_eq!(short_folder("/home/ada/data/shop.db"), "…/ada/data");
        assert_eq!(short_folder("/data/shop.db"), "/data");
        assert_eq!(short_folder("shop.db"), "shop.db");
    }
}
