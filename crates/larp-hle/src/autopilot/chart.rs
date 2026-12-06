//! What the autopilot has learnt of where a vehicle can go, kept between
//! runs (`LARP_AUTOPILOT_DIR`, else `<LARP_CACHE_DIR>/autopilot`):
//!
//! - the chart (`chart.txt`): a grid of [`CELL`]-metre cells, each passable
//!   (a vehicle was there: the title's own boats, a node of their routes, or
//!   the player's), blocked (the player's vehicle was held still facing it)
//!   or unknown; ways are planned over it ([`Chart::plan`]);
//! - recorded routes (`routes/*.route`, a waypoint `x y` a line): the way
//!   driven to a goal without being held still, saved when the goal is
//!   reached and followed the next time the goal is the same; one can be
//!   written by hand too.

use std::collections::{BinaryHeap, HashMap};
use std::path::PathBuf;

/// A cell's side, metres.
pub(super) const CELL: f32 = 10.0;

const PASSABLE: u8 = 1;
const BLOCKED: u8 = 2;

/// Costs per metre: passable water, water nothing is known of, and the
/// same beside a blocked cell.
const KNOWN: f32 = 1.0;
const UNKNOWN: f32 = 2.5;
const BESIDE_BLOCKED: f32 = 6.0;
/// How far past the start and goal a way may go round, metres.
const MARGIN: f32 = 600.0;

type At = (i32, i32);

fn cell(p: [f32; 2]) -> At {
    ((p[0] / CELL).floor() as i32, (p[1] / CELL).floor() as i32)
}

