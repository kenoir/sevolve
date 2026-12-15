//! Playback of the commit history and rendering of the animated scene.

use std::collections::{HashMap, VecDeque};

use macroquad::prelude::*;

use crate::log::{Action, Commit};
use crate::tree::{FADE_TIME, FILE_RADIUS, Tree};
use crate::backdrop::Backdrop;
use crate::util::{format_date, mix, string_color, with_alpha, year_of, year_start};
use crate::verbose;

const BEAM_TIME: f32 = 1.0;
/// Only this many beams are drawn per commit; huge commits still apply every change.
const MAX_BEAMS_PER_COMMIT: usize = 150;
const LABEL_TIME: f32 = 2.5;
/// At most this many directory and file names are shown at once (the most recent changes).
const MAX_DIR_LABELS: usize = 12;
const MAX_FILE_LABELS: usize = 15;
/// How many of the busiest visible contributors are drawn full size and named.
const PROMINENT_USERS: usize = 10;
/// Seconds a changed file glows for.
const GLOW_TIME: f32 = 1.8;
/// World-space padding between a repository's directories and its halo.
const HALO_MARGIN: f32 = 30.0;
const REPO_LABEL_SIZE: f32 = 26.0;
/// Screen space kept clear for the date, title and status (top) and progress bar (bottom).
const HEADER: f32 = 50.0;
const FOOTER: f32 = 72.0;
/// A repository is kept in shot while its sustained activity is at least this fraction of
/// the busiest repository's, or while it has had about this many commits recently.
const ACTIVE_CLUSTER: f32 = 0.15;
const RECENT_COMMITS: f32 = 0.5;
/// How far the following camera zooms from the whole estate towards the active work, as a
/// fraction on a log scale: 0 never zooms in, 1 frames the active work tightly.
/// Seconds over which the first commit builds out after the intro.
pub const BUILD_TIME: f32 = 3.0;
/// A repository leaves the framed set only once its activity drops below these (lower than
/// the thresholds for joining), so the frame doesn't flicker as commits come and go.
const LEAVE_RECENT: f32 = 0.15;
const LEAVE_ACTIVITY: f32 = 0.08;
/// How fast the camera's target follows the active area (per second): it widens quickly, so
/// new work is not missed, and closes in slowly.
const WIDEN_RATE: f32 = 1.5;
const CLOSE_IN_RATE: f32 = 0.3;
/// Smallest area (world units across) the following camera will zoom in to.
const FOLLOW_MIN_SIZE: f32 = 450.0;
const EDGE: Color = Color::new(0.45, 0.55, 0.8, 0.35);
const ADD: Color = Color::new(0.35, 1.0, 0.45, 1.0);
const MODIFY: Color = Color::new(1.0, 0.75, 0.25, 1.0);
const DELETE: Color = Color::new(1.0, 0.3, 0.3, 1.0);

#[derive(Clone)]
pub struct Options {
    pub title: String,
    pub seconds_per_day: f64,
    pub auto_skip: f64,
    pub user_idle: f32,
    pub layout_speed: f32,
    pub show_filenames: bool,
    pub show_dirnames: bool,
    pub show_usernames: bool,
    pub show_legend: bool,
    /// Repository names; with more than one, each is a separate top-level cluster.
    pub repos: Vec<String>,
    /// Frame current activity (rather than the whole estate) during playback.
    pub follow: bool,
    /// Seconds spent zooming out to the whole estate after the last commit.
    pub outro: f32,
    /// Seconds to show a pulsing circle before the first commit builds out.
    pub intro: f32,
    /// With a tempo, commits are released on 16th notes, so the picture shares the music's clock.
    pub bpm: Option<f64>,
    /// Bars over which commits go from landing freely to landing on the grid.
    pub grid_ramp: f32,
}

/// A beat in the soundtrack for the picture to pulse on.
#[derive(Clone, Copy, Debug)]
pub struct Pulse {
    pub time: f32,
    pub strength: f32,
    pub impact: bool,
}

struct User {
    name: String,
    color: Color,
    pos: Vec2,
    vel: Vec2,
    target: Vec2,
    last_active: f32,
    /// Recent commits (+1 each, fading), to pick out the busiest contributors.
    busy: f32,
    /// 0..1, eased: the busiest few are drawn full size and named, the rest as small dots.
    prominence: f32,
}

struct Beam {
    user: usize,
    file: usize,
    start: f32,
    color: Color,
}

/// The camera moves like a critically damped spring on its centre and (log) zoom: it eases
/// into and out of every move, never overshoots, and its speed never jumps.
struct Camera {
    center: Vec2,
    scale: f32,
    /// Manual zoom multiplier from the mouse wheel.
    zoom: f32,
    /// Pan velocity (world units/s) and zoom velocity (natural-log units/s).
    pan_vel: Vec2,
    zoom_vel: f32,
    /// Smoothed target (centre, ln scale), itself eased so the spring is driven gently.
    target: Option<(Vec2, f32)>,
}

/// A summary of changes as they were played, for `--event-log` (used to drive music).
pub struct Played {
    /// Animation time the changes were shown (on the grid when there is a tempo).
    pub at: f32,
    pub time: i64,
    pub author: String,
    pub added: u32,
    pub modified: u32,
    pub deleted: u32,
    /// Most common top-level directory among the changes.
    pub area: String,
    /// Most common file extension among the changes.
    pub ext: String,
}

pub struct Scene {
    /// Filled as changes are played when `log_played` is set; drained by the caller.
    pub played: Vec<Played>,
    pub log_played: bool,
    /// Only advance the clock and history, for working out when commits will be shown.
    pub timing_only: bool,
    /// Kicks and impacts to draw, sorted by time.
    pub pulses: Vec<Pulse>,
    /// Commits waiting for their grid position: (release time, commit).
    pending: VecDeque<(f32, usize)>,
    /// The largest recent commit: (time, centre of its files, size), where impacts radiate from.
    last_big: Option<(f32, Vec2, usize)>,
    opts: Options,
    commits: Vec<Commit>,
    next_commit: usize,
    /// The opening burst of the first repository, as (commit, change) pairs, revealed
    /// gradually after the intro; `building` counts how many are applied so far, and
    /// `build_end` is the first commit after the burst.
    build: Vec<(usize, usize)>,
    building: Option<usize>,
    build_end: usize,
    /// Current position in history (unix seconds).
    sim_time: f64,
    /// Animation clock (seconds of rendered animation).
    now: f32,
    pub paused: bool,
    speed: f64,
    tree: Tree,
    users: Vec<User>,
    user_ids: HashMap<String, usize>,
    beams: Vec<Beam>,
    camera: Camera,
    /// Size of the area being drawn into, in pixels.
    pub view: Vec2,
    /// Toggled with `c` during interactive playback.
    follow_enabled: bool,
    last_activity: Option<(Vec2, Vec2)>,
    /// Repositories (top-level directory ids) the camera currently frames.
    framed: std::collections::HashSet<usize>,
    pub font: Option<Font>,
    /// Created on first draw (it needs the graphics context, which tests don't have).
    backdrop: std::cell::OnceCell<Backdrop>,
    /// File types in the legend, with eased positions so they glide when ranks change.
    legend: Vec<LegendEntry>,
    /// Eased number of legend rows, for centring the list without jumps.
    legend_rows: f32,
    /// Commits per slice of history, for the timeline's activity profile.
    timeline: Vec<u32>,
    finished_at: Option<f32>,
}

impl Scene {
    pub fn new(commits: Vec<Commit>, opts: Options) -> Self {
        let start = commits[0].time as f64;
        let timeline = {
            const BINS: usize = 300;
            let (first, last) = (commits[0].time, commits[commits.len() - 1].time);
            let mut bins = vec![0u32; BINS];
            for c in &commits {
                let t = if last > first { (c.time - first) as f64 / (last - first) as f64 } else { 0.0 };
                bins[((t * BINS as f64) as usize).min(BINS - 1)] += 1;
            }
            bins
        };
        let (build, build_end) = if opts.intro > 0.0 { opening_burst(&commits, opts.repos.len() > 1) } else { (Vec::new(), 0) };
        let building = (!build.is_empty()).then_some(0);
        let mut tree = Tree::new();
        tree.layout_speed = opts.layout_speed;
        tree.multi_repo = opts.repos.len() > 1;
        Scene {
            played: Vec::new(),
            log_played: false,
            timing_only: false,
            pulses: Vec::new(),
            pending: VecDeque::new(),
            last_big: None,
            opts,
            commits,
            next_commit: 0,
            build,
            build_end,
            building,
            sim_time: start,
            now: 0.0,
            paused: false,
            speed: 1.0,
            tree,
            users: Vec::new(),
            user_ids: HashMap::new(),
            beams: Vec::new(),
            camera: Camera {
                center: Vec2::ZERO,
                scale: 1.0,
                zoom: 1.0,
                pan_vel: Vec2::ZERO,
                zoom_vel: 0.0,
                target: None,
            },
            view: vec2(1280.0, 720.0),
            follow_enabled: true,
            last_activity: None,
            framed: std::collections::HashSet::new(),
            font: None,
            backdrop: std::cell::OnceCell::new(),
            legend: Vec::new(),
            legend_rows: 0.0,
            timeline,
            finished_at: None,
        }
    }

