//! The live directory tree and its force-directed layout.
//!
//! Directories are physical bodies: each is pulled towards its parent by a spring, pushed
//! outward (away from its grandparent) so branches fan out, and kept apart from nearby
//! directories by a short-range repulsion. Files are not simulated; they sit in a compact
//! sunflower pattern around their directory.

use std::collections::HashMap;

use macroquad::prelude::*;

use crate::util::{hash_str, string_color};

/// Distance between neighbouring files in a directory's cluster (world units).
pub const FILE_SPACING: f32 = 9.0;
/// World-space radius of a file dot.
pub const FILE_RADIUS: f32 = 3.2;
/// How long a deleted file takes to fade out (animation seconds).
pub const FADE_TIME: f32 = 1.0;
const GOLDEN_ANGLE: f32 = 2.399_963;
/// Space between a directory's cluster and its children's.
const SPRING_GAP: f32 = 25.0;
/// Clusters closer than this (edge to edge) push each other apart.
const REPEL_GAP: f32 = 70.0;
/// Extra space kept between directories of different repositories.
pub const REPO_GAP: f32 = 220.0;
/// Space kept between the enclosing circles of two repositories: at least MIN_CLUSTER_GAP,
/// more between big ones (up to MAX_CLUSTER_GAP), so small repositories can sit close.
const MIN_CLUSTER_GAP: f32 = 75.0;
const MAX_CLUSTER_GAP: f32 = 130.0;

pub fn cluster_gap(ra: f32, rb: f32) -> f32 {
    (MIN_CLUSTER_GAP + 0.12 * (ra + rb)).min(MAX_CLUSTER_GAP)
}
/// Seconds over which a repository's recent activity fades (to ~37%).
const ACTIVITY_FADE: f32 = 12.0;
/// Seconds for sustained activity to catch up with recent activity.
const SUSTAIN_TIME: f32 = 15.0;
/// Sustained activity (roughly commits in flight) below which nothing counts as busy.
const ACTIVITY_FLOOR: f32 = 1.5;
/// Pull drawing every repository towards the centre, active or not, keeping the estate
/// compact. Active repositories get CENTRE_PULL on top, in proportion to their activity.
const GRAVITY: f32 = 250.0;
/// Strongest nudge keeping the centre of activity at the origin.
const ANCHOR_PULL: f32 = 25.0;
/// Strongest push gathering active repositories / moving quiet ones out. With the layout's
/// damping this gives a top speed of about 40 world units/s: unhurried, but quick enough to
/// regroup within a few seconds.
const CENTRE_PULL: f32 = 250.0;

pub struct Dir {
    path: String,
    pub name: String,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub files: Vec<usize>,
    pub pos: Vec2,
    vel: Vec2,
    pub alive: bool,
    /// Animation time of the last change to a file in this directory.
    pub last_touch: f32,
    /// Cluster radius used by the layout: it eases towards `radius()` so a commit that adds
    /// many files grows the cluster gradually instead of shoving its neighbours away.
    pub size: f32,
}

pub struct File {
    path: String,
    pub name: String,
    pub ext: String,
    pub dir: usize,
    pub pos: Vec2,
    pub color: Color,
    /// Animation time of the last change, for highlighting.
    pub last_touch: f32,
    pub touch_color: Color,
    /// Set when the file is deleted: it fades out from this animation time.
    pub removing_at: Option<f32>,
    pub alive: bool,
}

/// How busy a repository has been. `recent` is +1 per commit, fading over ACTIVITY_FADE;
/// `sustained` follows `recent` slowly, so it only builds up with steady work and a single
/// burst barely moves it. The layout and camera use `sustained`.
#[derive(Default)]
struct Activity {
    recent: f32,
    sustained: f32,
}

/// A repository's cluster as a whole: the circle enclosing all of its directories.
pub struct Cluster {
    /// The repository's top-level directory.
    pub top: usize,
    pub centre: Vec2,
    pub radius: f32,
    /// Live directories in the cluster.
    pub members: Vec<usize>,
    /// Animation time of the most recent change anywhere in the cluster.
    pub last_touch: f32,
    /// Sustained activity relative to the busiest repository (0 = idle, 1 = busiest).
    pub activity: f32,
    /// Recent commits (each counts 1, fading over ACTIVITY_FADE seconds), not relative.
    pub recent: f32,
}

