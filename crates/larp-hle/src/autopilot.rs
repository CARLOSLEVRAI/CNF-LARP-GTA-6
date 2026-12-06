//! Autopilot: drives the player's vehicle along the title's own route to
//! its objective, at the input poll's rate (`F6` toggles it;
//! `LARP_AUTOPILOT=1` starts it on).
//!
//! The route is the title's route follower (retail build): an object whose
//! first word is title+[`VTABLE_RVA`], made by two inlined copies of its
//! constructor that `apps/larp`'s hooks detour to hand each new one to
//! [`route_made`]. Seen in Gone Fishing (boat, objective 660 m off):
//!
//! - `+0x10`: the route's nodes, [`STRIDE`] bytes apart, each starting with
//!   its world position (x east, y north, z up; three floats);
//! - `+0x15F0`: how many nodes (u32);
//! - `+0x1650`: the vehicle following it, its position; `+0x1660` its
//!   forward vector.
//!
//! The camera's position (viewport 0's camera matrix, title+[`CAMERA`])
//! picks the follower that is the player's: the nearest.
//!
//! Steering is pure pursuit: the nearest point of the route, a point a
//! speed-scaled distance further along it, and the left stick turned by the
//! angle to it. Throttle eases off in sharp turns and near the end; when
//! the vehicle is held still under throttle it backs off and turns away.
//! The host's own keys or pad still win while held (`with_keys`).

mod chart;

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// The route follower's type (its vtable) in the retail image.
const VTABLE_RVA: usize = 0x063C_D390;
const NODES: usize = 0x10;
const STRIDE: usize = 0xA0;
const COUNT: usize = 0x15F0;
const VEHICLE_POS: usize = 0x1650;
const VEHICLE_FWD: usize = 0x1660;
/// Viewport 0's camera matrix translation (`+0xF0` of its record).
const CAMERA: usize = 0x0A94_BBB0 + 0xF0;
/// Viewport 0's camera matrix, its third row (the camera looks along its
/// negative).
const CAMERA_BACK: usize = 0x0A94_BBB0 + 0xE0;
/// The GPS's destination (x, y, z), set by the map's "set destination" on
/// an objective or a point; the title draws its route line to it.
const DESTINATION: usize = 0x076C_FCE0;
/// The mission's current objective, its position (the compass's and the
/// minimap's pink marker), with no destination set: read in Gone Fishing's
/// plane chase, where it was the first package's drop point.
const OBJECTIVE: usize = 0x0AA4_E910;
/// How far ahead of the camera that follows it the vehicle is: 7.5 m for
/// the boat of Gone Fishing (its follower's position beside the camera's).
const AHEAD: f32 = 7.5;
/// Most nodes believed in one route.
const MOST_NODES: u32 = 256;
/// Most followers remembered.
const KEPT: usize = 2048;

static BASE: AtomicUsize = AtomicUsize::new(0);
static ON: AtomicBool = AtomicBool::new(false);
static FOLLOWERS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// The image is mapped at `base` and is the retail build: followers can be
/// read.
pub fn arm(base: usize) {
    BASE.store(base, Relaxed);
    if std::env::var("LARP_AUTOPILOT").is_ok_and(|v| v.trim() == "1") {
        ON.store(true, Relaxed);
        tracing::info!("autopilot: on from the start (LARP_AUTOPILOT=1); F6 toggles it");
    } else {
        tracing::info!("autopilot: ready, F6 turns it on");
    }
}

/// Whether the autopilot can run at all (the build is known).
pub fn armed() -> bool {
    BASE.load(Relaxed) != 0
}

/// The title made a route follower at `this`.
pub fn route_made(this: usize) {
    let mut f = FOLLOWERS.lock().unwrap_or_else(|e| e.into_inner());
    if f.contains(&this) {
        return;
    }
    if f.len() >= KEPT {
        f.remove(0);
    }
    f.push(this);
}

/// Turns the autopilot on or off; returns the new state.
pub fn toggle() -> bool {
    let on = !ON.fetch_xor(true, Relaxed);
    let mut p = PILOT.lock().unwrap_or_else(|e| e.into_inner());
    *p = Pilot::new();
    tracing::info!("autopilot: {}", if on { "on" } else { "off" });
    on
}

pub fn on() -> bool {
    ON.load(Relaxed)
}

