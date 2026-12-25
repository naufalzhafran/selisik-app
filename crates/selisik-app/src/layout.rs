//! Places the tables of a diagram: tables on the left refer to tables on
//! their right, with few crossings.

use std::collections::{BTreeMap, HashSet};

const COLUMN_GAP: f32 = 110.;
const ROW_GAP: f32 = 60.;
/// Between a line that passes a column, and what is next to it.
const LINE_GAP: f32 = 16.;
/// Between groups that are not connected.
const GROUP_GAP: f32 = 80.;
const SWEEPS: usize = 16;

pub(crate) type Size = (f32, f32);

/// The top left corners of boxes, given how they are linked. Boxes that are
/// not connected with each other are placed in rows, about as wide as high.
pub(crate) fn arrange(sizes: &[Size], links: &[(usize, usize)]) -> Vec<(f32, f32)> {
    let groups = groups(sizes.len(), links);
    let mut placed = Vec::new();
    for group in groups {
        let index: BTreeMap<_, _> = group
            .iter()
            .enumerate()
            .map(|(at, node)| (*node, at))
            .collect();
        let own = links.iter().filter_map(|(from, to)| {
            let (from, to) = (*index.get(from)?, *index.get(to)?);
            (from != to).then_some((from, to))
        });
        let own: Vec<_> = own.collect::<HashSet<_>>().into_iter().collect();
        let boxes: Vec<_> = group.iter().map(|node| sizes[*node]).collect();
        let places = connected(&boxes, own);
        let ends = places.iter().zip(&boxes);
        let (width, height) = ends.fold((0_f32, 0_f32), |(width, height), (at, size)| {
            (width.max(at.0 + size.0), height.max(at.1 + size.1))
        });
        placed.push((group, places, width, height));
    }
    // The biggest groups first. The order stays for groups of the same size.
    placed.sort_by_key(|(group, ..)| std::cmp::Reverse(group.len()));
    let area = placed
        .iter()
        .map(|(_, _, w, h)| (w + GROUP_GAP) * (h + GROUP_GAP));
    let widest = placed
        .iter()
        .map(|(_, _, width, _)| *width)
        .fold(0., f32::max);
    let limit = (area.sum::<f32>() * 1.6).sqrt().max(widest);
    let mut result = vec![(0., 0.); sizes.len()];
    let (mut x, mut y, mut tallest) = (0., 0., 0_f32);
    for (group, places, width, height) in placed {
        if x > 0. && x + width > limit {
            (x, y, tallest) = (0., y + tallest + GROUP_GAP, 0.);
        }
        for (node, at) in group.iter().zip(places) {
            result[*node] = (x + at.0, y + at.1);
        }
        x += width + GROUP_GAP;
        tallest = tallest.max(height);
    }
    result
}

/// The boxes that are connected, in groups.
fn groups(count: usize, links: &[(usize, usize)]) -> Vec<Vec<usize>> {
    let mut near = vec![Vec::new(); count];
    for (from, to) in links {
        near[*from].push(*to);
        near[*to].push(*from);
    }
    let mut seen = vec![false; count];
    let mut groups = Vec::new();
    for start in 0..count {
        if seen[start] {
            continue;
        }
        seen[start] = true;
        let mut group = vec![start];
        let mut at = 0;
        while at < group.len() {
            for other in &near[group[at]] {
                if !seen[*other] {
                    seen[*other] = true;
                    group.push(*other);
                }
            }
            at += 1;
        }
        group.sort_unstable();
        groups.push(group);
    }
    groups
}

/// Turns around the links that close a circle.
fn without_circles(count: usize, links: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    let mut out = vec![Vec::new(); count];
    for (from, to) in &links {
        out[*from].push(*to);
    }
    for next in &mut out {
        next.sort_unstable();
    }
    #[derive(Clone, Copy, PartialEq)]
    enum State {
        New,
        Open,
        Done,
    }
    let mut state = vec![State::New; count];
    let mut result = HashSet::new();
    for start in 0..count {
        if state[start] != State::New {
            continue;
        }
        state[start] = State::Open;
        let mut path = vec![(start, 0)];
        while let Some((node, at)) = path.last_mut() {
            let node = *node;
            let Some(next) = out[node].get(*at).copied() else {
                state[node] = State::Done;
                path.pop();
                continue;
            };
            *at += 1;
            match state[next] {
                State::Open => {
                    result.insert((next, node));
                }
                other => {
                    result.insert((node, next));
                    if other == State::New {
                        state[next] = State::Open;
                        path.push((next, 0));
                    }
                }
            }
        }
    }
    let mut result: Vec<_> = result.into_iter().collect();
    result.sort_unstable();
    result
}