    /// Animation seconds elapsed since the last commit was shown, if history has ended.
    pub fn time_since_end(&self) -> Option<f32> {
        self.finished_at.map(|t| self.now - t)
    }

    /// Seconds of animation played so far.
    pub fn now(&self) -> f32 {
        self.now
    }

    /// Camera centre (world) and scale (pixels per world unit).
    pub fn camera_state(&self) -> (Vec2, f32) {
        (self.camera.center, self.camera.scale)
    }

    pub fn commit_count(&self) -> usize {
        self.commits.len()
    }

    /// The current position in history, as a date.
    pub fn date(&self) -> String {
        format_date(self.sim_time as i64)
    }

    /// One-line summary of playback, for the terminal.
    pub fn status(&self) -> String {
        let mut s = format!(
            "{}  commit {}/{} ({:.0}%)  {} files",
            self.date(),
            self.next_commit,
            self.commits.len(),
            self.next_commit as f32 * 100.0 / self.commits.len() as f32,
            self.tree.live_files
        );
        if self.speed != 1.0 {
            s += &format!("  {}x", self.speed);
        }
        if self.paused {
            s += "  [paused]";
        }
        s
    }

    pub fn handle_input(&mut self) {
        if is_key_pressed(KeyCode::Space) {
            self.paused = !self.paused;
        }
        if is_key_pressed(KeyCode::Equal) || is_key_pressed(KeyCode::KpAdd) {
            self.speed = (self.speed * 2.0).min(1024.0);
        }
        if is_key_pressed(KeyCode::Minus) || is_key_pressed(KeyCode::KpSubtract) {
            self.speed = (self.speed / 2.0).max(1.0 / 64.0);
        }
        if is_key_pressed(KeyCode::Right) {
            // Jump ahead to the next commit.
            if let Some(c) = self.commits.get(self.next_commit) {
                self.sim_time = self.sim_time.max(c.time as f64);
            }
        }
        if is_key_pressed(KeyCode::Key0) {
            self.camera.zoom = 1.0;
        }
        if is_key_pressed(KeyCode::C) && self.opts.follow {
            self.follow_enabled = !self.follow_enabled;
            crate::info!("camera: {}", if self.follow_enabled { "following activity" } else { "whole estate" });
        }
        let wheel = mouse_wheel().1;
        if wheel != 0.0 {
            self.camera.zoom = (self.camera.zoom * 1.1f32.powf(wheel.signum())).clamp(0.1, 20.0);
        }
    }

    pub fn update(&mut self, dt: f32) {
        if self.timing_only {
            self.now += dt;
            self.advance_history(dt as f64);
            return;
        }
        if !self.paused {
            self.now += dt;
            self.advance_history(dt as f64);
            self.tree.update(self.now, dt);
            self.update_users(dt);
            let now = self.now;
            self.beams.retain(|b| now - b.start < BEAM_TIME);
            self.update_legend(dt);
        }
        self.update_camera(dt);
    }

    fn advance_history(&mut self, dt: f64) {
        // The intro: hold on a pulsing circle, then build the first commit out gradually.
        if self.now < self.opts.intro {
            return;
        }
        if let Some(done) = self.building {
            let total = self.build.len();
            let t = ((self.now - self.opts.intro) / BUILD_TIME).clamp(0.0, 1.0);
            // Start with a trickle and speed up, so the root appears before its branches.
            let want = ((total as f32 * t * t).ceil() as usize).clamp(1, total);
            for k in done..want {
                let (commit, change) = self.build[k];
                self.sim_time = self.sim_time.max(self.commits[commit].time as f64);
                self.apply_changes(commit, change, change + 1);
            }
            if want < total {
                self.building = Some(want);
                return;
            }
            self.building = None;
            self.next_commit = self.build_end;
        }
        let history_per_second = 86_400.0 / self.opts.seconds_per_day * self.speed;
        // Stop the clock at the last commit.
        let last = self.commits[self.commits.len() - 1].time as f64;
        self.sim_time = (self.sim_time + dt * history_per_second).min(last);
        // Skip quiet stretches so the animation never idles for long.
        if let Some(next) = self.commits.get(self.next_commit) {
            let gap = next.time as f64 - self.sim_time;
            if gap > self.opts.auto_skip * history_per_second {
                verbose!("skipping {:.0} quiet days", gap / 86_400.0);
                self.sim_time = next.time as f64 - 0.25 * history_per_second;
            }
        }
        while let Some(commit) = self.commits.get(self.next_commit) {
            if commit.time as f64 > self.sim_time {
                break;
            }
            let release = self.release_time();
            self.pending.push_back((release, self.next_commit));
            self.next_commit += 1;
        }
        while let Some(&(release, index)) = self.pending.front() {
            if release > self.now + 1e-4 {
                break;
            }
            self.pending.pop_front();
            // Shown at its grid time, which may fall just before this frame.
            let now = self.now;
            self.now = release.max(now - 1.0);
            self.apply_commit(index);
            self.now = now;
        }
        if self.next_commit == self.commits.len() && self.pending.is_empty() && self.finished_at.is_none() {
            self.finished_at = Some(self.now);
        }
    }

    /// When a commit that is due now should be shown: immediately at first, then pulled
    /// towards the next 16th note until, after the ramp, every commit lands on the grid.
    fn release_time(&self) -> f32 {
        let Some(bpm) = self.opts.bpm else { return self.now };
        let step = (60.0 / bpm / 4.0) as f32;
        let start = self.ramp_start();
        let ramp = (self.opts.grid_ramp * 16.0 * step).max(1e-3);
        let q = ((self.now - start) / ramp).clamp(0.0, 1.0);
        let q = q * q * (3.0 - 2.0 * q);
        let grid = (self.now / step - 1e-4).ceil() * step;
        self.now + q * (grid - self.now)
    }

    /// When history starts playing after the intro and build-out; the grid ramp starts here.
    pub fn ramp_start(&self) -> f32 {
        if self.build.is_empty() { self.opts.intro } else { self.opts.intro + BUILD_TIME }
    }

    /// When commits are all on the grid, if there is a tempo.
    pub fn ramp_end(&self) -> Option<f32> {
        self.opts.bpm.map(|bpm| self.ramp_start() + self.opts.grid_ramp * 4.0 * (60.0 / bpm) as f32)
    }

    /// How strongly the current kick is showing, 0 to 1.
    fn kick(&self) -> f32 {
        let i = self.pulses.partition_point(|p| p.time <= self.now);
        self.pulses[..i]
            .iter()
            .rev()
            .filter(|p| !p.impact)
            .take(1)
            .map(|p| p.strength * (-(self.now - p.time) / 0.14).exp())
            .sum()
    }

    fn apply_commit(&mut self, index: usize) {
        let n = self.commits[index].changes.len();
        self.apply_changes(index, 0, n);
    }