/// Reads a `T` at `at` in this process, `None` where nothing readable is.
fn read<T: Copy>(at: usize) -> Option<T> {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut out = std::mem::MaybeUninit::<T>::uninit();
    let mut got = 0usize;
    // SAFETY: the out buffer is `size_of::<T>()` bytes; the system checks
    // the source's pages and fails instead of faulting.
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            at as *const _,
            out.as_mut_ptr().cast(),
            size_of::<T>(),
            &mut got,
        )
    };
    // SAFETY: all of it was written when the read succeeded in full.
    (ok != 0 && got == size_of::<T>()).then(|| unsafe { out.assume_init() })
}

fn finite(v: [f32; 3]) -> bool {
    v.iter().all(|x| x.is_finite() && x.abs() < 1.0e6)
}

/// The player's route: the vehicle's position and forward (x, y), and the
/// route's nodes.
struct Route {
    /// The follower's address; 1 for the straight line to the GPS's
    /// destination ([`direct`]).
    at: usize,
    /// The position is the camera's, behind the vehicle, and the forward
    /// the camera's: the vehicle's motion is the better heading.
    from_camera: bool,
    pos: [f32; 2],
    fwd: [f32; 2],
    nodes: Vec<[f32; 2]>,
}

fn route() -> Option<Route> {
    let base = BASE.load(Relaxed);
    if base == 0 {
        return None;
    }
    let camera: [f32; 3] = read(base + CAMERA).filter(|&c| finite(c))?;
    let vtable = (base + VTABLE_RVA) as u64;
    // Other boats have followers too, and pass close: one is the player's
    // only right at the camera's vehicle, and, where the GPS has a
    // destination, only if it ends there.
    let destination = destination(base);
    // Where the camera's vehicle is: [`AHEAD`] metres ahead of the camera
    // that follows it. (Measured from the camera itself, the player's own
    // follower was 11.7 m off and lost to the 12 m limit on the way to
    // Gone Fishing's dock.)
    let vehicle = read::<[f32; 3]>(base + CAMERA_BACK)
        .filter(|&b| finite(b) && b[0].hypot(b[1]) > 0.1)
        .map_or([camera[0], camera[1]], |b| {
            let len = b[0].hypot(b[1]);
            [camera[0] - b[0] / len * AHEAD, camera[1] - b[1] / len * AHEAD]
        });
    let mut best: Option<(f32, usize, [f32; 3])> = None;
    {
        let mut f = FOLLOWERS.lock().unwrap_or_else(|e| e.into_inner());
        f.retain(|&o| read::<u64>(o) == Some(vtable));
        for &o in f.iter() {
            let Some(n) = read::<u32>(o + COUNT) else { continue };
            if !(2..=MOST_NODES).contains(&n) {
                continue;
            }
            let Some(p) = read::<[f32; 3]>(o + VEHICLE_POS).filter(|&p| finite(p)) else { continue };
            let d = (p[0] - vehicle[0]).hypot(p[1] - vehicle[1]);
            if let Some(to) = destination {
                let Some(end) = read::<[f32; 3]>(o + NODES + (n as usize - 1) * STRIDE).filter(|&e| finite(e)) else {
                    continue;
                };
                if (end[0] - to[0]).hypot(end[1] - to[1]) > 200.0 {
                    continue;
                }
            }
            // (The camera follows some 7.5 m behind its vehicle: within 12 m
            // of the camera and, with a destination known, never another
            // boat's that happens to pass and to be bound the same way.)
            if d < 8.0 && best.is_none_or(|(b, ..)| d < b) {
                best = Some((d, o, p));
            }
        }
    }
    let Some((_, at, pos)) = best else {
        return direct(base, camera, destination?);
    };
    let fwd: [f32; 3] = read(at + VEHICLE_FWD).filter(|&f| finite(f))?;
    let n = read::<u32>(at + COUNT)? as usize;
    let mut nodes = Vec::with_capacity(n);
    for i in 0..n {
        let p: [f32; 3] = read(at + NODES + i * STRIDE).filter(|&p| finite(p))?;
        nodes.push([p[0], p[1]]);
    }
    let len = fwd[0].hypot(fwd[1]);
    if len < 0.1 {
        return None;
    }
    Some(Route { at, from_camera: false, pos: [pos[0], pos[1]], fwd: [fwd[0] / len, fwd[1] / len], nodes })
}