pub struct Tree {
    pub dirs: Vec<Dir>,
    pub files: Vec<File>,
    dir_ids: HashMap<String, usize>,
    file_ids: HashMap<String, usize>,
    pub live_files: usize,
    /// Multiplier on how fast directories may move (`--layout-speed`).
    pub layout_speed: f32,
    /// Top-level directories are separate repositories, laid out as distinct clusters.
    pub multi_repo: bool,
    /// Activity per repository, keyed by top-level directory.
    activity: HashMap<usize, Activity>,
    /// Files a repository's first commit is about to add, keyed by repository name, so it
    /// can be placed where there is room for it.
    repo_size_hints: HashMap<String, usize>,
}

impl Dir {
    /// Radius of the directory's file cluster at its current file count.
    pub fn radius(&self) -> f32 {
        FILE_SPACING * (self.files.len() as f32).sqrt() + 6.0
    }
}

impl Tree {
    pub fn new() -> Self {
        let root = Dir {
            path: String::new(),
            name: String::new(),
            parent: None,
            children: Vec::new(),
            files: Vec::new(),
            pos: Vec2::ZERO,
            vel: Vec2::ZERO,
            alive: true,
            last_touch: f32::NEG_INFINITY,
            size: 6.0,
        };
        Tree {
            dirs: vec![root],
            files: Vec::new(),
            dir_ids: HashMap::from([(String::new(), 0)]),
            file_ids: HashMap::new(),
            live_files: 0,
            layout_speed: 1.0,
            multi_repo: false,
            activity: HashMap::new(),
            repo_size_hints: HashMap::new(),
        }
    }

    pub fn file_id(&self, path: &str) -> Option<usize> {
        self.file_ids.get(path).copied()
    }

    /// Find or create the file at `path` (creating directories as needed), reviving it if it
    /// was fading out.
    pub fn touch_file(&mut self, path: &str, now: f32, color: Color) -> usize {
        let id = match self.file_ids.get(path) {
            Some(&id) => id,
            None => self.create_file(path),
        };
        let file = &mut self.files[id];
        file.removing_at = None;
        file.last_touch = now;
        file.touch_color = color;
        self.dirs[file.dir].last_touch = now;
        id
    }

    /// Start fading out a file; it is unlinked once the fade finishes.
    pub fn delete_file(&mut self, id: usize, start: f32, color: Color) {
        let file = &mut self.files[id];
        file.removing_at = Some(start);
        file.last_touch = start;
        file.touch_color = color;
        self.dirs[file.dir].last_touch = start;
    }