    /// Apply changes `from..to` of a commit (a whole commit, or part of the first one while
    /// it builds out after the intro).
    fn apply_changes(&mut self, index: usize, from: usize, to: usize) {
        if from == 0 && to == self.commits[index].changes.len() && crate::report::is_verbose() {
            let c = &self.commits[index];
            let count = |a: Action| c.changes.iter().filter(|ch| ch.action == a).count();
            verbose!(
                "{}  {}: {} added, {} modified, {} deleted  (e.g. {})",
                format_date(c.time),
                c.author,
                count(Action::Add),
                count(Action::Modify),
                count(Action::Delete),
                c.changes[0].path
            );
        }
        if self.log_played {
            self.played.push(summarise(&self.commits[index], from, to, self.now));
        }
        if self.timing_only {
            return;
        }
        let now = self.now;
        let author = self.commits[index].author.clone();
        let user = match self.user_ids.get(&author) {
            Some(&u) => u,
            None => {
                let u = self.users.len();
                // Placed properly below, once we know where their work is.
                let pos = self.camera.center;
                self.users.push(User {
                    color: string_color(&author),
                    name: author.clone(),
                    pos,
                    vel: Vec2::ZERO,
                    target: pos,
                    last_active: f32::NEG_INFINITY,
                    busy: 0.0,
                    prominence: 0.0,
                });
                self.user_ids.insert(author, u);
                u
            }
        };

        let mut sum = Vec2::ZERO;
        let mut count = 0usize;
        if self.tree.live_files == 0 && self.next_commit == 0 {
            // The very first files: start the camera on them rather than swooping over.
            self.camera.target = None;
        }
        let mut touched = Vec::with_capacity(to - from);
        self.tree.hint_new_repos(self.commits[index].changes[from..].iter().map(|c| c.path.as_str()));
        for i in from..to {
            let change = &self.commits[index].changes[i];
            let (file, color) = match change.action {
                Action::Add | Action::Modify => {
                    let color = if change.action == Action::Add { ADD } else { MODIFY };
                    (self.tree.touch_file(&change.path, now, color), color)
                }
                Action::Delete => {
                    let Some(id) = self.tree.file_id(&change.path) else { continue };
                    // Begin the fade as the beam arrives.
                    self.tree.delete_file(id, now + BEAM_TIME * 0.5, DELETE);
                    (id, DELETE)
                }
            };
            sum += self.tree.files[file].pos;
            count += 1;
            touched.push(file);
            if i - from < MAX_BEAMS_PER_COMMIT {
                self.beams.push(Beam { user, file, start: now, color });
            }
        }
        self.tree.record_commit(&touched);
        if count > 0 {
            let fresh = self.last_big.is_none_or(|(t, _, n)| self.now - t > 0.5 || count >= n);
            if fresh {
                self.last_big = Some((self.now, sum / count as f32, count));
            }
        }
        let scale = self.camera.scale;
        let idle_limit = self.user_idle() + 0.5;
        let u = &mut self.users[user];
        if count > 0 {
            u.target = sum / count as f32;
        }
        if self.now - u.last_active > idle_limit {
            // New or returning contributors fade in a short distance from their work.
            let angle = (user as f32 * 2.399_963).rem_euclid(std::f32::consts::TAU);
            u.pos = u.target + Vec2::from_angle(angle) * (160.0 / scale);
            u.vel = Vec2::ZERO;
        }
        u.last_active = now;
        u.busy += 1.0;
    }

    fn update_users(&mut self, dt: f32) {
        // Only the busiest few visible contributors are drawn prominently, so a crowd of
        // occasional contributors doesn't bury the work. Prominence eases, so nobody pops.
        let fade = (-dt / 6.0).exp();
        let mut ranked: Vec<(usize, f32)> = Vec::new();
        for (i, u) in self.users.iter_mut().enumerate() {
            u.busy *= fade;
            ranked.push((i, u.busy));
        }
        ranked.retain(|&(i, _)| self.user_alpha(&self.users[i]) > 0.0);
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        let ease = 1.0 - (-2.0 * dt).exp();
        for (rank, &(i, _)) in ranked.iter().enumerate() {
            let target = if rank < PROMINENT_USERS { 1.0 } else { 0.0 };
            let u = &mut self.users[i];
            u.prominence += (target - u.prominence) * ease;
        }

        // Spacing is in screen pixels so it looks the same at any zoom level.
        let px = 1.0 / self.camera.scale;
        let hover = 45.0 * px;
        let spacing = 36.0 * px;
        let visible: Vec<usize> = (0..self.users.len()).filter(|&i| self.user_alpha(&self.users[i]) > 0.0).collect();
        for &i in &visible {
            // Critically damped spring towards a point just short of the work, so beams show.
            let u = &self.users[i];
            let to_target = u.target - u.pos;
            let dist = to_target.length();
            let mut force = if dist > hover { to_target / dist * (dist - hover) * 25.0 } else { Vec2::ZERO };
            force -= u.vel * 10.0;
            for &j in &visible {
                let d = u.pos - self.users[j].pos;
                let l = d.length();
                if i != j && l < spacing {
                    let dir = if l > 0.001 { d / l } else { Vec2::from_angle(i as f32) };
                    force += dir * (spacing - l) * 60.0;
                }
            }
            let u = &mut self.users[i];
            // A screen-relative speed limit, so trips between repositories are visible.
            u.vel = (u.vel + force * dt).clamp_length_max(700.0 * px);
            u.pos += u.vel * dt;
        }
    }

    /// Animation seconds a contributor stays visible after their last commit: `--user-idle`,
    /// but no more than 30 days of history (at least 1 s, so names stay readable).
    fn user_idle(&self) -> f32 {
        let month = (30.0 * self.opts.seconds_per_day / self.speed) as f32;
        month.clamp(1.0, self.opts.user_idle.max(1.0))
    }

    fn user_alpha(&self, u: &User) -> f32 {
        let idle = self.now - u.last_active;
        1.0 - ((idle - self.user_idle()) / 0.5).clamp(0.0, 1.0)
    }

    /// The box around the whole estate: every directory, plus repository halos and names.
    fn overview_bounds(&self) -> Option<(Vec2, Vec2)> {
        let mut min = Vec2::splat(f32::INFINITY);
        let mut max = Vec2::splat(f32::NEG_INFINITY);
        for d in self.tree.dirs.iter().filter(|d| d.alive) {
            let r = Vec2::splat(d.radius());
            min = min.min(d.pos - r);
            max = max.max(d.pos + r);
        }
        for c in self.tree.clusters() {
            let r = c.radius + HALO_MARGIN;
            let label = (REPO_LABEL_SIZE + 12.0) / self.camera.scale;
            min = min.min(c.centre - vec2(r, r + label));
            max = max.max(c.centre + Vec2::splat(r));
        }
        (min.x <= max.x).then_some((min, max))
    }

    /// The box around current work. With several repositories, it is every repository with
    /// recent activity, whole (halo and name included), plus padding. A repository joins with
    /// a commit or two and leaves only once it has been quiet for a while. With one
    /// repository, it is the recently changed files: each counts with a weight that fades
    /// over a few seconds, and the box is their weighted centre plus a couple of standard
    /// deviations.
    fn activity_bounds(&mut self) -> Option<(Vec2, Vec2)> {
        if self.tree.multi_repo {
            let clusters = self.tree.clusters();
            let framed = &mut self.framed;
            framed.retain(|top| {
                clusters.iter().any(|c| c.top == *top && (c.recent > LEAVE_RECENT || c.activity > LEAVE_ACTIVITY))
            });
            for c in clusters.iter().filter(|c| c.recent > RECENT_COMMITS || c.activity > ACTIVE_CLUSTER) {
                framed.insert(c.top);
            }
            let label = (REPO_LABEL_SIZE + 12.0) / self.camera.scale;
            let mut min = Vec2::splat(f32::INFINITY);
            let mut max = Vec2::splat(f32::NEG_INFINITY);
            for c in clusters.iter().filter(|c| framed.contains(&c.top)) {
                let r = c.radius + HALO_MARGIN;
                min = min.min(c.centre - vec2(r, r + label));
                max = max.max(c.centre + Vec2::splat(r));
            }
            // Padding around the repositories, which also absorbs the camera's deliberate
            // lag while clusters grow and move.
            let pad = (max - min) * 0.06;
            return (min.x <= max.x).then_some((min - pad, max + pad));
        }
        const FADE: f32 = 3.0; // seconds for a change's weight to fall to ~37%
        let mut total = 0.0;
        let mut sum = Vec2::ZERO;
        let mut sum_sq = Vec2::ZERO;
        for f in self.tree.files.iter().filter(|f| f.alive) {
            let w = (-(self.now - f.last_touch) / FADE).exp();
            if w > 0.01 {
                total += w;
                sum += f.pos * w;
                sum_sq += f.pos * f.pos * w;
            }
        }
        if total < 0.05 {
            return None;
        }
        let mean = sum / total;
        let spread = (sum_sq / total - mean * mean).max(Vec2::ZERO);
        let std = vec2(spread.x.sqrt(), spread.y.sqrt());
        // Never zoom in tighter than a few directories' worth, or labels crowd the screen.
        let half = (std * 2.0 + Vec2::splat(60.0)).max(Vec2::splat(FOLLOW_MIN_SIZE * 0.5));
        Some((mean - half, mean + half))
    }

    /// Camera centre and scale that fit a box on screen, leaving room for the header/footer.
    fn fit(&self, (min, max): (Vec2, Vec2)) -> (Vec2, f32) {
        let margin = Vec2::splat(60.0);
        let size = (max - min + margin * 2.0).max(Vec2::splat(200.0));
        let scale = (self.view.x / size.x).min((self.view.y - HEADER - FOOTER) / size.y).min(2.5);
        ((min + max) * 0.5, scale)
    }