/// Where to: the GPS's destination where one is set, else the mission's
/// objective.
fn destination(base: usize) -> Option<[f32; 2]> {
    [DESTINATION, OBJECTIVE].into_iter().find_map(|at| {
        let to: [f32; 3] = read(base + at).filter(|&d| finite(d))?;
        (to[0] != 0.0 || to[1] != 0.0).then_some([to[0], to[1]])
    })
}

/// No follower is the player's: the straight line from the camera to the
/// GPS's destination, where one is set.
fn direct(base: usize, camera: [f32; 3], to: [f32; 2]) -> Option<Route> {
    let back: [f32; 3] = read(base + CAMERA_BACK).filter(|&b| finite(b))?;
    let len = back[0].hypot(back[1]);
    if len < 0.1 {
        return None;
    }
    let pos = [camera[0] - back[0] / len * AHEAD, camera[1] - back[1] / len * AHEAD];
    Some(Route {
        at: 1,
        from_camera: true,
        pos,
        fwd: [-back[0] / len, -back[1] / len],
        nodes: vec![pos, [to[0], to[1]]],
    })
}

/// Every follower's route: the lanes the title's own boats keep to, water
/// that can be sailed.
fn lanes() -> Vec<Vec<[f32; 2]>> {
    let base = BASE.load(Relaxed);
    let vtable = (base + VTABLE_RVA) as u64;
    let followers = FOLLOWERS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut lanes = Vec::new();
    for o in followers {
        if read::<u64>(o) != Some(vtable) {
            continue;
        }
        let Some(n) = read::<u32>(o + COUNT).filter(|n| (2..=MOST_NODES).contains(n)) else { continue };
        let nodes: Option<Vec<[f32; 2]>> = (0..n as usize)
            .map(|i| read::<[f32; 3]>(o + NODES + i * STRIDE).filter(|&p| finite(p)).map(|p| [p[0], p[1]]))
            .collect();
        if let Some(nodes) = nodes {
            lanes.push(nodes);
        }
    }
    lanes
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

static CHART: Mutex<Option<chart::Chart>> = Mutex::new(None);

fn with_chart<R>(f: impl FnOnce(&mut chart::Chart) -> R) -> R {
    let mut c = CHART.lock().unwrap_or_else(|e| e.into_inner());
    f(c.get_or_insert_with(|| {
        let chart = chart::Chart::load();
        let (passable, blocked) = chart.counts();
        tracing::info!(passable, blocked, dir = ?chart::dir(), "autopilot: chart read");
        chart
    }))
}

/// Once a second, whether the autopilot is on or not: where the title's
/// own vehicles are, and the nodes of their routes, are passable on the
/// chart; the chart is written once a minute.
pub fn observe() {
    static LAST: Mutex<Option<(Instant, u32)>> = Mutex::new(None);
    let base = BASE.load(Relaxed);
    if base == 0 {
        return;
    }
    let now = Instant::now();
    let tick = {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|(t, _)| now - t < Duration::from_secs(1)) {
            return;
        }
        let n = last.map_or(0, |(_, n)| n + 1);
        *last = Some((now, n));
        n
    };
    let vtable = (base + VTABLE_RVA) as u64;
    let followers = FOLLOWERS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let seen: Vec<[f32; 2]> = followers
        .iter()
        .filter(|&&o| read::<u64>(o) == Some(vtable))
        .filter_map(|&o| read::<[f32; 3]>(o + VEHICLE_POS).filter(|&p| finite(p) && (p[0] != 0.0 || p[1] != 0.0)))
        .map(|p| [p[0], p[1]])
        .collect();
    let lanes = if tick % 5 == 0 { lanes() } else { Vec::new() };
    with_chart(|chart| {
        for p in seen {
            chart.passable(p);
        }
        for lane in &lanes {
            for w in lane.windows(2) {
                chart.passable_between(w[0], w[1]);
            }
        }
        if tick % 60 == 59 {
            chart.save();
        }
    });
}

/// What the pad is given: the left stick's x, the right and left triggers.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Command {
    pub steer: f32,
    pub throttle: f32,
    pub brake: f32,
}

#[derive(Default)]
struct Recovery {
    anchor: Option<[f32; 2]>,
    attempts: u8,
}

impl Recovery {
    fn observe(&mut self, pos: [f32; 2], from_camera: bool) {
        let threshold = if from_camera { 2.0 * AHEAD + 3.0 } else { 3.0 };
        if self.anchor.is_some_and(|anchor| dist(anchor, pos) >= threshold) {
            *self = Self::default();
        }
    }