    /// Before applying a commit: note how many files it adds to each repository that does
    /// not exist yet, so the new repository is placed with room to grow.
    pub fn hint_new_repos<'a>(&mut self, paths: impl Iterator<Item = &'a str>) {
        if !self.multi_repo {
            return;
        }
        for path in paths {
            let repo = path.split('/').next().unwrap_or(path);
            if !self.dir_ids.contains_key(repo) {
                *self.repo_size_hints.entry(repo.to_string()).or_default() += 1;
            }
        }
    }

    /// Count one commit towards the activity of each repository it touched. Activity counts
    /// commits, not files, so one enormous commit weighs no more than any other.
    pub fn record_commit(&mut self, files: &[usize]) {
        if !self.multi_repo {
            return;
        }
        let mut tops: Vec<usize> = files.iter().filter_map(|&f| self.top_level(self.files[f].dir)).collect();
        tops.sort_unstable();
        tops.dedup();
        for top in tops {
            self.activity.entry(top).or_default().recent += 1.0;
        }
    }

    fn create_file(&mut self, path: &str) -> usize {
        let (dir_path, name) = path.rsplit_once('/').unwrap_or(("", path));
        let dir = self.ensure_dir(dir_path);
        let ext = match name.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() => ext.to_lowercase(),
            _ => String::new(),
        };
        let id = self.files.len();
        self.files.push(File {
            path: path.to_string(),
            name: name.to_string(),
            color: string_color(&ext),
            ext,
            dir,
            pos: self.dirs[dir].pos,
            last_touch: f32::NEG_INFINITY,
            touch_color: WHITE,
            removing_at: None,
            alive: true,
        });
        self.dirs[dir].files.push(id);
        self.file_ids.insert(path.to_string(), id);
        self.live_files += 1;
        id
    }

    fn ensure_dir(&mut self, path: &str) -> usize {
        if let Some(&id) = self.dir_ids.get(path) {
            return id;
        }
        let (parent_path, name) = path.rsplit_once('/').unwrap_or(("", path));
        let parent = self.ensure_dir(parent_path);
        // Spawn roughly where the layout will want it: continuing outward along the parent's
        // branch (with a stable per-path spread), at the parent spring's rest length. Spawning
        // close to the parent drops it among its siblings, which then violently push it out.
        let jitter = (hash_str(path) % 1000) as f32 / 1000.0 - 0.5;
        let base = match self.dirs[parent].parent {
            Some(g) => (self.dirs[parent].pos - self.dirs[g].pos).to_angle(),
            None => jitter * 2.0 * std::f32::consts::TAU,
        };
        let angle = base + jitter * 2.0;
        let distance = self.dirs[parent].size + 6.0 + SPRING_GAP;
        let spawn = if self.multi_repo && parent == 0 {
            let expected = self.repo_size_hints.remove(path).unwrap_or(0);
            self.free_spot_for_repo(angle, expected)
        } else {
            self.dirs[parent].pos + Vec2::from_angle(angle) * distance
        };
        let id = self.dirs.len();
        self.dirs.push(Dir {
            path: path.to_string(),
            name: name.to_string(),
            parent: Some(parent),
            children: Vec::new(),
            files: Vec::new(),
            pos: spawn,
            vel: Vec2::ZERO,
            alive: true,
            last_touch: f32::NEG_INFINITY,
            size: 6.0,
        });
        self.dirs[parent].children.push(id);
        self.dir_ids.insert(path.to_string(), id);
        id
    }

    /// Where a new repository should appear: the free spot nearest the centre of activity,
    /// right beside the existing clusters, so it arrives in place instead of far out (which
    /// would also make the camera zoom out to include it).
    fn free_spot_for_repo(&self, preferred_angle: f32, expected_files: usize) -> Vec2 {
        // Leave room for the size the repository is about to reach: a first commit is often
        // a large import, and a cluster that grows into its neighbours shoves them aside.
        const NEW_RADIUS_MIN: f32 = 40.0;
        let new_radius = (NEW_RADIUS_MIN + 2.0 * FILE_SPACING * (expected_files as f32).sqrt()).min(400.0);
        let clusters = self.clusters();
        if clusters.is_empty() {
            // The first repository grows at the centre, where the intro's pulse is drawn.
            return Vec2::ZERO;
        }
        let weight: f32 = clusters.iter().map(|c| c.activity + 0.05).sum();
        let hub = clusters.iter().map(|c| c.centre * (c.activity + 0.05)).sum::<Vec2>() / weight;
        let free = |p: Vec2| {
            clusters
                .iter()
                .all(|c| (p - c.centre).length() >= c.radius + new_radius + cluster_gap(c.radius, new_radius))
        };
        // Search outward in rings around the hub; within a ring, try angles starting from the
        // repository's own preferred direction, so placement is stable for a given name.
        let reach = clusters.iter().map(|c| (c.centre - hub).length() + c.radius).fold(0.0f32, f32::max);
        let step = NEW_RADIUS_MIN;
        let mut radius = 0.0;
        while radius <= reach + 2.0 * (new_radius + MAX_CLUSTER_GAP) {
            let tries = ((radius * std::f32::consts::TAU / step).ceil() as usize).max(1);
            for k in 0..tries {
                let p = hub + Vec2::from_angle(preferred_angle + k as f32 / tries as f32 * std::f32::consts::TAU) * radius;
                if free(p) {
                    return p;
                }
            }
            radius += step;
        }
        hub + Vec2::from_angle(preferred_angle) * (reach + new_radius + MAX_CLUSTER_GAP)
    }

    /// Unlink files whose fade-out is complete and prune directories left empty.
    fn reap(&mut self, now: f32) {
        let finished: Vec<usize> = self
            .files
            .iter()
            .enumerate()
            .filter(|(_, f)| f.alive && f.removing_at.is_some_and(|t| now - t >= FADE_TIME))
            .map(|(i, _)| i)
            .collect();
        for id in finished {
            self.files[id].alive = false;
            self.live_files -= 1;
            let dir = self.files[id].dir;
            // Fill the hole with the last file rather than shifting every later file along.
            let files = &mut self.dirs[dir].files;
            if let Some(slot) = files.iter().position(|&f| f == id) {
                files.swap_remove(slot);
            }
            self.file_ids.remove(&self.files[id].path);
            self.prune(dir);
        }
    }

    fn prune(&mut self, mut dir: usize) {
        while let Some(parent) = self.dirs[dir].parent {
            if !self.dirs[dir].files.is_empty() || !self.dirs[dir].children.is_empty() {
                return;
            }
            self.dirs[dir].alive = false;
            self.dirs[parent].children.retain(|&c| c != dir);
            self.dir_ids.remove(&self.dirs[dir].path);
            dir = parent;
        }
    }

    pub fn update(&mut self, now: f32, dt: f32) {
        self.reap(now);
        let fade = (-dt / ACTIVITY_FADE).exp();
        let follow = 1.0 - (-dt / SUSTAIN_TIME).exp();
        self.activity.retain(|_, a| {
            a.recent *= fade;
            a.sustained += (a.recent - a.sustained) * follow;
            a.recent > 0.001 || a.sustained > 0.001
        });
        let grow = 1.0 - (-1.5 * dt).exp();
        for d in self.dirs.iter_mut().filter(|d| d.alive) {
            d.size += (d.radius() - d.size) * grow;
        }
        // Sub-step for stability when frames are slow.
        let steps = (dt / (1.0 / 60.0)).ceil().clamp(1.0, 4.0) as usize;
        for _ in 0..steps {
            self.step_physics(dt / steps as f32);
        }
        self.place_files(dt);
    }

    fn step_physics(&mut self, dt: f32) {
        let live: Vec<usize> = (0..self.dirs.len()).filter(|&i| self.dirs[i].alive).collect();
        let size: Vec<f32> = self.dirs.iter().map(|d| d.size).collect();
        let mut force = vec![Vec2::ZERO; self.dirs.len()];

        // Spring to parent, plus a push away from the grandparent that keeps branches straight.
        // Every force acts equally and oppositely along the line between two directories, so
        // the layout cannot spin itself up (an earlier one-sided "outward" push made branches
        // curl and orbit their parents).
        // With several repositories the root is an inert hub: repositories are placed by
        // activity and separation alone, not tied to it.
        let hub = self.multi_repo;
        for &i in &live {
            let Some(p) = self.dirs[i].parent else { continue };
            if hub && p == 0 {
                continue;
            }
            let delta = self.dirs[i].pos - self.dirs[p].pos;
            let dist = delta.length().max(0.01);
            let dir = delta / dist;
            let rest = size[p] + size[i] + SPRING_GAP;
            let spring = dir * (dist - rest) * 6.0;
            force[i] -= spring;
            force[p] += spring;
            if let Some(g) = self.dirs[p].parent.filter(|&g| !(hub && g == 0)) {
                let away = (self.dirs[i].pos - self.dirs[g].pos).normalize_or(dir) * 20.0;
                force[i] += away;
                force[g] -= away;
            }
        }

        // Repulsion between nearby directory clusters, using a spatial hash grid. It fades in
        // quadratically, so neighbours drifting into range get a nudge rather than a kick.
        let max_r = live.iter().map(|&i| size[i]).fold(0.0f32, f32::max);
        let repo_gap = if self.multi_repo { REPO_GAP } else { 0.0 };
        let top: Vec<Option<usize>> = (0..self.dirs.len())
            .map(|i| if self.dirs[i].alive { self.top_level(i) } else { None })
            .collect();
        let cell = (2.0 * max_r + REPEL_GAP + repo_gap).max(1.0);
        let key = |p: Vec2| ((p.x / cell).floor() as i32, (p.y / cell).floor() as i32);
        let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        for &i in &live {
            grid.entry(key(self.dirs[i].pos)).or_default().push(i);
        }
        for &i in &live {
            let (cx, cy) = key(self.dirs[i].pos);
            for gx in cx - 1..=cx + 1 {
                for gy in cy - 1..=cy + 1 {
                    let Some(cell) = grid.get(&(gx, gy)) else { continue };
                    for &j in cell {
                        if j <= i || (hub && i == 0) {
                            continue;
                        }
                        let delta = self.dirs[i].pos - self.dirs[j].pos;
                        let mut range = size[i] + size[j] + REPEL_GAP;
                        if top[i] != top[j] {
                            range += repo_gap;
                        }
                        let dist2 = delta.length_squared();
                        if dist2 >= range * range {
                            continue;
                        }
                        let dist = dist2.sqrt();
                        let dir = if dist > 0.01 {
                            delta / dist
                        } else {
                            // Coincident: separate in an arbitrary but deterministic direction.
                            Vec2::from_angle((i * 7 + j * 13) as f32)
                        };
                        let overlap = 1.0 - dist / range;
                        let push = dir * overlap * overlap * range * 30.0;
                        force[i] += push;
                        force[j] -= push;
                    }
                }
            }
        }

        // Heavily damped (as if moving through syrup) with a speed limit, so the layout settles
        // smoothly instead of overshooting and oscillating.
        if self.multi_repo {
            let clusters = self.clusters();
            self.separate_clusters(&clusters, &mut force);
            self.arrange_by_activity(&clusters, &mut force);
        }

        // The limit scales with the tree, because the camera zooms to fit it: this caps how fast
        // things move on screen, at roughly a tenth of the view per second.
        let (mut lo, mut hi) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
        for &i in &live {
            lo = lo.min(self.dirs[i].pos - size[i]);
            hi = hi.max(self.dirs[i].pos + size[i]);
        }
        let extent = (hi - lo).max_element().max(150.0);
        let damping = (-6.0 * dt).exp();
        // Swinging around the parent is damped much harder than moving towards or away from it.
        let swing_damping = (-40.0 * dt).exp();
        let max_speed = 0.1 * extent * self.layout_speed;
        for &i in &live {
            if self.dirs[i].parent.is_none() {
                continue;
            }
            let mut vel = (self.dirs[i].vel + force[i] * dt) * damping;
            if let Some(p) = self.dirs[i].parent {
                let axis = (self.dirs[i].pos - self.dirs[p].pos).normalize_or_zero();
                let rel = vel - self.dirs[p].vel;
                let swing = rel - axis * rel.dot(axis);
                vel -= swing * (1.0 - swing_damping);
            }
            self.dirs[i].vel = vel.clamp_length_max(max_speed);
        }
        self.remove_spin(&live);
        for &i in &live {
            let d = &mut self.dirs[i];
            if d.parent.is_none() {
                // The root is pinned at the origin.
                d.pos = Vec2::ZERO;
                d.vel = Vec2::ZERO;
                continue;
            }
            d.pos += d.vel * dt;
        }
    }

    /// The enclosing circle of each repository (empty unless there are several).
    pub fn clusters(&self) -> Vec<Cluster> {
        if !self.multi_repo {
            return Vec::new();
        }
        let mut by_top: HashMap<usize, Vec<usize>> = HashMap::new();
        for i in (0..self.dirs.len()).filter(|&i| self.dirs[i].alive) {
            if let Some(top) = self.top_level(i) {
                by_top.entry(top).or_default().push(i);
            }
        }
        // Relative to the busiest repository, but never to less than ACTIVITY_FLOOR, so when
        // everything is quiet no repository counts as busy and the arrangement holds still.
        let busiest = self.activity.values().map(|a| a.sustained).fold(ACTIVITY_FLOOR, f32::max);
        let mut clusters: Vec<Cluster> = by_top
            .into_iter()
            .map(|(top, members)| {
                let (mut lo, mut hi) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
                for &i in &members {
                    lo = lo.min(self.dirs[i].pos - self.dirs[i].size);
                    hi = hi.max(self.dirs[i].pos + self.dirs[i].size);
                }
                let centre = (lo + hi) * 0.5;
                let radius = members
                    .iter()
                    .map(|&i| (self.dirs[i].pos - centre).length() + self.dirs[i].size)
                    .fold(0.0, f32::max);
                let last_touch = members.iter().map(|&i| self.dirs[i].last_touch).fold(f32::NEG_INFINITY, f32::max);
                let (activity, recent) = self.activity.get(&top).map_or((0.0, 0.0), |a| (a.sustained / busiest, a.recent));
                Cluster { top, centre, radius, members, last_touch, activity, recent }
            })
            .collect();
        clusters.sort_by_key(|c| c.top);
        clusters
    }

    /// Push overlapping repository clusters apart as whole units: every member gets the same
    /// push, so a cluster slides away without deforming or turning.
    fn separate_clusters(&self, clusters: &[Cluster], force: &mut [Vec2]) {
        for a in 0..clusters.len() {
            for b in a + 1..clusters.len() {
                let (ca, cb) = (&clusters[a], &clusters[b]);
                let delta = ca.centre - cb.centre;
                let min = ca.radius + cb.radius + cluster_gap(ca.radius, cb.radius);
                let dist = delta.length();
                if dist >= min {
                    continue;
                }
                let dir = if dist > 0.01 { delta / dist } else { Vec2::from_angle(a as f32 + b as f32 * 2.0) };
                // The quieter cluster gives way: it takes the larger share of the push.
                let (wa, wb) = (1.2 - ca.activity, 1.2 - cb.activity);
                let push = dir * (min - dist) * 5.0;
                for &i in &ca.members {
                    force[i] += push * (wa / (wa + wb));
                }
                for &i in &cb.members {
                    force[i] -= push * (wb / (wa + wb));
                }
            }
        }
    }

    /// Arrange repositories by sustained activity, around the centre of activity (the
    /// activity-weighted average of cluster centres):
    /// * active clusters are drawn towards it, so they gather together (separation keeps a
    ///   gap between them);
    /// * quiet clusters are pushed out of the active core to a ring just beyond it;
    /// * everything is nudged together so the centre of activity stays at the origin, which
    ///   stops the whole estate drifting.
    ///
    /// Every push applies equally to all of a cluster's directories, so clusters slide as
    /// whole units without deforming or turning.
    fn arrange_by_activity(&self, clusters: &[Cluster], force: &mut [Vec2]) {
        // A little weight for every cluster, so with no activity this is just the centroid.
        let weight: f32 = clusters.iter().map(|c| c.activity + 0.05).sum();
        let hub = clusters.iter().map(|c| c.centre * (c.activity + 0.05)).sum::<Vec2>() / weight;
        // The active core around a cluster: how far the *other* clearly active clusters reach
        // from the hub (a cluster is never pushed out of a core it forms itself).
        let core = |me: usize| {
            clusters
                .iter()
                .filter(|o| o.top != me && o.activity >= 0.3)
                .map(|o| (o.centre - hub).length() + o.radius)
                .fold(0.0f32, f32::max)
        };
        let anchor = (-hub * 0.2).clamp_length_max(ANCHOR_PULL);
        for (n, c) in clusters.iter().enumerate() {
            let offset = c.centre - hub;
            let dist = offset.length();
            let towards_hub = if dist > 1.0 { -offset / dist } else { Vec2::ZERO };
            // Something in the way (another cluster on the hub side) makes the pull fade out
            // smoothly as the gap to it closes, so clusters pack without squeezing.
            let free = clusters
                .iter()
                .filter(|o| o.top != c.top && (o.centre - c.centre).normalize_or_zero().dot(towards_hub) > 0.7)
                .map(|o| {
                    let gap = cluster_gap(c.radius, o.radius);
                    let clearance = (o.centre - c.centre).length() - o.radius - c.radius;
                    ((clearance - gap) / (gap * 0.6)).clamp(0.0, 1.0)
                })
                .fold(1.0f32, f32::min);
            // Gravity draws every cluster in, so the estate stays compact as repositories
            // appear; active ones are drawn in harder. It fades very close to the hub.
            let pull = GRAVITY + CENTRE_PULL * c.activity;
            let mut push = anchor + towards_hub * pull * free * (dist / 200.0).min(1.0);
            // Keep the quiet ones out of the region the active clusters span, away from them
            // (nearer and busier ones count more). A cluster caught on the line between two
            // active ones has those pushes cancel along the line, so it slides off sideways.
            // Only the space the active clusters span needs clearing: separation already keeps
            // a quiet cluster out of an active one's way, and gravity packs it in snugly beside.
            let ring = core(c.top);
            if dist < ring {
                let mut away = Vec2::ZERO;
                let mut nearest: Option<Vec2> = None;
                for o in clusters.iter().filter(|o| o.top != c.top && o.activity >= 0.3) {
                    let d = c.centre - o.centre;
                    away += d * o.activity / d.length_squared().max(1.0);
                    if nearest.is_none_or(|n| d.length() < n.length()) {
                        nearest = Some(d);
                    }
                }
                let outward = if away.length() * ring > 0.2 {
                    away.normalize()
                } else if let Some(d) = nearest {
                    d.perp().normalize_or(Vec2::from_angle(n as f32 * 2.4)) // exactly on the line
                } else if dist > 1.0 {
                    offset / dist
                } else {
                    Vec2::from_angle(n as f32 * 2.4)
                };
                push += outward * (ring - dist).min(2.0 * CENTRE_PULL) * (1.0 - c.activity);
            }
            for &i in &c.members {
                force[i] += push;
            }
        }
    }

    /// Remove any rigid rotation of each top-level cluster about its centre, so clusters never
    /// slowly turn as a whole.
    fn remove_spin(&mut self, live: &[usize]) {
        let mut groups: HashMap<usize, (Vec2, f32, Vec<usize>)> = HashMap::new();
        for &i in live {
            let Some(top) = self.top_level(i) else { continue };
            let g = groups.entry(top).or_insert((Vec2::ZERO, 0.0, Vec::new()));
            g.0 += self.dirs[i].pos;
            g.1 += 1.0;
            g.2.push(i);
        }
        for (sum, n, members) in groups.into_values() {
            if members.len() < 3 {
                continue;
            }
            let centre = sum / n;
            let (mut momentum, mut inertia) = (0.0, 0.0);
            for &i in &members {
                let r = self.dirs[i].pos - centre;
                momentum += r.perp_dot(self.dirs[i].vel);
                inertia += r.length_squared();
            }
            if inertia < 1.0 {
                continue;
            }
            let omega = momentum / inertia;
            for &i in &members {
                let r = self.dirs[i].pos - centre;
                self.dirs[i].vel -= r.perp() * omega;
            }
        }
    }

    /// The child of the root that `dir` descends from (the whole tree counts as one cluster
    /// when there is a single repository).
    pub fn top_level(&self, mut dir: usize) -> Option<usize> {
        if !self.multi_repo {
            return self.dirs[dir].parent.map(|_| 0);
        }
        while let Some(p) = self.dirs[dir].parent {
            if p == 0 {
                return Some(dir);
            }
            dir = p;
        }
        None
    }

    /// Ease each file towards its slot in its directory's sunflower pattern.
    fn place_files(&mut self, dt: f32) {
        let ease = 1.0 - (-4.0 * dt).exp();
        for dir in self.dirs.iter().filter(|d| d.alive) {
            for (slot, &f) in dir.files.iter().enumerate() {
                let r = FILE_SPACING * (slot as f32 + 0.5).sqrt();
                let target = dir.pos + Vec2::from_angle(slot as f32 * GOLDEN_ANGLE) * r;
                let file = &mut self.files[f];
                file.pos += (target - file.pos) * ease;
            }
        }
    }
}