    /// Where the following camera looks: framing exactly the active work, but never wider
    /// than the whole estate.
    fn follow_view(&self, active: (Vec2, Vec2), overview: Option<(Vec2, Vec2)>) -> (Vec2, f32) {
        let (centre, scale) = self.fit(active);
        match overview.map(|o| self.fit(o)) {
            Some((overview_centre, overview_scale)) if overview_scale >= scale => (overview_centre, overview_scale),
            _ => (centre, scale),
        }
    }

    fn update_camera(&mut self, dt: f32) {
        let overview = self.overview_bounds();
        let follow = self.opts.follow && self.follow_enabled;
        let active = if follow { self.activity_bounds().or(self.last_activity) } else { None };
        if active.is_some() {
            // Remember the last activity, so the view holds still between commits.
            self.last_activity = active;
        }
        let (mut centre, scale) = match (active, overview) {
            (Some(active), _) => self.follow_view(active, overview),
            (None, Some(overview)) => self.fit(overview),
            (None, None) => return,
        };
        let mut scale = scale;
        // While the opening burst builds out, frame the size it is about to reach, so the
        // camera is not left chasing a cluster that grows faster than it may zoom out.
        if !self.build.is_empty() && self.now < self.opts.intro + BUILD_TIME + 3.0 {
            let files: std::collections::HashSet<&str> =
                self.build.iter().map(|&(c, ch)| self.commits[c].changes[ch].path.as_str()).collect();
            let r = 40.0 + 2.0 * crate::tree::FILE_SPACING * (files.len() as f32).sqrt() + HALO_MARGIN;
            let label = (REPO_LABEL_SIZE + 12.0) / self.camera.scale.max(0.05);
            let c = self.tree.clusters().first().map_or(Vec2::ZERO, |c| c.centre);
            let (box_centre, box_scale) = self.fit((c - vec2(r, r + label), c + Vec2::splat(r)));
            if box_scale < scale {
                scale = box_scale;
                centre = box_centre;
            }
        }
        let mut log_scale = scale.ln();

        // After the last commit, blend the target slowly out to the whole estate. The spring
        // below carries the camera there without any jolt where the outro begins.
        if let (Some(since), Some(overview)) = (self.time_since_end(), overview) {
            let (end_centre, end_scale) = self.fit(overview);
            let t = (since / self.opts.outro.max(0.01)).clamp(0.0, 1.0);
            let t = t * t * (3.0 - 2.0 * t); // ease in and out
            centre = centre.lerp(end_centre, t);
            log_scale += (end_scale.ln() - log_scale) * t;
        }
        log_scale += self.camera.zoom.ln();

        let cam = &mut self.camera;
        // First frame: start on target rather than swooping in from the origin.
        let (target_centre, target_log) = cam.target.get_or_insert_with(|| {
            cam.center = centre;
            cam.scale = log_scale.exp();
            (centre, log_scale)
        });
        // Ease the target itself, so sudden changes in activity reach the spring gradually.
        let ease = |rate: f32| 1.0 - (-rate * dt).exp();
        *target_centre += (centre - *target_centre) * ease(WIDEN_RATE);
        let rate = if log_scale < *target_log { WIDEN_RATE } else { CLOSE_IN_RATE };
        *target_log += (log_scale - *target_log) * ease(rate);
        let (target_centre, target_log) = (*target_centre, *target_log);

        // Critically damped springs (natural frequency in rad/s; lower is lazier).
        const PAN_FREQ: f32 = 1.1;
        const ZOOM_FREQ: f32 = 0.9;
        // Speed limits: a fraction of the screen width per second, and doublings per second.
        const MAX_PAN: f32 = 0.35;
        const MAX_ZOOM: f32 = 0.45 * std::f32::consts::LN_2;
        let accel = (target_centre - cam.center) * PAN_FREQ * PAN_FREQ - cam.pan_vel * 2.0 * PAN_FREQ;
        cam.pan_vel = (cam.pan_vel + accel * dt).clamp_length_max(MAX_PAN * self.view.x / cam.scale);
        cam.center += cam.pan_vel * dt;
        let log = cam.scale.ln();
        let accel = (target_log - log) * ZOOM_FREQ * ZOOM_FREQ - cam.zoom_vel * 2.0 * ZOOM_FREQ;
        cam.zoom_vel = (cam.zoom_vel + accel * dt).clamp(-MAX_ZOOM, MAX_ZOOM);
        cam.scale = (log + cam.zoom_vel * dt).exp();
    }

    fn to_screen(&self, p: Vec2) -> Vec2 {
        // The camera centre maps to the middle of the area between the header and footer.
        let middle = vec2(self.view.x * 0.5, (HEADER + self.view.y - FOOTER) * 0.5);
        (p - self.camera.center) * self.camera.scale + middle
    }

    pub fn draw(&self) {
        let backdrop = self.backdrop.get_or_init(Backdrop::new);
        let kick = self.kick();
        backdrop.draw(self.view, self.now, -self.camera.center * 0.02, kick);
        let scale = self.camera.scale;
        let tree = &self.tree;

        if tree.multi_repo {
            self.draw_repo_halos();
        }
        self.draw_intro();

        // Branches (the links from repositories to the invisible hub are not drawn).
        let edge_width = (1.5 * scale).clamp(1.0, 3.0);
        for d in tree.dirs.iter().filter(|d| d.alive) {
            if let Some(p) = d.parent {
                if tree.multi_repo && p == 0 {
                    continue;
                }
                let a = self.to_screen(d.pos);
                let b = self.to_screen(tree.dirs[p].pos);
                draw_line(a.x, a.y, b.x, b.y, edge_width, with_alpha(EDGE, EDGE.a + 0.25 * kick));
            }
        }

        // Files: coloured by extension, flashing the action colour when touched.
        let file_r = (FILE_RADIUS * scale).max(1.2) * (1.0 + 0.35 * kick);
        for f in tree.files.iter().filter(|f| f.alive) {
            let p = self.to_screen(f.pos);
            let age = self.now - f.last_touch;
            let mut color = mix(f.color, f.touch_color, 1.0 - age / 1.5);
            let mut r = file_r * (1.0 + 0.8 * (1.0 - age / 0.6).clamp(0.0, 1.0));
            if let Some(t) = f.removing_at {
                let fade = ((self.now - t) / FADE_TIME).clamp(0.0, 1.0);
                color = with_alpha(color, 1.0 - fade);
                r *= 1.0 - 0.5 * fade;
            }
            draw_circle(p.x, p.y, r, color);
        }

        // Glow around recent changes, with a minimum on-screen size, so work stays visible
        // when zoomed out far enough that individual files are specks.
        for f in tree.files.iter().filter(|f| f.alive && self.now - f.last_touch < GLOW_TIME) {
            let fade = 1.0 - (self.now - f.last_touch) / GLOW_TIME;
            let p = self.to_screen(f.pos);
            let r = (file_r * 3.0).max(7.0) * (0.6 + 0.4 * fade);
            draw_circle(p.x, p.y, r, with_alpha(f.touch_color, 0.28 * fade));
            draw_circle(p.x, p.y, r * 0.45, with_alpha(f.touch_color, 0.55 * fade));
        }

        // Beams from contributors to the files they are changing.
        for b in &self.beams {
            let u = &self.users[b.user];
            let f = &tree.files[b.file];
            let t = (self.now - b.start) / BEAM_TIME;
            let a = self.to_screen(u.pos);
            let z = self.to_screen(f.pos);
            draw_line(a.x, a.y, z.x, z.y, 1.5, with_alpha(b.color, 0.7 * (1.0 - t)));
        }

        // Name labels for recent changes, limited to the most recent few so busy areas
        // don't turn into a wall of text. File names are skipped entirely when zoomed out so
        // far that files are specks.
        if self.opts.show_dirnames {
            // Repository roots are labelled by their halo instead.
            let skip = |d: &&crate::tree::Dir| d.parent.is_none() || (tree.multi_repo && d.parent == Some(0));
            let mut recent: Vec<&crate::tree::Dir> = tree
                .dirs
                .iter()
                .filter(|d| d.alive && !skip(d) && self.now - d.last_touch < LABEL_TIME + 1.5)
                .collect();
            recent.sort_by(|a, b| b.last_touch.total_cmp(&a.last_touch));
            for d in recent.into_iter().take(MAX_DIR_LABELS) {
                let age = self.now - d.last_touch;
                let alpha = 1.0 - ((age - LABEL_TIME) / 1.5).clamp(0.0, 1.0);
                let p = self.to_screen(d.pos);
                self.label(&d.name, p + vec2(0.0, -(d.radius() * scale) - 4.0), 15.0, with_alpha(WHITE, 0.8 * alpha));
            }
        }

        if self.opts.show_filenames && FILE_RADIUS * scale >= 1.5 {
            let mut recent: Vec<&crate::tree::File> =
                tree.files.iter().filter(|f| f.alive && self.now - f.last_touch < LABEL_TIME).collect();
            recent.sort_by(|a, b| b.last_touch.total_cmp(&a.last_touch));
            for f in recent.into_iter().take(MAX_FILE_LABELS) {
                let age = self.now - f.last_touch;
                let p = self.to_screen(f.pos);
                let alpha = (1.0 - age / LABEL_TIME) * 0.9;
                self.text(&f.name, p.x + file_r + 3.0, p.y + 4.0, 13.0, with_alpha(f.color, alpha));
            }
        }

        for u in &self.users {
            let alpha = self.user_alpha(u);
            if alpha <= 0.0 {
                continue;
            }
            let p = self.to_screen(u.pos);
            let k = u.prominence;
            let radius = 4.0 + 5.0 * k;
            let alpha = alpha * (0.45 + 0.55 * k);
            circle(p.x, p.y, radius, with_alpha(u.color, alpha));
            ring(p.x, p.y, radius, 1.0 + 0.5 * k, with_alpha(WHITE, alpha * 0.8));
            if self.opts.show_usernames && k > 0.05 {
                self.label(&u.name, p + vec2(0.0, -radius - 6.0), 17.0, with_alpha(WHITE, alpha * k));
            }
        }

        self.draw_impacts();
        self.draw_hud();
    }