/// The column of each box. Each link goes to the right.
fn ranks(count: usize, links: &[(usize, usize)]) -> Vec<usize> {
    let (mut out, mut waiting) = (vec![Vec::new(); count], vec![0_usize; count]);
    let mut inside = vec![0_usize; count];
    for (from, to) in links {
        out[*from].push(*to);
        waiting[*to] += 1;
        inside[*to] += 1;
    }
    let mut order: Vec<_> = (0..count).filter(|node| waiting[*node] == 0).collect();
    let mut rank = vec![0; count];
    let mut at = 0;
    while at < order.len() {
        let node = order[at];
        for next in &out[node] {
            rank[*next] = rank[*next].max(rank[node] + 1);
            waiting[*next] -= 1;
            if waiting[*next] == 0 {
                order.push(*next);
            }
        }
        at += 1;
    }
    // Closer to what they refer to, if that makes more links short than long.
    for node in order.into_iter().rev() {
        let nearest = out[node].iter().map(|next| rank[*next] - 1).min();
        if let Some(nearest) = nearest.filter(|_| out[node].len() > inside[node]) {
            rank[node] = nearest;
        }
    }
    let first = rank.iter().min().copied().unwrap_or(0);
    rank.iter().map(|rank| rank - first).collect()
}

/// How often the lines between two columns cross.
fn crossings(column: &[usize], next: &[Vec<usize>], place: &[usize], size: usize) -> usize {
    // Counts the ends that are above, in a tree of sums.
    let mut sums = vec![0_usize; size + 1];
    let (mut count, mut seen) = (0, 0);
    for node in column {
        let ends = next[*node].iter().map(|other| place[*other]);
        for end in ends.clone() {
            let (mut above, mut at) = (0, end + 1);
            while at > 0 {
                above += sums[at];
                at -= at.isolate_lowest_one();
            }
            count += seen - above;
        }
        for end in ends {
            seen += 1;
            let mut at = end + 1;
            while at <= size {
                sums[at] += 1;
                at += at.isolate_lowest_one();
            }
        }
    }
    count
}

/// Places boxes that are all connected.
fn connected(sizes: &[Size], links: Vec<(usize, usize)>) -> Vec<(f32, f32)> {
    let links = without_circles(sizes.len(), links);
    let mut rank = ranks(sizes.len(), &links);
    let mut heights: Vec<_> = sizes.iter().map(|size| size.1).collect();
    // A line over more than one column gets a place in each.
    let mut steps = Vec::new();
    for (from, to) in links {
        let mut before = from;
        for column in rank[from] + 1..rank[to] {
            rank.push(column);
            heights.push(0.);
            steps.push((before, rank.len() - 1));
            before = rank.len() - 1;
        }
        steps.push((before, to));
    }
    let count = rank.len();
    let (mut next, mut previous) = (vec![Vec::new(); count], vec![Vec::new(); count]);
    for (from, to) in steps {
        next[from].push(to);
        previous[to].push(from);
    }
    let mut columns = vec![Vec::new(); rank.iter().max().map_or(0, |last| last + 1)];
    for (node, column) in rank.iter().enumerate() {
        columns[*column].push(node);
    }
    order(&mut columns, &next, &previous);

    let is_line = |node: usize| node >= sizes.len();
    let gap = |above: usize, below: usize| match is_line(above) || is_line(below) {
        true => LINE_GAP,
        false => ROW_GAP,
    };
    let mut y = vec![0.; count];
    for column in &columns {
        let mut at = 0.;
        for (index, node) in column.iter().enumerate() {
            if index > 0 {
                at += gap(column[index - 1], *node);
            }
            y[*node] = at;
            at += heights[*node];
        }
    }
    let middle = |y: &[f32], node: usize| y[node] + heights[node] / 2.;
    for sweep in 0..SWEEPS {
        let right = sweep % 2 == 0;
        let near = if right { &previous } else { &next };
        let many = columns.len();
        for step in 1..many {
            let column = &columns[if right { step } else { many - 1 - step }];
            // Where each wants to be, and what is above it at least.
            let mut wanted = Vec::with_capacity(column.len());
            let mut above = 0.;
            for (index, node) in column.iter().enumerate() {
                if index > 0 {
                    let before = column[index - 1];
                    above += heights[before] + gap(before, *node);
                }
                let ends = &near[*node];
                let sum: f32 = ends.iter().map(|other| middle(&y, *other)).sum();
                let want = match ends.len() {
                    0 => y[*node],
                    count => sum / count as f32 - heights[*node] / 2.,
                };
                // Those without links give way.
                let weight = if ends.is_empty() { 0.1 } else { 1. };
                wanted.push((want - above, weight, above));
            }
            for (node, place) in column.iter().zip(in_order(&wanted)) {
                y[*node] = place;
            }
        }
    }

    let mut x = Vec::with_capacity(columns.len());
    let mut at = 0.;
    for column in &columns {
        x.push(at);
        let boxes = column.iter().filter(|node| !is_line(**node));
        at += boxes.map(|node| sizes[*node].0).fold(0., f32::max) + COLUMN_GAP;
    }
    let top = y[..sizes.len()]
        .iter()
        .copied()
        .fold(f32::INFINITY, f32::min);
    (0..sizes.len())
        .map(|node| (x[rank[node]], y[node] - top))
        .collect()
}