fn centre(c: At) -> [f32; 2] {
    [(c.0 as f32 + 0.5) * CELL, (c.1 as f32 + 0.5) * CELL]
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Where the chart and the routes are kept, if anywhere.
pub(super) fn dir() -> Option<PathBuf> {
    std::env::var_os("LARP_AUTOPILOT_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("LARP_CACHE_DIR").filter(|d| !d.is_empty()).map(|d| PathBuf::from(d).join("autopilot")))
}

#[derive(Default)]
pub(super) struct Chart {
    cells: HashMap<At, u8>,
    dirty: bool,
}

impl Chart {
    pub(super) fn load() -> Chart {
        let mut chart = Chart::default();
        let Some(text) = dir().and_then(|d| std::fs::read_to_string(d.join("chart.txt")).ok()) else {
            return chart;
        };
        for line in text.lines() {
            let mut f = line.split_whitespace();
            let (Some(x), Some(y), Some(s)) = (f.next(), f.next(), f.next()) else { continue };
            if let (Ok(x), Ok(y), Ok(s)) = (x.parse(), y.parse(), s.parse::<u8>()) {
                chart.cells.insert((x, y), s);
            }
        }
        chart
    }

    /// Writes the chart if it changed since it was last written.
    pub(super) fn save(&mut self) {
        if !self.dirty {
            return;
        }
        let Some(dir) = dir() else { return };
        let mut text = String::with_capacity(self.cells.len() * 16);
        for (&(x, y), &s) in &self.cells {
            text.push_str(&format!("{x} {y} {s}\n"));
        }
        if std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(dir.join("chart.txt"), text)).is_ok() {
            self.dirty = false;
        }
    }

    /// Cells known passable, and blocked.
    pub(super) fn counts(&self) -> (usize, usize) {
        let passable = self.cells.values().filter(|&&s| s == PASSABLE).count();
        (passable, self.cells.len() - passable)
    }

    /// A vehicle was at `p`: seen there, it outweighs a blocked mark (which
    /// is a guess at what held the player's).
    pub(super) fn passable(&mut self, p: [f32; 2]) {
        if self.cells.insert(cell(p), PASSABLE) != Some(PASSABLE) {
            self.dirty = true;
        }
    }

    /// Vehicles go from `a` to `b` (neighbours of a route of the title's).
    pub(super) fn passable_between(&mut self, a: [f32; 2], b: [f32; 2]) {
        let steps = (dist(a, b) / (CELL * 0.5)).ceil().max(1.0) as usize;
        if steps > 40 {
            return; // Not neighbours: nothing vouches for what is between.
        }
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            self.passable([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
        }
    }

    /// The player's vehicle was held still at `p` facing `fwd` (a unit
    /// vector): what is just ahead is blocked, unless a vehicle was seen
    /// there.
    pub(super) fn blocked_ahead(&mut self, p: [f32; 2], fwd: [f32; 2]) {
        let side = [-fwd[1], fwd[0]];
        for ahead in [8.0, 16.0] {
            for across in [-8.0, 0.0, 8.0] {
                let q = [p[0] + fwd[0] * ahead + side[0] * across, p[1] + fwd[1] * ahead + side[1] * across];
                if self.cells.get(&cell(q)) != Some(&PASSABLE) {
                    self.cells.insert(cell(q), BLOCKED);
                    self.dirty = true;
                }
            }
        }
    }

    /// Whether a vehicle was seen at `p`.
    pub(super) fn known(&self, p: [f32; 2]) -> bool {
        self.state(cell(p)) == PASSABLE
    }

    fn state(&self, c: At) -> u8 {
        self.cells.get(&c).copied().unwrap_or(0)
    }

    /// What a metre through `c` costs, `None` through a blocked cell.
    fn cost(&self, c: At) -> Option<f32> {
        match self.state(c) {
            BLOCKED => None,
            PASSABLE => Some(KNOWN),
            _ => {
                let beside = (-1..=1).any(|dx| (-1..=1).any(|dy| self.state((c.0 + dx, c.1 + dy)) == BLOCKED));
                Some(if beside { BESIDE_BLOCKED } else { UNKNOWN })
            }
        }
    }

    /// What the straight line from `a` to `b` costs, `None` through a
    /// blocked cell.
    fn line_cost(&self, a: [f32; 2], b: [f32; 2]) -> Option<f32> {
        let len = dist(a, b);
        let steps = (len / (CELL * 0.4)).ceil().max(1.0) as usize;
        let mut cost = 0.0;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            cost += self.cost(cell([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]))?;
        }
        Some(cost / (steps + 1) as f32 * len)
    }

    /// The cheapest way from `start` to `goal` over the grid (A*, eight
    /// neighbours, within [`MARGIN`] of the two), its corners cut where the
    /// straight line costs no more; `None` if blocked cells shut the goal
    /// off. `start`'s and `goal`'s own cells are entered whatever they are.
    pub(super) fn plan(&self, start: [f32; 2], goal: [f32; 2]) -> Option<Vec<[f32; 2]>> {
        let (s, g) = (cell(start), cell(goal));
        let margin = (MARGIN / CELL) as i32;
        let (lo, hi) = (
            (s.0.min(g.0) - margin, s.1.min(g.1) - margin),
            (s.0.max(g.0) + margin, s.1.max(g.1) + margin),
        );
        let (w, h) = ((hi.0 - lo.0 + 1) as usize, (hi.1 - lo.1 + 1) as usize);
        if w * h > 4_000_000 {
            return None;
        }
        let index = |c: At| (c.1 - lo.1) as usize * w + (c.0 - lo.0) as usize;
        let cost = |c: At| if c == s || c == g { Some(self.cost(c).unwrap_or(UNKNOWN)) } else { self.cost(c) };
        let mut best = vec![f32::MAX; w * h];
        let mut from = vec![u32::MAX; w * h];
        // (Ordered by the least total: the heap is a max-heap of the negated.)
        #[derive(PartialEq)]
        struct Open(f32, At);
        impl Eq for Open {}
        impl PartialOrd for Open {
            fn partial_cmp(&self, o: &Open) -> Option<std::cmp::Ordering> {
                Some(self.cmp(o))
            }
        }
        impl Ord for Open {
            fn cmp(&self, o: &Open) -> std::cmp::Ordering {
                o.0.total_cmp(&self.0)
            }
        }
        let ahead = |c: At| ((c.0 - g.0) as f32).hypot((c.1 - g.1) as f32) * CELL * KNOWN;
        let mut open = BinaryHeap::new();
        best[index(s)] = 0.0;
        open.push(Open(ahead(s), s));
        let mut reached = false;
        while let Some(Open(_, c)) = open.pop() {
            if c == g {
                reached = true;
                break;
            }
            let here = best[index(c)];
            let Some(mine) = cost(c) else { continue };
            for dx in -1..=1i32 {
                for dy in -1..=1i32 {
                    let n = (c.0 + dx, c.1 + dy);
                    if (dx, dy) == (0, 0) || n.0 < lo.0 || n.1 < lo.1 || n.0 > hi.0 || n.1 > hi.1 {
                        continue;
                    }
                    let Some(theirs) = cost(n) else { continue };
                    // No cutting a blocked cell's corner.
                    if dx != 0 && dy != 0 && (cost((c.0 + dx, c.1)).is_none() || cost((c.0, c.1 + dy)).is_none()) {
                        continue;
                    }
                    let step = if dx != 0 && dy != 0 { std::f32::consts::SQRT_2 } else { 1.0 } * CELL;
                    let there = here + step * (mine + theirs) * 0.5;
                    if there < best[index(n)] {
                        best[index(n)] = there;
                        from[index(n)] = index(c) as u32;
                        open.push(Open(there + ahead(n), n));
                    }
                }
            }
        }
        if !reached {
            return None;
        }
        let mut cells = vec![g];
        let mut at = index(g);
        while from[at] != u32::MAX {
            at = from[at] as usize;
            cells.push((lo.0 + (at % w) as i32, lo.1 + (at / w) as i32));
        }
        cells.reverse();
        let mut way: Vec<[f32; 2]> = cells.iter().map(|&c| centre(c)).collect();
        way[0] = start;
        if let Some(end) = way.last_mut() {
            *end = goal;
        }
        if way.len() < 2 {
            return Some(vec![start, goal]);
        }
        // Corners cut: from each kept point, the furthest later point the
        // straight line to which costs no more than the way's cells do.
        let leg: Vec<f32> = (0..way.len() - 1)
            .map(|i| dist(way[i], way[i + 1]) * (cost(cells[i]).unwrap_or(UNKNOWN) + cost(cells[i + 1]).unwrap_or(UNKNOWN)) * 0.5)
            .collect();
        let mut cut = vec![way[0]];
        let mut i = 0;
        while i < way.len() - 1 {
            let mut next = i + 1;
            let mut along = leg[i];
            let mut sum = along;
            for j in i + 2..way.len().min(i + 80) {
                sum += leg[j - 1];
                if self.line_cost(way[i], way[j]).is_some_and(|c| c <= sum * 1.02) {
                    next = j;
                    along = sum;
                }
            }
            let _ = along;
            cut.push(way[next]);
            i = next;
        }
        Some(cut)
    }
}

/// The recorded route to `goal` for a vehicle at `pos`, from the point of
/// it nearest `pos` on: one ending within 25 m of the goal and passing
/// within 250 m of `pos`; the shortest such.
pub(super) fn recorded(pos: [f32; 2], goal: [f32; 2]) -> Option<(String, Vec<[f32; 2]>)> {
    let routes = dir()?.join("routes");
    let mut best: Option<(f32, String, Vec<[f32; 2]>)> = None;
    for entry in std::fs::read_dir(routes).ok()?.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "route") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let points: Vec<[f32; 2]> = text
            .lines()
            .filter_map(|l| {
                let mut f = l.split('#').next()?.split_whitespace();
                Some([f.next()?.parse().ok()?, f.next()?.parse().ok()?])
            })
            .collect();
        let Some(&end) = points.last() else { continue };
        if points.len() < 2 || dist(end, goal) > 25.0 {
            continue;
        }
        let (nearest, d) = points
            .iter()
            .enumerate()
            .map(|(i, &p)| (i, dist(p, pos)))
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        if d > 250.0 {
            continue;
        }
        // From the point after the nearest when that one is behind (the
        // vehicle is past it, toward the next).
        let mut rest = points[nearest..].to_vec();
        if rest.len() >= 2 && dist(pos, rest[1]) < dist(rest[0], rest[1]) {
            rest.remove(0);
        }
        let mut way = vec![pos];
        way.extend(rest);
        let len: f32 = way.windows(2).map(|w| dist(w[0], w[1])).sum();
        if best.as_ref().is_none_or(|b| len < b.0) {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            best = Some((len, name, way));
        }
    }
    best.map(|(_, name, way)| (name, way))
}