    /// A shockwave from the biggest recent commit on each impact in the soundtrack.
    fn draw_impacts(&self) {
        const LIFE: f32 = 1.2;
        let i = self.pulses.partition_point(|p| p.time <= self.now);
        let Some(p) = self.pulses[..i].iter().rev().find(|p| p.impact) else { return };
        let t = (self.now - p.time) / LIFE;
        if t >= 1.0 {
            return;
        }
        let centre = match self.last_big {
            Some((at, pos, _)) if (at - p.time).abs() < 0.5 => self.to_screen(pos),
            _ => self.to_screen(self.camera.center),
        };
        let ease = 1.0 - (1.0 - t).powi(3);
        let r = 20.0 + ease * self.view.y * 0.6;
        let alpha = p.strength * (1.0 - t);
        ring(centre.x, centre.y, r, 3.0 * (1.0 - t) + 1.0, with_alpha(WHITE, 0.55 * alpha));
        ring(centre.x, centre.y, r * 0.8, 1.5, with_alpha(WHITE, 0.25 * alpha));
        let flash = p.strength * (-(self.now - p.time) / 0.12).exp();
        draw_rectangle(0.0, 0.0, self.view.x, self.view.y, with_alpha(WHITE, 0.07 * flash));
    }

    /// A soft disc behind each repository's cluster, labelled with its name.
    /// Before the first commit: a softly pulsing circle where the first repository will grow,
    /// fading out as it builds.
    fn draw_intro(&self) {
        if self.opts.intro <= 0.0 {
            return;
        }
        let fade = 1.0 - ((self.now - self.opts.intro) / (BUILD_TIME * 0.8)).clamp(0.0, 1.0);
        if fade <= 0.0 {
            return;
        }
        // Fade in over the first half second.
        let alpha = fade * (self.now / 0.5).clamp(0.0, 1.0);
        let first = &self.commits[0].changes[0].path;
        let name = if self.tree.multi_repo {
            first.split('/').next().unwrap_or(first).to_string()
        } else {
            self.opts.repos.first().cloned().unwrap_or_default()
        };
        let color = string_color(&name);
        let centre = match self.tree.dirs.get(if self.tree.multi_repo { 1 } else { 0 }) {
            Some(d) if d.alive => self.to_screen(d.pos),
            _ => vec2(self.view.x * 0.5, (HEADER + self.view.y - FOOTER) * 0.5),
        };
        let rate = self.opts.bpm.map_or(0.8, |bpm| (bpm / 120.0) as f32);
        let phase = (self.now * rate).fract();
        // Largest on the beat, as the ripple leaves.
        let breathe = 0.5 + 0.5 * (self.now * rate * std::f32::consts::TAU).cos();
        let r = 26.0 + 6.0 * breathe;
        circle(centre.x, centre.y, r, with_alpha(color, (0.12 + 0.1 * breathe) * alpha));
        ring(centre.x, centre.y, r, 2.0, with_alpha(color, 0.7 * alpha));
        // A ripple spreading out from the circle on each beat.
        let ripple = r + 40.0 * phase;
        ring(centre.x, centre.y, ripple, 1.5, with_alpha(color, 0.5 * (1.0 - phase) * alpha));
        // Once the repository exists its halo carries the name.
        if self.opts.show_dirnames && !name.is_empty() && self.tree.live_files == 0 {
            self.label(&name, centre - vec2(0.0, r + 14.0), REPO_LABEL_SIZE, with_alpha(color, 0.9 * alpha));
        }
    }

    fn draw_repo_halos(&self) {
        for c in self.tree.clusters() {
            let centre = self.to_screen(c.centre);
            let radius = (c.radius + HALO_MARGIN) * self.camera.scale;
            let name = &self.tree.dirs[c.top].name;
            let color = string_color(name);
            let active = (1.0 - (self.now - c.last_touch) / 3.0).clamp(0.0, 1.0);
            circle(centre.x, centre.y, radius, with_alpha(color, 0.05 + 0.03 * active));
            ring(centre.x, centre.y, radius, 1.5, with_alpha(color, 0.25 + 0.3 * active));
            // Smaller repositories get smaller names, so neighbours' names don't collide.
            let size = (radius * 0.3).clamp(13.0, REPO_LABEL_SIZE);
            self.label(name, centre - vec2(0.0, radius + 6.0), size, with_alpha(color, 0.9));
        }
    }

    fn draw_hud(&self) {
        let w = self.view.x;
        if !self.opts.title.is_empty() {
            self.text(&self.opts.title, 16.0, 30.0, 26.0, with_alpha(WHITE, 0.85));
        }
        let mut status = format!("{} files  ·  {} contributors", self.tree.live_files, self.users.len());
        if self.opts.repos.len() > 1 {
            status = format!("{} repositories  ·  {status}", self.opts.repos.len());
        }
        if self.speed != 1.0 {
            status += &format!("  ·  {}x", self.speed);
        }
        if self.paused {
            status += "  ·  paused";
        }
        let dims = self.measure(&status, 18.0);
        self.text(&status, w - dims.width - 16.0, 28.0, 18.0, with_alpha(WHITE, 0.6));
        self.draw_timeline();
        if self.opts.show_legend {
            self.draw_legend();
        }
    }

    /// A timeline across the bottom: the history's activity profile, year marks, and a
    /// pointer with the current date moving from left to right.
    fn draw_timeline(&self) {
        let (w, h) = (self.view.x, self.view.y);
        let (x0, x1) = (40.0, w - 40.0);
        let base = h - 26.0;
        let first = self.commits[0].time;
        let last = self.commits[self.commits.len() - 1].time;
        let span = (last - first).max(1) as f64;
        let x_of = |t: f64| x0 + (x1 - x0) * ((t - first as f64) / span).clamp(0.0, 1.0) as f32;
        let now_x = x_of(self.sim_time);

        // Activity profile: commits per slice, square-rooted so quiet years still show.
        let peak = self.timeline.iter().copied().max().unwrap_or(1).max(1) as f32;
        let bin_w = (x1 - x0) / self.timeline.len() as f32;
        for (i, &n) in self.timeline.iter().enumerate() {
            if n == 0 {
                continue;
            }
            let x = x0 + i as f32 * bin_w;
            let height = 3.0 + 17.0 * (n as f32 / peak).sqrt();
            let past = x + bin_w <= now_x;
            let color = if past { with_alpha(EDGE, 0.45) } else { with_alpha(WHITE, 0.10) };
            draw_rectangle(x, base - height, (bin_w - 1.0).max(1.0), height, color);
        }
        draw_line(x0, base, x1, base, 1.0, with_alpha(WHITE, 0.25));
        draw_line(x0, base, now_x, base, 2.0, with_alpha(EDGE, 0.9));

        // Year marks, thinned out so their labels never crowd.
        let (y_first, y_last) = (year_of(first), year_of(last));
        let px_per_year = (x1 - x0) * (365.25 * 86_400.0 / span) as f32;
        let step = [1, 2, 5, 10, 20, 50].into_iter().find(|&s| px_per_year * s as f32 >= 60.0).unwrap_or(100);
        for y in (y_first + 1)..=y_last {
            let t = year_start(y) as f64;
            let x = x_of(t);
            let major = y % step == 0;
            draw_line(x, base, x, base + if major { 6.0 } else { 3.0 }, 1.0, with_alpha(WHITE, 0.3));
            if major {
                self.label(&y.to_string(), vec2(x, base + 19.0), 13.0, with_alpha(WHITE, 0.45));
            }
        }

        // The pointer, with the date above it (kept on screen near the ends).
        draw_line(now_x, base - 24.0, now_x, base + 4.0, 1.5, with_alpha(WHITE, 0.85));
        circle(now_x, base, 4.0, WHITE);
        let date = self.date();
        let half = self.measure(&date, 20.0).width * 0.5;
        let lx = now_x.clamp(half + 8.0, w - half - 8.0);
        self.label(&date, vec2(lx, base - 30.0), 20.0, WHITE);
    }