    fn can_reverse(&mut self, pos: [f32; 2], from_camera: bool) -> bool {
        self.observe(pos, from_camera);
        self.anchor.get_or_insert(pos);
        if self.attempts >= 3 {
            return false;
        }
        self.attempts += 1;
        true
    }
}

struct Pilot {
    recovery: Recovery,
    last: Option<(Instant, [f32; 2])>,
    /// Where the position was a few metres ago: the heading by motion.
    trail: Option<[f32; 2]>,
    moving: Option<[f32; 2]>,
    steer: f32,
    dt: f32,
    goal: [f32; 2],
    /// The way planned to `goal` along the lanes ([`plan`]), and whether
    /// it is to be planned again (the vehicle was held still).
    way: Vec<[f32; 2]>,
    replan: bool,
    /// Where the vehicle went since the goal was set, a point per 8 m, and
    /// whether it was never held still on the way: such a way is saved as
    /// the recorded route to the goal ([`chart::record`]).
    track: Vec<[f32; 2]>,
    clean: bool,
    /// When the vehicle stopped at the goal, and whether, the goal still
    /// being there seconds later (a thing to pick up, not reached by
    /// stopping near it), the vehicle now passes slowly through it and
    /// [`PAST`] metres on, turning back until the goal changes.
    stopped: Option<Instant>,
    through: bool,
    has_moved: bool,
    planned: Option<Instant>,
    recorded: bool,
    /// The recorded route to this goal held the vehicle still once: the
    /// chart's way is planned instead until the goal changes.
    skip_recorded: bool,
    speed: f32,
    stuck_since: Option<Instant>,
    reversing_until: Option<Instant>,
    reverse_steer: f32,
    command: Option<Command>,
    worked: Option<Instant>,
    said: Option<Instant>,
    route: usize,
    arrived: bool,
    told_none: bool,
}

impl Pilot {
    const fn new() -> Pilot {
        Pilot {
            recovery: Recovery { anchor: None, attempts: 0 },
            last: None,
            trail: None,
            moving: None,
            steer: 0.0,
            dt: 0.0,
            goal: [0.0; 2],
            way: Vec::new(),
            replan: false,
            track: Vec::new(),
            clean: true,
            stopped: None,
            through: false,
            has_moved: false,
            planned: None,
            recorded: false,
            skip_recorded: false,
            speed: 0.0,
            stuck_since: None,
            reversing_until: None,
            reverse_steer: 0.0,
            command: None,
            worked: None,
            said: None,
            route: 0,
            arrived: false,
            told_none: false,
        }
    }
}

static PILOT: Mutex<Pilot> = Mutex::new(Pilot::new());

/// How far past a goal the vehicle goes when it passes through it.
const PAST: f32 = 25.0;

/// How often the command is worked out (the poll runs faster).
const EVERY: Duration = Duration::from_millis(16);

/// The pad command now, `None` while the autopilot is off or has no route
/// (the pad is then the host's).
pub fn command() -> Option<Command> {
    if !on() {
        return None;
    }
    let now = Instant::now();
    let mut p = PILOT.lock().unwrap_or_else(|e| e.into_inner());
    if p.worked.is_some_and(|w| now - w < EVERY) {
        return p.command;
    }
    p.worked = Some(now);
    let c = work(&mut p, now);
    p.command = c;
    c
}

/// Angle in degrees from `a` to `b` (both directions), positive clockwise
/// seen from above (toward east from north).
fn turn(a: [f32; 2], b: [f32; 2]) -> f32 {
    let bearing = |v: [f32; 2]| v[0].atan2(v[1]).to_degrees();
    let mut d = bearing(b) - bearing(a);
    while d > 180.0 {
        d -= 360.0;
    }
    while d < -180.0 {
        d += 360.0;
    }
    d
}

/// The point `s` metres along the polyline, clamped to its ends.
fn point_at(nodes: &[[f32; 2]], s: f32) -> [f32; 2] {
    let mut walked = 0.0;
    for seg in nodes.windows(2) {
        let l = dist(seg[0], seg[1]);
        if l > 0.0 && walked + l >= s {
            let t = ((s - walked) / l).clamp(0.0, 1.0);
            return [seg[0][0] + (seg[1][0] - seg[0][0]) * t, seg[0][1] + (seg[1][1] - seg[0][1]) * t];
        }
        walked += l;
    }
    nodes.last().copied().unwrap_or_default()
}