#[cfg(test)]
mod stability {
    //! Opt-in layout stability measurement against a real repository:
    //! `SEVOLVE_LAYOUT_REPO=path[,path...] cargo test --release stability -- --ignored --nocapture`
    use super::*;
    use crate::log::{Action, load_many};

    fn percentile(v: &mut [f32], p: f32) -> f32 {
        v.sort_by(f32::total_cmp);
        v[((v.len() - 1) as f32 * p) as usize]
    }

    #[test]
    #[ignore]
    fn layout_stability() {
        let Ok(repo) = std::env::var("SEVOLVE_LAYOUT_REPO") else { return };
        // Several repositories may be given, separated by commas.
        let paths: Vec<std::path::PathBuf> = repo.split(',').map(Into::into).collect();
        let (commits, repos) = load_many(&paths).unwrap();
        let mut tree = Tree::new();
        tree.multi_repo = repos.len() > 1;
        let dt = 1.0 / 60.0;
        let per_frame = 2; // commits applied per frame
        let mut now = 0.0;
        let (mut dir_speed, mut file_speed) = (Vec::new(), Vec::new());
        let mut worst_jump = 0.0f32;
        let (mut orbit, mut spin) = (Vec::new(), Vec::new());
        // Distance from the centre (relative to the estate's size) of busy and quiet repos.
        let (mut busy_dist, mut quiet_dist) = (Vec::new(), Vec::new());
        // Angle of a directory around its parent, and around the root.
        let around_parent = |t: &Tree, i: usize| t.dirs[i].parent.map(|p| (t.dirs[i].pos - t.dirs[p].pos).to_angle());
        let wrap = |a: f32| (a + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        let start = std::time::Instant::now();
        let frames = commits.len() / per_frame + 240;
        for frame in 0..frames {
            for c in commits.iter().skip(frame * per_frame).take(per_frame) {
                for ch in &c.changes {
                    match ch.action {
                        Action::Delete => {
                            if let Some(id) = tree.file_id(&ch.path) {
                                tree.delete_file(id, now, WHITE);
                            }
                        }
                        _ => {
                            tree.touch_file(&ch.path, now, WHITE);
                        }
                    }
                }
            }
            let before_d: Vec<Vec2> = tree.dirs.iter().map(|d| d.pos).collect();
            let before_a: Vec<Option<f32>> = (0..tree.dirs.len()).map(|i| around_parent(&tree, i)).collect();
            let before_f: Vec<Vec2> = tree.files.iter().map(|f| f.pos).collect();
            now += dt;
            tree.update(now, dt);
            // Movement is measured relative to the size of the tree, which is what the camera
            // frames, so it reflects how much motion the viewer sees.
            let live: Vec<usize> = (0..tree.dirs.len()).filter(|&i| tree.dirs[i].alive).collect();
            let (mut lo, mut hi) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
            for &i in &live {
                lo = lo.min(tree.dirs[i].pos);
                hi = hi.max(tree.dirs[i].pos);
            }
            let extent = (hi - lo).length().max(200.0);
            let moves: Vec<f32> = live
                .iter()
                .filter(|&&i| i < before_d.len())
                .map(|&i| (tree.dirs[i].pos - before_d[i]).length() / extent / dt)
                .collect();
            if !moves.is_empty() {
                dir_speed.push(moves.iter().sum::<f32>() / moves.len() as f32);
                worst_jump = worst_jump.max(moves.iter().cloned().fold(0.0, f32::max) * dt);
            }
            // Orbiting: how fast directories swing around their parents (radians/s), and net
            // spin: the average signed angular velocity around the root (the whole tree turning).
            let mut swing = Vec::new();
            let mut turn = Vec::new();
            for &i in &live {
                if i >= before_a.len() {
                    continue;
                }
                if let (Some(a0), Some(a1)) = (before_a[i], around_parent(&tree, i)) {
                    swing.push(wrap(a1 - a0).abs() / dt);
                }
                if before_d[i].length() > 1.0 && tree.dirs[i].pos.length() > 1.0 {
                    turn.push(wrap(tree.dirs[i].pos.to_angle() - before_d[i].to_angle()) / dt);
                }
            }
            if !swing.is_empty() {
                orbit.push(swing.iter().sum::<f32>() / swing.len() as f32);
            }
            if !turn.is_empty() {
                spin.push((turn.iter().sum::<f32>() / turn.len() as f32).abs());
            }
            if tree.multi_repo && frame % 30 == 0 {
                let clusters = tree.clusters();
                let ring: f32 = clusters.iter().map(|c| c.radius).sum::<f32>().max(1.0);
                for c in &clusters {
                    let d = c.centre.length() / ring;
                    if c.activity > 0.6 {
                        busy_dist.push(d);
                    } else if c.activity < 0.15 {
                        quiet_dist.push(d);
                    }
                }
            }
            let fm: Vec<f32> = (0..before_f.len())
                .filter(|&i| tree.files[i].alive)
                .map(|i| (tree.files[i].pos - before_f[i]).length() / extent / dt)
                .collect();
            if !fm.is_empty() {
                file_speed.push(fm.iter().sum::<f32>() / fm.len() as f32);
            }
        }
        let ms = start.elapsed().as_secs_f32() * 1000.0 / frames as f32;
        if !busy_dist.is_empty() && !quiet_dist.is_empty() {
            let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
            println!(
                "repos: mean distance from centre (in summed cluster radii): busy {:.2}, quiet {:.2}",
                mean(&busy_dist),
                mean(&quiet_dist)
            );
        }
        println!(
            "rotation: orbit around parent p50 {:.3} p95 {:.3} rad/s; whole-tree spin p50 {:.4} p95 {:.4} rad/s",
            percentile(&mut orbit.clone(), 0.5),
            percentile(&mut orbit, 0.95),
            percentile(&mut spin.clone(), 0.5),
            percentile(&mut spin, 0.95)
        );
        let tail = &dir_speed[dir_speed.len() - 60..];
        println!(
            "settling: mean dir speed over the last second (3s after the final commit) {:.4}",
            tail.iter().sum::<f32>() / tail.len() as f32
        );
        println!(
            "dirs: mean speed p50 {:.3} p95 {:.3} max {:.3} (tree-sizes/s); worst single-frame jump {:.3} tree-sizes",
            percentile(&mut dir_speed.clone(), 0.5),
            percentile(&mut dir_speed.clone(), 0.95),
            percentile(&mut dir_speed, 1.0),
            worst_jump
        );
        println!(
            "files: mean speed p50 {:.3} p95 {:.3}; {} live dirs at end; {ms:.2} ms/frame",
            percentile(&mut file_speed.clone(), 0.5),
            percentile(&mut file_speed, 0.95),
            tree.dirs.iter().filter(|d| d.alive).count()
        );
    }
}