    /// Recount file types and ease the legend towards the new ranking.
    fn update_legend(&mut self, dt: f32) {
        if !self.opts.show_legend {
            return;
        }
        let mut counts: HashMap<&str, (usize, Color)> = HashMap::new();
        for f in self.tree.files.iter().filter(|f| f.alive && f.removing_at.is_none()) {
            counts.entry(&f.ext).or_insert((0, f.color)).0 += 1;
        }
        let mut ranked: Vec<(&str, (usize, Color))> = counts.into_iter().collect();
        ranked.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(b.0)));
        ranked.truncate(LEGEND_SIZE);
        for e in &mut self.legend {
            e.ranked = false;
        }
        for (rank, (ext, (count, color))) in ranked.into_iter().enumerate() {
            let entry = match self.legend.iter().position(|e| e.ext == ext) {
                Some(i) => &mut self.legend[i],
                None => {
                    // New entries fade in at their rank.
                    self.legend.push(LegendEntry {
                        ext: ext.to_string(),
                        color,
                        count,
                        shown: count as f32,
                        row: rank as f32,
                        alpha: 0.0,
                        ranked: true,
                    });
                    self.legend.last_mut().unwrap()
                }
            };
            entry.count = count;
            entry.color = color;
            entry.ranked = true;
            let target = rank as f32;
            // Glide to the new rank over about half a second.
            entry.row += (target - entry.row) * (1.0 - (-5.0 * dt).exp());
        }
        let fade = 1.0 - (-4.0 * dt).exp();
        for e in &mut self.legend {
            e.alpha += (if e.ranked { 1.0 } else { 0.0 } - e.alpha) * fade;
            e.shown += (e.count as f32 - e.shown) * (1.0 - (-6.0 * dt).exp());
        }
        self.legend.retain(|e| e.ranked || e.alpha > 0.01);
        let rows = self.legend.iter().filter(|e| e.ranked).count() as f32;
        self.legend_rows += (rows - self.legend_rows) * fade;
    }

    /// The file-type legend, centred vertically on the left, with a faint bar per type
    /// showing its share.
    fn draw_legend(&self) {
        let middle = (HEADER + self.view.y - FOOTER) * 0.5;
        let top = middle - self.legend_rows * LEGEND_ROW * 0.5;
        let most = self.legend.iter().map(|e| e.shown).fold(1.0, f32::max);
        for e in &self.legend {
            let y = top + e.row * LEGEND_ROW;
            let a = e.alpha;
            let bar = 90.0 * (e.shown / most).sqrt();
            draw_rectangle(16.0, y - 7.0, bar, 14.0, with_alpha(e.color, 0.10 * a));
            draw_rectangle(16.0, y - 5.0, 10.0, 10.0, with_alpha(e.color, 0.9 * a));
            let label = if e.ext.is_empty() { "(none)".to_string() } else { format!(".{}", e.ext) };
            self.text(&label, 32.0, y + 5.0, 16.0, with_alpha(WHITE, 0.75 * a));
            let n = format!("{}", e.shown.round() as usize);
            let nw = self.measure(&n, 15.0).width;
            self.text(&n, 150.0 - nw, y + 5.0, 15.0, with_alpha(WHITE, 0.5 * a));
        }
    }
}

/// One file type in the legend.
struct LegendEntry {
    ext: String,
    color: Color,
    count: usize,
    /// Count as displayed, easing towards `count`.
    shown: f32,
    /// Row position, easing towards the entry's rank.
    row: f32,
    /// Fades in when the type enters the list and out when it leaves.
    alpha: f32,
    ranked: bool,
}

/// How many file types the legend lists.
const LEGEND_SIZE: usize = 18;
const LEGEND_ROW: f32 = 21.0;

/// Smooth circles: macroquad's own use a fixed 20 segments, which look jagged when large.
fn sides(r: f32) -> u8 {
    (r * 0.7).clamp(24.0, 200.0) as u8
}

fn circle(x: f32, y: f32, r: f32, color: Color) {
    if r < 10.0 {
        draw_circle(x, y, r, color);
    } else {
        draw_poly(x, y, sides(r), r, 0.0, color);
    }
}

fn ring(x: f32, y: f32, r: f32, thickness: f32, color: Color) {
    draw_poly_lines(x, y, sides(r), r, 0.0, thickness, color);
}

/// Text drawing with the optional TTF font (macroquad's built-in font is ASCII-only).
impl Scene {
    fn text(&self, text: &str, x: f32, y: f32, size: f32, color: Color) {
        let params = TextParams { font: self.font.as_ref(), font_size: size as u16, color, ..Default::default() };
        draw_text_ex(text, x, y, params);
    }

    fn measure(&self, text: &str, size: f32) -> TextDimensions {
        measure_text(text, self.font.as_ref(), size as u16, 1.0)
    }

    /// Draw text horizontally centred on `p`.
    fn label(&self, text: &str, p: Vec2, size: f32, color: Color) {
        let width = self.measure(text, size).width;
        self.text(text, p.x - width * 0.5, p.y, size, color);
    }
}

/// Summarise changes `from..to` of a commit for the event log.
fn summarise(commit: &Commit, from: usize, to: usize, at: f32) -> Played {
    fn most_common<'a>(items: impl Iterator<Item = &'a str>) -> String {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for item in items {
            *counts.entry(item).or_default() += 1;
        }
        // Ties break by name so the log is reproducible.
        counts.into_iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0))).map(|(k, _)| k.to_string()).unwrap_or_default()
    }
    let changes = &commit.changes[from..to];
    let count = |a: Action| changes.iter().filter(|c| c.action == a).count() as u32;
    let area = most_common(changes.iter().map(|c| c.path.split_once('/').map_or(".", |(top, _)| top)));
    let ext = most_common(changes.iter().map(|c| {
        let name = c.path.rsplit('/').next().unwrap_or("");
        name.rsplit_once('.').map_or("", |(stem, ext)| if stem.is_empty() { "" } else { ext })
    }));
    Played {
        at,
        time: commit.time,
        author: commit.author.clone(),
        added: count(Action::Add),
        modified: count(Action::Modify),
        deleted: count(Action::Delete),
        area,
        ext: ext.to_lowercase(),
    }
}

/// The opening burst the intro builds out: the first repository's first commits, up to about
/// 60 changes, within 90 days of the start. Returned as (commit, change) pairs, shallow paths
/// first (deletions last), plus the index of the first commit after the burst.
fn opening_burst(commits: &[Commit], multi_repo: bool) -> (Vec<(usize, usize)>, usize) {
    const MAX_CHANGES: usize = 60;
    const MAX_DAYS: i64 = 90;
    let repo = |path: &str| if multi_repo { path.split('/').next().unwrap_or("").to_string() } else { String::new() };
    let first_repo = repo(&commits[0].changes[0].path);
    let mut pairs = Vec::new();
    let mut end = 0;
    for (i, c) in commits.iter().enumerate() {
        let same_repo = c.changes.iter().all(|ch| repo(&ch.path) == first_repo);
        let in_time = c.time - commits[0].time <= MAX_DAYS * 86_400;
        if i > 0 && (pairs.len() >= MAX_CHANGES || !same_repo || !in_time) {
            break;
        }
        pairs.extend((0..c.changes.len()).map(|ch| (i, ch)));
        end = i + 1;
    }
    let depth = |p: &str| p.matches('/').count();
    pairs.sort_by(|&(a, x), &(b, y)| {
        let (p, q) = (&commits[a].changes[x], &commits[b].changes[y]);
        (p.action == Action::Delete)
            .cmp(&(q.action == Action::Delete))
            .then(depth(&p.path).cmp(&depth(&q.path)))
            .then_with(|| p.path.cmp(&q.path))
            .then((a, x).cmp(&(b, y)))
    });
    (pairs, end)
}