/// Approach a bend at a speed the boat can turn at. A recorded route can
/// have a hairpin around a mangrove even when the current segment is straight.
///
/// The turn is measured over `SPAN` metres either side of each sample, not
/// between neighbouring nodes: recorded routes have a node every few metres,
/// so a right angle there is five turns of 20 degrees, none of which alone
/// looks like a bend (one run met such a turn at 22 m/s and beached).
fn bend_speed(nodes: &[[f32; 2]], along: f32) -> f32 {
    const SPAN: f32 = 12.0;
    const STEP: f32 = 3.0;
    let total: f32 = nodes.windows(2).map(|s| dist(s[0], s[1])).sum();
    let mut limit = f32::INFINITY;
    let mut s = (along - 4.0).max(0.0);
    while s <= (along + 150.0).min(total) {
        let (p, q, r) = (point_at(nodes, s - SPAN), point_at(nodes, s), point_at(nodes, s + SPAN));
        let (incoming, outgoing) = (dist(p, q), dist(q, r));
        if incoming >= 1.0 && outgoing >= 1.0 {
            let angle = turn([q[0] - p[0], q[1] - p[1]], [r[0] - q[0], r[1] - q[1]]).abs();
            if angle >= 20.0 {
                let radius = incoming.min(outgoing) / (2.0 * (angle.to_radians() * 0.5).sin());
                let corner_speed_sq = (2.5 * radius).clamp(16.0, 144.0);
                let approach = (corner_speed_sq + 5.0 * (s - along - 8.0).max(0.0)).sqrt();
                limit = limit.min(approach);
            }
        }
        s += STEP;
    }
    limit
}