/// Sorts the columns so that few lines cross.
fn order(columns: &mut Vec<Vec<usize>>, next: &[Vec<usize>], previous: &[Vec<usize>]) {
    let mut place = vec![0; next.len()];
    let number = |columns: &[Vec<usize>], place: &mut [usize]| {
        for column in columns {
            for (index, node) in column.iter().enumerate() {
                place[*node] = index;
            }
        }
    };
    let count = |columns: &[Vec<usize>], place: &[usize]| -> usize {
        let pairs = columns.windows(2);
        pairs
            .map(|pair| crossings(&pair[0], next, place, pair[1].len()))
            .sum()
    };
    number(columns, &mut place);
    let mut best = (count(columns, &place), columns.clone());
    for sweep in 0..SWEEPS {
        if best.0 == 0 {
            break;
        }
        let right = sweep % 2 == 0;
        let near = if right { previous } else { next };
        let many = columns.len();
        for step in 1..many {
            let column = &mut columns[if right { step } else { many - 1 - step }];
            let mut keyed: Vec<_> = column
                .iter()
                .map(|node| {
                    let ends = &near[*node];
                    let sum: usize = ends.iter().map(|other| place[*other]).sum();
                    match ends.len() {
                        0 => (place[*node] as f32, *node),
                        count => (sum as f32 / count as f32, *node),
                    }
                })
                .collect();
            keyed.sort_by(|one, other| one.0.total_cmp(&other.0));
            *column = keyed.into_iter().map(|(_, node)| node).collect();
            for (index, node) in column.iter().enumerate() {
                place[*node] = index;
            }
        }
        let crossed = count(columns, &place);
        if crossed < best.0 {
            best = (crossed, columns.clone());
        }
    }
    *columns = best.1;
}

/// The places closest to the wanted ones where nothing overlaps. Each item is
/// the wanted place without what is above, its weight, and what is above.
fn in_order(wanted: &[(f32, f32, f32)]) -> Vec<f32> {
    // Neighbors that would overlap move together, to their mean.
    let mut blocks: Vec<(f32, f32, usize)> = Vec::new();
    for (want, weight, _) in wanted {
        let mut block = (want * weight, *weight, 1);
        while let Some(last) = blocks.last()
            && last.0 / last.1 > block.0 / block.1
        {
            block = (last.0 + block.0, last.1 + block.1, last.2 + block.2);
            blocks.pop();
        }
        blocks.push(block);
    }
    let means = blocks.iter();
    let means = means.flat_map(|(sum, weight, count)| std::iter::repeat_n(sum / weight, *count));
    means
        .zip(wanted)
        .map(|(mean, (.., above))| mean + above)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overlaps(places: &[(f32, f32)], sizes: &[Size]) -> bool {
        let boxes: Vec<_> = places.iter().zip(sizes).collect();
        boxes.iter().enumerate().any(|(index, (a, size))| {
            boxes[index + 1..].iter().any(|(b, other)| {
                a.0 < b.0 + other.0
                    && b.0 < a.0 + size.0
                    && a.1 < b.1 + other.1
                    && b.1 < a.1 + size.1
            })
        })
    }

    #[test]
    fn puts_referenced_tables_on_the_right() {
        let sizes = [(100., 50.); 4];
        // 0 → 1 → 2, 0 → 2, and 3 alone.
        let places = arrange(&sizes, &[(0, 1), (1, 2), (0, 2), (2, 2)]);
        assert!(places[0].0 < places[1].0 && places[1].0 < places[2].0);
        assert!(!overlaps(&places, &sizes));
        assert!(places.iter().all(|place| place.0 >= 0. && place.1 >= 0.));
        assert!(arrange(&[], &[]).is_empty());
    }

    #[test]
    fn avoids_crossings() {
        let sizes = [(100., 50.); 4];
        let places = arrange(&sizes, &[(0, 3), (1, 2)]);
        assert!(!overlaps(&places, &sizes));
        // One group, where 0 and 1 have to swap.
        let sizes = [(100., 50.); 5];
        let places = arrange(&sizes, &[(0, 3), (1, 2), (2, 4), (3, 4), (0, 4)]);
        assert_eq!(places[0].1 < places[1].1, places[3].1 < places[2].1);
    }

    #[test]
    fn handles_big_and_circular_databases() {
        let sizes: Vec<_> = (0..400)
            .map(|n| (150. + (n % 7) as f32 * 10., 40. + (n % 9) as f32 * 38.))
            .collect();
        let links: Vec<_> = (0..700)
            .map(|n: usize| ((n * 7919) % 400, (n * n + 13) % 400))
            .collect();
        let start = std::time::Instant::now();
        let places = arrange(&sizes, &links);
        assert!(!overlaps(&places, &sizes));
        assert!(places.iter().all(|(x, y)| x.is_finite() && y.is_finite()));
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
        assert_eq!(arrange(&sizes, &links), places, "always the same");
    }
}