#[cfg(test)]
mod playback {
    //! Opt-in measurement of multi-repository behaviour through the real scene (clock, layout
    //! and camera), without a window:
    //! `SEVOLVE_PLAYBACK=repo,repo[,...] cargo test --release playback -- --ignored --nocapture`
    //! (`SEVOLVE_SPD` sets seconds per day; default 0.03).
    use super::*;

    #[test]
    #[ignore]
    fn playback_metrics() {
        let Ok(list) = std::env::var("SEVOLVE_PLAYBACK") else { return };
        let paths: Vec<std::path::PathBuf> = list.split(',').map(Into::into).collect();
        let (commits, repos) = crate::log::load_many(&paths).unwrap();
        let spd: f64 = std::env::var("SEVOLVE_SPD").ok().and_then(|v| v.parse().ok()).unwrap_or(0.03);
        let big: Vec<i64> = commits.iter().filter(|c| c.changes.len() >= 100).map(|c| c.time).collect();
        let opts = Options {
            title: String::new(),
            seconds_per_day: spd,
            auto_skip: 1.0,
            user_idle: 3.0,
            layout_speed: 1.0,
            show_filenames: false,
            show_dirnames: false,
            show_usernames: false,
            show_legend: false,
            repos,
            follow: true,
            outro: 8.0,
            intro: 0.0,
            bpm: None,
            grid_ramp: 16.0,
        };
        let mut scene = Scene::new(commits, opts);
        scene.view = vec2(960.0, 540.0);
        let dt = 1.0 / 60.0;
        let (mut outward, mut gaps) = (Vec::new(), Vec::new());
        let (mut overlap_frames, mut worst_overlap, mut frames) = (0, 0.0f32, 0);
        let (mut changes, mut missed) = (0usize, 0usize);
        let mut depth = Vec::new(); // doublings zoomed in beyond the whole-estate view
        let mut room = Vec::new(); // doublings the active framing is tighter than the overview
        let mut framed_counts = Vec::new();
        // Compactness: estate radius over the radius of a circle with the clusters' total
        // area (1 = perfectly packed disc), and the mean gap to each cluster's nearest neighbour.
        let (mut spread, mut neighbour_gap, mut overview_scale) = (Vec::new(), Vec::new(), Vec::new());
        let mut zoom: Vec<f32> = Vec::new(); // log2 scale per frame
        let mut big_frames = Vec::new(); // frames at which a big commit landed
        let mut seen: std::collections::HashSet<usize> = std::collections::HashSet::new();
        let mut spawn_frames = Vec::new(); // frames at which a new repository appeared
        let mut spawn_gaps = Vec::new(); // its distance from the nearest other repository
        let mut spawn_info: Vec<(usize, usize)> = Vec::new(); // (top dir, frame) for debugging
        let mut active_prev: Vec<usize> = Vec::new();
        let mut set_changes = 0;
        let mut prev_centres: HashMap<usize, Vec2> = HashMap::new();
        let mut next_big = 0;
        while scene.time_since_end().is_none_or(|t| t < 1.0) {
            scene.update(dt);
            zoom.push(scene.camera.scale.log2());
            if scene.time_since_end().is_none() {
                for f in scene.tree.files.iter().filter(|f| f.alive && scene.now - f.last_touch < dt * 0.5) {
                    let p = scene.to_screen(f.pos);
                    changes += 1;
                    if p.x < 0.0 || p.x > scene.view.x || p.y < 0.0 || p.y > scene.view.y {
                        missed += 1;
                    }
                }
                if let Some(o) = scene.overview_bounds() {
                    depth.push((scene.camera.scale / scene.fit(o).1).log2());
                    if let Some(a) = scene.last_activity {
                        room.push((scene.fit(a).1 / scene.fit(o).1).log2().max(0.0));
                    }
                    framed_counts.push(scene.framed.len() as f32);
                    if std::env::var("SEVOLVE_DEBUG").is_ok() && framed_counts.len() % 1200 == 0 {
                        let mut cs = scene.tree.clusters();
                        cs.sort_by(|a, b| b.recent.total_cmp(&a.recent));
                        let names: Vec<String> = cs.iter().take(6).map(|c| format!("{}:{:.1}/r{:.0}", scene.tree.dirs[c.top].name, c.recent, c.radius)).collect();
                        let w = scene.last_activity.unwrap();
                        println!("  t{} {} active box {:+.2} camera {:+.2} framed {} | {}", framed_counts.len() / 60, scene.date(), (scene.fit(w).1 / scene.fit(o).1).log2(), (scene.camera.scale / scene.fit(o).1).log2(), scene.framed.len(), names.join(" "));
                    }
                }
            }
            while next_big < big.len() && (big[next_big] as f64) <= scene.sim_time {
                big_frames.push(zoom.len());
                next_big += 1;
            }
            let clusters = scene.tree.clusters();
            for c in &clusters {
                if seen.insert(c.top) && clusters.len() > 1 {
                    spawn_frames.push(zoom.len());
                    spawn_info.push((c.top, zoom.len()));
                    let gap = clusters
                        .iter()
                        .filter(|o| o.top != c.top)
                        .map(|o| (o.centre - c.centre).length() - o.radius - c.radius)
                        .fold(f32::INFINITY, f32::min);
                    spawn_gaps.push(gap);
                }
            }
            let weight: f32 = clusters.iter().map(|c| c.activity).sum();
            if weight >= 0.01 {
                let hub = clusters.iter().map(|c| c.centre * c.activity).sum::<Vec2>() / weight;
                let estate: f32 = clusters.iter().map(|c| c.radius).sum::<f32>().max(1.0);
                for c in clusters.iter().filter(|c| c.activity > 0.6) {
                    if let Some(prev) = prev_centres.get(&c.top) {
                        let radial = (c.centre - hub).length() - (*prev - hub).length();
                        outward.push(radial / estate / dt);
                    }
                }
                let active: Vec<&crate::tree::Cluster> = clusters.iter().filter(|c| c.activity > 0.6).collect();
                for a in 0..active.len() {
                    for b in a + 1..active.len() {
                        let gap = (active[a].centre - active[b].centre).length() - active[a].radius - active[b].radius;
                        gaps.push(gap);
                        if gap > 400.0 && std::env::var("SEVOLVE_DEBUG").is_ok() && frames % 600 == 0 {
                            let name = |c: &crate::tree::Cluster| scene.tree.dirs[c.top].name.clone();
                            let all: Vec<String> = clusters
                                .iter()
                                .map(|c| format!("{} a{:.2} r{:.0} at ({:.0},{:.0})", name(c), c.activity, c.radius, c.centre.x, c.centre.y))
                                .collect();
                            println!("  gap {:.0} at {} between {} and {}: {}", gap, format_date(scene.sim_time as i64), name(active[a]), name(active[b]), all.join("; "));
                        }
                    }
                }
            }
            if clusters.len() >= 3 && frames % 30 == 0 {
                let centroid = clusters.iter().map(|c| c.centre).sum::<Vec2>() / clusters.len() as f32;
                let extent = clusters.iter().map(|c| (c.centre - centroid).length() + c.radius).fold(0.0, f32::max);
                let packed = clusters.iter().map(|c| c.radius * c.radius).sum::<f32>().sqrt();
                spread.push(extent / packed.max(1.0));
                for c in &clusters {
                    let gap = clusters
                        .iter()
                        .filter(|o| o.top != c.top)
                        .map(|o| (o.centre - c.centre).length() - o.radius - c.radius)
                        .fold(f32::INFINITY, f32::min);
                    neighbour_gap.push(gap);
                }
                if let Some(o) = scene.overview_bounds() {
                    overview_scale.push(scene.fit(o).1);
                }
            }
            if std::env::var("SEVOLVE_DEBUG").is_ok() {
                for &(top, f) in &spawn_info {
                    if zoom.len() == f + 1 || zoom.len() == f + 240 {
                        let c = clusters.iter().find(|c| c.top == top).unwrap();
                        let overview = scene.overview_bounds().map(|o| scene.fit(o).1).unwrap_or(0.0);
                        println!(
                            "  {} +{}s: radius {:.0}, {} dirs, zoom {:.3}, overview scale {:.4}",
                            scene.tree.dirs[top].name,
                            (zoom.len() - f) / 60,
                            c.radius,
                            c.members.len(),
                            zoom[zoom.len() - 1],
                            overview
                        );
                    }
                }
            }
            // Halos overlapping: any pair closer than their radii plus both halo margins.
            frames += 1;
            let mut any = false;
            for a in 0..clusters.len() {
                for b in a + 1..clusters.len() {
                    let (ca, cb) = (&clusters[a], &clusters[b]);
                    let overlap = ca.radius + cb.radius + 2.0 * HALO_MARGIN - (ca.centre - cb.centre).length();
                    if overlap > 0.0 {
                        any = true;
                        worst_overlap = worst_overlap.max(overlap);
                        if std::env::var("SEVOLVE_DEBUG").is_ok() && frames % 120 == 0 {
                            println!(
                                "  overlap {:.0} at {} between {} ({:.2}, r {:.0}) and {} ({:.2}, r {:.0})",
                                overlap,
                                format_date(scene.sim_time as i64),
                                scene.tree.dirs[ca.top].name,
                                ca.activity,
                                ca.radius,
                                scene.tree.dirs[cb.top].name,
                                cb.activity,
                                cb.radius
                            );
                        }
                    }
                }
            }
            if any {
                overlap_frames += 1;
            }
            prev_centres = clusters.iter().map(|c| (c.top, c.centre)).collect();
            let mut active: Vec<usize> =
                clusters.iter().filter(|c| c.activity > ACTIVE_CLUSTER).map(|c| c.top).collect();
            active.sort_unstable();
            if active != active_prev {
                set_changes += 1;
                active_prev = active;
            }
        }
        let minutes = zoom.len() as f32 * dt / 60.0;
        let mean = |v: &[f32]| if v.is_empty() { 0.0 } else { v.iter().sum::<f32>() / v.len() as f32 };
        let drifting = outward.iter().filter(|&&v| v > 0.005).count() as f32 / outward.len().max(1) as f32;
        println!(
            "active repos: mean radial speed {:+.4} estate/s (positive = away from activity centre); moving outward {:.0}% of the time",
            mean(&outward),
            drifting * 100.0
        );
        let mut sorted = gaps.clone();
        sorted.sort_by(f32::total_cmp);
        let median = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
        println!(
            "active repos: edge-to-edge gap mean {:.0}, median {:.0} world units (minimum allowed 75-130 by size; {} samples)",
            mean(&gaps),
            median,
            gaps.len()
        );
        println!(
            "halos overlapping {:.1}% of frames; worst overlap {:.0} world units",
            overlap_frames as f32 * 100.0 / frames as f32,
            worst_overlap
        );
        println!(
            "camera: active framing is {:.2} doublings tighter than the overview on average; {:.1} repositories framed on average",
            mean(&room),
            mean(&framed_counts)
        );
        println!(
            "camera: {:.1}% of file changes happened off screen; zoomed in {:.2} doublings beyond the overview on average (max {:.2})",
            missed as f32 * 100.0 / changes.max(1) as f32,
            mean(&depth),
            depth.iter().cloned().fold(0.0, f32::max)
        );
        let last = |v: &[f32]| v.last().copied().unwrap_or(0.0);
        println!(
            "compactness: spread {:.2} mean / {:.2} at end (1 = packed disc); nearest-neighbour gap {:.0} mean; overview scale {:.3} mean / {:.3} at end",
            mean(&spread),
            last(&spread),
            mean(&neighbour_gap),
            mean(&overview_scale),
            last(&overview_scale)
        );
        println!("camera: active set changed {:.1} times/min", set_changes as f32 / minutes);
        // Zoom movement in the 4 s after a big commit, against any 4 s window.
        let window = 240;
        let travel = |start: usize| -> f32 {
            let end = (start + window).min(zoom.len() - 1);
            (start..end).map(|i| (zoom[i + 1] - zoom[i]).abs()).sum()
        };
        let signed: Vec<f32> = big_frames
            .iter()
            .filter(|&&f| f + window < zoom.len())
            .map(|&f| zoom[f + window] - zoom[f])
            .collect();
        println!(
            "camera: net zoom 4 s after big commits {:+.3} doublings (positive = zoomed in); {} of {} zoomed in by > 0.1",
            mean(&signed),
            signed.iter().filter(|&&v| v > 0.1).count(),
            signed.len()
        );
        let worst10: Vec<f32> = spawn_frames
            .iter()
            .skip(1) // the first arrival (second repo) must zoom out a lot; skip it
            .filter(|&&f| f + 600 < zoom.len())
            .map(|&f| (f..f + 600).map(|i| zoom[i] - zoom[f]).fold(0.0, f32::min))
            .collect();
        if std::env::var("SEVOLVE_DEBUG").is_ok() {
            for (k, &(top, f)) in spawn_info.iter().enumerate().skip(1) {
                if f + 600 < zoom.len() {
                    let worst = (f..f + 600).map(|i| zoom[i] - zoom[f]).fold(0.0, f32::min);
                    println!("  arrival {} ({}): deepest zoom-out in 10 s {:+.3}", k + 2, scene.tree.dirs[top].name, worst);
                }
            }
        }
        println!(
            "new repos (3rd onwards): deepest zoom-out within 10 s of appearing {:+.3} doublings mean, {:+.3} worst",
            mean(&worst10),
            worst10.iter().cloned().fold(0.0, f32::min)
        );
        let after_spawn: Vec<f32> = spawn_frames
            .iter()
            .filter(|&&f| f + window < zoom.len())
            .map(|&f| zoom[f + window] - zoom[f])
            .collect();
        println!(
            "new repos: {} appeared {:.0} world units from the nearest repo on average (max {:.0}); net zoom over the next 4 s {:+.3} doublings (worst {:+.3})",
            spawn_gaps.len(),
            mean(&spawn_gaps),
            spawn_gaps.iter().cloned().fold(0.0, f32::max),
            mean(&after_spawn),
            after_spawn.iter().cloned().fold(0.0, f32::min)
        );
        let after_big: Vec<f32> = big_frames.iter().filter(|&&f| f + 1 < zoom.len()).map(|&f| travel(f)).collect();
        let typical: Vec<f32> = (0..zoom.len().saturating_sub(window)).step_by(window).map(travel).collect();
        println!(
            "camera: zoom travel in 4 s after {} big commits (>=100 files) {:.3} doublings vs {:.3} typical",
            after_big.len(),
            mean(&after_big),
            mean(&typical)
        );
    }
}