/// Saves `track` as the recorded route to `goal`, unless one to that goal
/// is there already; the file's name, if saved.
pub(super) fn record(goal: [f32; 2], track: &[[f32; 2]]) -> Option<String> {
    if track.len() < 2 {
        return None;
    }
    let routes = dir()?.join("routes");
    std::fs::create_dir_all(&routes).ok()?;
    let name = format!("goal_{:.0}_{:.0}.route", goal[0], goal[1]);
    let path = routes.join(&name);
    if path.exists() {
        return None;
    }
    let mut text = String::from("# recorded by the autopilot: the way driven to this goal, x y a line\n");
    for p in track {
        text.push_str(&format!("{:.1} {:.1}\n", p[0], p[1]));
    }
    text.push_str(&format!("{:.1} {:.1}\n", goal[0], goal[1]));
    std::fs::write(path, text).ok()?;
    Some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_round_blocked_cells_and_prefers_known_water() {
        let mut chart = Chart::default();
        // A wall of blocked cells across the straight line, open at the top.
        for y in -20..10 {
            chart.cells.insert((10, y), BLOCKED);
        }
        let way = chart.plan([5.0, 5.0], [205.0, 5.0]).expect("a way round");
        assert_eq!(way.first(), Some(&[5.0, 5.0]));
        assert_eq!(way.last(), Some(&[205.0, 5.0]));
        // It passes above the wall's end (y = 100).
        assert!(way.iter().any(|p| p[1] > 95.0), "{way:?}");
        for w in way.windows(2) {
            assert!(chart.line_cost(w[0], w[1]).is_some(), "{w:?} crosses a blocked cell");
        }
        // Open water: the straight line.
        assert_eq!(Chart::default().plan([5.0, 5.0], [205.0, 5.0]), Some(vec![[5.0, 5.0], [205.0, 5.0]]));
    }

    #[test]
    fn a_seen_vehicle_outweighs_a_blocked_guess() {
        let mut chart = Chart::default();
        chart.passable([5.0, 13.0]);
        chart.blocked_ahead([5.0, 5.0], [0.0, 1.0]);
        assert_eq!(chart.state(cell([5.0, 13.0])), PASSABLE);
        assert_eq!(chart.state(cell([5.0, 21.0])), BLOCKED);
        assert_eq!(chart.counts(), (1, 5));
    }
}