fn work(p: &mut Pilot, now: Instant) -> Option<Command> {
    let Some(mut r) = route() else {
        if !p.told_none {
            if p.has_moved && p.arrived {
                ON.store(false, Relaxed);
                tracing::info!("autopilot: route cleared after arrival; controls released");
            } else {
                tracing::info!("autopilot: no route to follow (no objective route near the camera); the pad is the host's");
            }
            // Keep the input-poll throttle and the displacement history if the
            // route disappears for one poll while its follower is replaced.
            let recovery = std::mem::take(&mut p.recovery);
            *p = Pilot { told_none: true, worked: Some(now), recovery, ..Pilot::new() };
        }
        return None;
    };
    p.told_none = false;
    p.recovery.observe(r.pos, r.from_camera);
    let goal = r.nodes.last().copied().unwrap_or_default();
    let moved = r.from_camera && dist(goal, p.goal) > 8.0;
    if r.from_camera {
        // Not the straight line: the recorded route to this goal if
        // there is one, else the cheapest way over the chart; planned once
        // per goal, again when held still, and a chart's way again every
        // few seconds (the chart grows as the title's vehicles are seen).
        let stale = !p.recorded && p.planned.is_none_or(|t| now - t > Duration::from_secs(5));
        if moved || p.replan || stale || p.way.len() < 2 || r.at != p.route {
            p.replan = false;
            p.planned = Some(now);
            let first = moved || p.way.len() < 2 || r.at != p.route;
            if !p.skip_recorded
                && let Some((name, way)) = chart::recorded(r.pos, goal)
            {
                if first || !p.recorded {
                    tracing::info!(route = %name, nodes = way.len(), "autopilot: a recorded route to the goal");
                }
                p.recorded = true;
                p.way = way;
            } else {
                p.recorded = false;
                let (way, passable, blocked) = with_chart(|chart| {
                    let (passable, blocked) = chart.counts();
                    (chart.plan(r.pos, goal), passable, blocked)
                });
                let shut = way.is_none();
                p.way = way.unwrap_or_else(|| vec![r.pos, goal]);
                if first || shut {
                    tracing::info!(passable, blocked, shut, nodes = p.way.len(), way = ?p.way, "autopilot: a way planned over the chart");
                }
            }
        }
        if let Some(end) = p.way.last_mut() {
            *end = goal;
        }
        r.nodes = p.way.clone();
        if p.through && r.nodes.len() >= 2 {
            // On through the goal, the way it is come to.
            let before = r.nodes[r.nodes.len() - 2];
            let d = dist(before, goal).max(0.1);
            r.nodes.push([goal[0] + (goal[0] - before[0]) / d * PAST, goal[1] + (goal[1] - before[1]) / d * PAST]);
        }
    }
    if r.at != p.route || moved {
        p.route = r.at;
        p.goal = goal;
        p.arrived = false;
        p.track = vec![r.pos];
        p.clean = true;
        p.stopped = None;
        p.through = false;
        p.skip_recorded = false;
        p.has_moved = false;
        tracing::info!(
            nodes = r.nodes.len(),
            from = ?r.pos,
            to = ?r.nodes.last(),
            "autopilot: following a route"
        );
    }
    // Speed from the position's change.
    if let Some((t, q)) = p.last {
        let dt = (now - t).as_secs_f32();
        p.dt = dt.min(0.25);
        if dt > 0.0 {
            let v = (r.pos[0] - q[0]).hypot(r.pos[1] - q[1]) / dt;
            p.speed += (v - p.speed) * (dt / 0.25).min(1.0);
        }
    }
    p.last = Some((now, r.pos));
    // The heading by motion, a direction per 2 m moved.
    match p.trail {
        Some(t) => {
            let (dx, dy) = (r.pos[0] - t[0], r.pos[1] - t[1]);
            let d = dx.hypot(dy);
            if d > 4.0 {
                p.moving = Some([dx / d, dy / d]);
                p.trail = Some(r.pos);
            }
        }
        None => p.trail = Some(r.pos),
    }
    if p.speed < 1.0 {
        p.moving = None;
    }
    // Where the player's vehicle goes at speed is passable, and is the
    // track that may become the goal's recorded route.
    if r.from_camera && p.speed > 3.0 && p.track.last().is_none_or(|&t| dist(t, r.pos) >= 8.0) {
        p.track.push(r.pos);
        with_chart(|chart| chart.passable(r.pos));
    }
    if r.from_camera && let Some(m) = p.moving {
        r.fwd = m;
    }

    // The nearest point of the route: segment index and the length along
    // the route to it.
    let seg_len = |i: usize| {
        let (a, b) = (r.nodes[i], r.nodes[i + 1]);
        (b[0] - a[0]).hypot(b[1] - a[1])
    };
    let total: f32 = (0..r.nodes.len() - 1).map(seg_len).sum();
    let (mut along, mut best) = (0.0f32, f32::MAX);
    let mut walked = 0.0f32;
    for i in 0..r.nodes.len() - 1 {
        let (a, b) = (r.nodes[i], r.nodes[i + 1]);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l2 = dx * dx + dy * dy;
        let t = if l2 > 0.0 { (((r.pos[0] - a[0]) * dx + (r.pos[1] - a[1]) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
        let (x, y) = (a[0] + dx * t, a[1] + dy * t);
        let d = (r.pos[0] - x).hypot(r.pos[1] - y);
        let l = seg_len(i);
        if d < best {
            best = d;
            along = walked + l * t;
        }
        walked += l;
    }
    let left = total - along;
    let end = *r.nodes.last()?;
    let to_end = (end[0] - r.pos[0]).hypot(end[1] - r.pos[1]);
    // The length left along the route says where the vehicle is only when
    // it is on the route: 15 m to the side of a 17 m route, its nearest
    // point is the route's end, and it stopped there over and over, the goal
    // 17 m off (one run, at the dock).
    let at_end = to_end < 5.0 || (left < 5.0 && best < 8.0);

    if p.through && at_end && p.reversing_until.is_none() {
        // Past the goal and it is still there: back through it in reverse
        // (straight, some 30 m), then forward through it again. Turning
        // round circled the goal at a package for minutes.
        p.replan = true;
        p.way.clear();
        p.reversing_until = Some(now + Duration::from_millis(4500));
        p.reverse_steer = 0.0;
        tracing::info!(at = ?r.pos, "autopilot: past the goal, reversing back through it");
        return Some(Command { steer: 0.0, throttle: 0.0, brake: 1.0 });
    }
    if at_end {
        match p.stopped {
            None => p.stopped = Some(now),
            Some(t) if r.from_camera && now - t > Duration::from_secs(6) => {
                p.through = true;
                p.stopped = None;
                // (Stopped on purpose: not held still.)
                p.stuck_since = None;
                p.replan = true;
                p.way.clear();
                tracing::info!(at = ?r.pos, goal = ?end, "autopilot: the goal is still there after the stop, passing through it");
            }
            Some(_) => {}
        }
        if !p.arrived {
            p.arrived = true;
            tracing::info!(at = ?r.pos, "autopilot: at the route's end, stopping");
            if r.from_camera && p.clean && !p.recorded && let Some(name) = chart::record(end, &p.track) {
                tracing::info!(route = %name, points = p.track.len(), "autopilot: the way driven is saved as the recorded route to this goal");
            }
            with_chart(|chart| chart.save());
        }
        return Some(Command { steer: 0.0, throttle: 0.0, brake: if p.speed > 1.5 { 1.0 } else { 0.0 } });
    }

    // The point a lookahead further along.
    // (From the camera, some 8 m behind the vehicle and swinging out in a
    // turn, the point is further off.)
    let nearest = if r.from_camera { 28.0 } else { 10.0 };
    let look = (8.0 + 1.1 * p.speed).clamp(nearest, 50.0) + best.min(30.0) * 0.5;
    let mut goal = end;
    let mut walked = 0.0f32;
    let target = along + look;
    for i in 0..r.nodes.len() - 1 {
        let l = seg_len(i);
        if walked + l >= target {
            let t = if l > 0.0 { (target - walked) / l } else { 0.0 };
            let (a, b) = (r.nodes[i], r.nodes[i + 1]);
            goal = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            break;
        }
        walked += l;
    }
    let err = turn(r.fwd, [goal[0] - r.pos[0], goal[1] - r.pos[1]]);

    // Held still under throttle: back off, turned the other way.
    if p.reversing_until.is_some_and(|u| now < u) {
        return Some(Command { steer: p.reverse_steer, throttle: 0.0, brake: 1.0 });
    }
    p.reversing_until = None;
    let mut throttle: f32 = if err.abs() > 70.0 {
        0.35
    } else if err.abs() > 35.0 {
        0.6
    } else {
        1.0
    };
    // Slowing for the end: the speed a steady 2.5 m/s2 stops from in what
    // is left, and never under a crawl. (At 0.3 + left / 60 of the
    // throttle the boat came to a package at 17 m/s and stopped 15 m past.)
    let allowed = (2.0 * 2.5 * (left - 4.0).max(0.0)).sqrt().max(2.5);
    // (Through a goal: slowly from 40 m before it to the end.)
    let allowed = if p.through && left < 40.0 + PAST { allowed.clamp(2.5, 5.0).max(4.0) } else { allowed };
    let allowed = if r.from_camera && p.recorded {
        allowed.min(bend_speed(&r.nodes, along))
    } else {
        allowed
    };
    throttle = throttle.min(((allowed - p.speed) / 6.0).clamp(0.0, 1.0));
    // Water the chart does not know (no vehicle seen there): slowly, so
    // that what holds the vehicle there can be backed off. (At 10 m/s into
    // unknown shallows a boat was beached for good, and the mission failed.)
    let known = !r.from_camera
        || p.recorded
        || with_chart(|chart| chart.known(r.pos) && chart.known([r.pos[0] + r.fwd[0] * 20.0, r.pos[1] + r.fwd[1] * 20.0]));
    let allowed = if known { allowed } else { allowed.min(6.0) };
    if !known {
        throttle = throttle.min(((allowed - p.speed) / 4.0).clamp(0.0, 0.5));
    }
    let too_fast = p.speed > allowed * 1.2 + 1.0;
    // The stick per degree: with the heading by motion some half a second
    // late, a boat at the full stick for 30 degrees swung from side to side
    // (the heading turned about every two seconds); and the stick moves
    // at most its whole range in a third of a second.
    let per_degree = if r.from_camera { 1.0 / 90.0 } else { 1.0 / 40.0 };
    let wanted = (err * per_degree).clamp(-1.0, 1.0);
    let step = 3.0 * EVERY.as_secs_f32().max(p.dt);
    let steer = p.steer + (wanted - p.steer).clamp(-step, step);
    p.steer = steer;
    if p.speed > 3.0 {
        p.has_moved = true;
    }
    if throttle > 0.1 && p.speed < 0.8 {
        let since = *p.stuck_since.get_or_insert(now);
        // (Before it has moved at all, the title may not have handed the
        // vehicle over yet: a checkpoint's restart fades in for seconds.)
        let patience = Duration::from_millis(if p.has_moved { 2500 } else { 10_000 });
        if now - since > patience {
            if !p.recovery.can_reverse(r.pos, r.from_camera) {
                ON.store(false, Relaxed);
                tracing::warn!(at = ?r.pos, "autopilot: three recoveries without displacement; controls released");
                return None;
            }
            p.stuck_since = None;
            p.reversing_until = Some(now + Duration::from_millis(3200));
            p.reverse_steer = -steer.signum();
            p.replan = true;
            p.clean = false;
            if p.recorded {
                p.skip_recorded = true;
                p.recorded = false;
                tracing::info!("autopilot: held still on the recorded route; the chart's way to this goal from now on");
            }
            if r.from_camera && p.recovery.attempts == 1 {
                with_chart(|chart| {
                    chart.blocked_ahead(r.pos, r.fwd);
                    chart.save();
                });
            }
            tracing::info!(at = ?r.pos, "autopilot: held still, backing off (what is ahead is blocked on the chart)");
            return Some(Command { steer: p.reverse_steer, throttle: 0.0, brake: 1.0 });
        }
    } else {
        p.stuck_since = None;
    }
    let brake = if too_fast {
        ((p.speed - allowed) / 8.0).clamp(0.3, 1.0)
    } else if err.abs() > 70.0 && p.speed > 12.0 {
        0.6
    } else {
        0.0
    };
    if p.said.is_none_or(|s| now - s > Duration::from_secs(2)) {
        p.said = Some(now);
        tracing::info!(
            pos = ?r.pos,
            fwd = ?r.fwd,
            goal = ?goal,
            speed = format_args!("{:.1}", p.speed),
            off_route = format_args!("{best:.1}"),
            left = format_args!("{left:.0}"),
            err = format_args!("{err:.0}"),
            steer = format_args!("{steer:.2}"),
            throttle = format_args!("{throttle:.2}"),
            "autopilot"
        );
    }
    Some(Command { steer, throttle: if brake > 0.0 { 0.0 } else { throttle }, brake })
}

#[cfg(test)]
mod tests {
    use super::{turn, Recovery, bend_speed};

    #[test]
    fn slows_before_the_turn_on_a_recorded_route() {
        let bend = [[0.0, 0.0], [0.0, 60.0], [-8.0, 60.0]];
        assert!(bend_speed(&bend, 20.0) < 16.0);
        assert!(bend_speed(&bend, 56.0) < 6.0);
        assert!(bend_speed(&[[0., 0.], [0., 60.], [0., 120.]], 0.0).is_infinite());
    }

    #[test]
    fn slows_before_a_right_angle_drawn_with_dense_nodes() {
        // 100 m straight, then a quarter circle of radius 20 m in 15-degree
        // steps (no single vertex turns as much as 25 degrees), then straight.
        let mut route: Vec<[f32; 2]> = (0..=12).map(|i| [0.0, i as f32 * 100.0 / 12.0]).collect();
        for k in 1..=6 {
            let a = (k as f32 * 15.0).to_radians();
            route.push([20.0 - 20.0 * a.cos(), 100.0 + 20.0 * a.sin()]);
        }
        route.extend((1..=6).map(|i| [20.0 + i as f32 * 10.0, 120.0]));
        assert!(bend_speed(&route, 60.0) < 16.0);
        assert!(bend_speed(&route, 95.0) < 9.0);
        assert!(bend_speed(&route, 100.0) < 8.0);
        assert!(bend_speed(&route[..13], 0.0).is_infinite());
    }

    #[test]
    fn three_stationary_recoveries_release_the_pad_until_progress() {
        let mut recovery = Recovery::default();
        for _ in 0..3 {
            assert!(recovery.can_reverse([-3114.4, -5272.8], true));
        }
        assert!(!recovery.can_reverse([-3108.5, -5269.9], true));
        assert!(recovery.can_reverse([-3134.4, -5272.8], true));
        assert_eq!(recovery.attempts, 1);
    }

    #[test]
    fn turn_is_clockwise_positive() {
        // North to east: a right turn.
        assert!((turn([0.0, 1.0], [1.0, 0.0]) - 90.0).abs() < 1e-3);
        assert!((turn([0.0, 1.0], [-1.0, 0.0]) + 90.0).abs() < 1e-3);
        assert!((turn([0.0, 1.0], [0.0, -1.0]).abs() - 180.0).abs() < 1e-3);
    }
}