#[cfg(test)]
mod timing {
    use super::*;
    use crate::log::Change;

    fn history() -> Vec<Commit> {
        let mut commits = (0..400)
            .map(|i| Commit {
                // Uneven gaps, including some long enough to be skipped.
                time: 1_600_000_000 + i * 3_000 + (i % 7) * 40_000 + if i % 50 == 0 { 3_000_000 } else { 0 },
                author: format!("author{}", i % 5),
                changes: (0..(1 + i % 4))
                    .map(|k| Change {
                        action: if k == 0 && i % 3 == 0 { Action::Add } else { Action::Modify },
                        path: format!("dir{}/file{}.rs", i % 6, (i + k) % 30),
                    })
                    .collect(),
            })
            .collect::<Vec<_>>();
        // Loading sorts real histories by time; do the same.
        commits.sort_by_key(|c| c.time);
        commits
    }

    fn options() -> Options {
        Options {
            title: String::new(),
            seconds_per_day: 0.2,
            auto_skip: 1.0,
            user_idle: 3.0,
            layout_speed: 1.0,
            show_filenames: false,
            show_dirnames: false,
            show_usernames: false,
            show_legend: false,
            repos: vec!["repo".into()],
            follow: true,
            outro: 2.0,
            intro: 3.0,
            bpm: Some(122.0),
            grid_ramp: 4.0,
        }
    }

    fn play(timing_only: bool) -> Vec<(f32, i64, u32)> {
        let mut scene = Scene::new(history(), options());
        scene.view = vec2(960.0, 540.0);
        scene.timing_only = timing_only;
        scene.log_played = true;
        while scene.time_since_end().is_none_or(|t| t < 1.0) {
            scene.update(1.0 / 60.0);
        }
        scene.played.iter().map(|p| (p.at, p.time, p.added + p.modified + p.deleted)).collect()
    }

    /// The soundtrack is composed from a timing-only pass, so it must match full playback.
    #[test]
    fn timing_pass_matches_playback() {
        let (fast, full) = (play(true), play(false));
        assert!(fast.len() > 400, "the opening build-out plays as extra rows");
        assert_eq!(fast, full);
    }

    /// After the ramp, every commit is shown on a 16th note.
    #[test]
    fn commits_land_on_the_grid() {
        let scene = Scene::new(history(), options());
        let end = scene.ramp_end().unwrap();
        let step = 60.0 / 122.0 / 4.0;
        for (at, _, _) in play(true).into_iter().filter(|p| p.0 > end + 0.01) {
            let off = (at as f64 / step).fract();
            assert!(off < 1e-3 || off > 1.0 - 1e-3, "commit at {at} is off the grid");
        }
    }
}
