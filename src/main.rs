//! sevolve: an animated visualisation of a source repository's history, in the spirit of gource.

mod backdrop;
mod log;
mod record;
mod report;
mod scene;
mod tree;
mod util;

use std::collections::HashSet;
use std::io::Write;
use std::path::PathBuf;
use std::process::exit;
use std::time::Instant;

use clap::Parser;
use macroquad::prelude::*;

use record::Recorder;
use scene::{Options, Scene};
use util::format_date;

#[derive(Parser)]
#[command(version, about, after_help = CONTROLS)]
struct Args {
    /// Git repositories, or log files in gource custom format (timestamp|user|A/M/D|path).
    /// Give several to show each as its own cluster, with contributors moving between them.
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,

    /// Real seconds of animation per day of history.
    #[arg(short = 's', long, default_value_t = 0.5)]
    seconds_per_day: f64,

    /// Skip ahead when nothing happens for this many seconds of animation.
    #[arg(long, default_value_t = 1.0)]
    auto_skip: f64,

    /// How fast the layout may rearrange itself: below 1 is calmer, above 1 is snappier.
    #[arg(long, default_value_t = 1.0)]
    layout_speed: f32,

    /// Camera: `follow` frames the repositories (or files) with recent activity; `overview` always shows everything.
    #[arg(long, value_enum, default_value_t = CameraMode::Follow)]
    camera: CameraMode,

    /// Seconds to slowly zoom out to the whole estate after the last commit.
    #[arg(long, default_value_t = 8.0)]
    outro: f32,

    /// Seconds to show a pulsing circle before the first repository builds out (0 to skip).
    #[arg(long, default_value_t = 3.0)]
    intro: f32,

    /// Seconds a contributor stays visible after their last commit.
    #[arg(long, default_value_t = 3.0)]
    user_idle: f32,

    /// Title shown in the top-left corner (defaults to the repository names, up to three).
    #[arg(short, long)]
    title: Option<String>,

    #[arg(long, default_value_t = 1280)]
    width: i32,

    #[arg(long, default_value_t = 720)]
    height: i32,

    #[arg(short, long)]
    fullscreen: bool,

    /// Render to a video file (e.g. out.mp4) via ffmpeg instead of playing interactively.
    #[arg(short, long)]
    output: Option<PathBuf>,

    /// Music for the video: an audio file (mp3, m4a, ogg, flac, wav...) or a folder of them.
    /// Repeat to add more; tracks play in order and repeat if the video is longer.
    #[arg(long, value_name = "FILE")]
    music: Vec<PathBuf>,

    /// Seconds over which the music fades out at the end of the video.
    #[arg(long, default_value_t = 4.0)]
    music_fade: f32,

    /// Frame rate of the recorded video.
    #[arg(long, default_value_t = 60)]
    fps: u32,

    /// TrueType font for labels (defaults to a common system font, if one is found).
    #[arg(long)]
    font: Option<PathBuf>,

    #[arg(long)]
    hide_filenames: bool,

    #[arg(long)]
    hide_dirnames: bool,

    #[arg(long)]
    hide_usernames: bool,

    #[arg(long)]
    hide_legend: bool,

    /// Write the camera's position and zoom for every frame to this CSV file (for tuning).
    #[arg(long, hide = true)]
    camera_log: Option<PathBuf>,

    /// Print each commit as it is played, and other detail.
    #[arg(short, long)]
    verbose: bool,

    /// Print only errors.
    #[arg(long, conflicts_with = "verbose")]
    quiet: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum CameraMode {
    Follow,
    Overview,
}

/// Seconds the final overview is held before a recording ends.
const HOLD: f32 = 4.0;

const CONTROLS: &str = "Controls:
  Space        pause / resume
  + / -        double / halve playback speed
  Right arrow  jump to the next commit
  Mouse wheel  zoom (0 resets)
  c            toggle following activity / whole estate
  Esc / q      quit";

fn main() {
    let args = Args::parse();
    report::configure(args.quiet, args.verbose);
    if args.seconds_per_day <= 0.0 || args.fps == 0 || args.layout_speed <= 0.0 || args.outro < 0.0 || args.intro < 0.0 {
        error!("--seconds-per-day, --fps and --layout-speed must be positive, and --outro and --intro not negative");
        exit(2);
    }
    let started = Instant::now();
    let (commits, repos) = match log::load_many(&args.paths) {
        Ok(loaded) => loaded,
        Err(e) => {
            error!("{e}");
            exit(1);
        }
    };
    let changes: usize = commits.iter().map(|c| c.changes.len()).sum();
    let authors: HashSet<&str> = commits.iter().map(|c| c.author.as_str()).collect();
    info!(
        "loaded {} commits, {changes} file changes by {} authors, {} to {} ({:.1}s)",
        commits.len(),
        authors.len(),
        format_date(commits[0].time),
        format_date(commits[commits.len() - 1].time),
        started.elapsed().as_secs_f32()
    );
    let mut length = estimate_length(&commits, args.seconds_per_day, args.auto_skip);
    if args.intro > 0.0 {
        length += (args.intro + scene::BUILD_TIME) as f64;
    }
    if args.output.is_some() {
        length += (args.outro + HOLD) as f64;
    }
    info!(
        "playback will take about {} at {} s/day (change with -s)",
        format_duration(length),
        args.seconds_per_day
    );
    match &args.output {
        Some(o) => info!("opening a {}x{} window to record {}...", args.width, args.height, o.display()),
        None => info!("opening a {}x{} window... (Space pauses, +/- change speed, Esc quits)", args.width, args.height),
    }

    let conf = Conf {
        window_title: "sevolve".to_string(),
        window_width: args.width,
        window_height: args.height,
        fullscreen: args.fullscreen,
        sample_count: 4,
        platform: miniquad::conf::Platform {
            // Don't wait for vsync when recording: a hidden or occluded window may never
            // get its next frame, which would stall rendering.
            swap_interval: args.output.is_some().then_some(0),
            ..Default::default()
        },
        ..Default::default()
    };
    macroquad::Window::from_config(conf, run(args, commits, repos));
}

async fn run(args: Args, commits: Vec<log::Commit>, repos: Vec<String>) {
    let title = args.title.clone().unwrap_or_else(|| match repos.len() {
        1..=3 => repos.join(" · "),
        // The status line already counts them.
        _ => String::new(),
    });
    let mut scene = Scene::new(
        commits,
        Options {
            title,
            seconds_per_day: args.seconds_per_day,
            auto_skip: args.auto_skip,
            user_idle: args.user_idle,
            layout_speed: args.layout_speed,
            show_filenames: !args.hide_filenames,
            show_dirnames: !args.hide_dirnames,
            show_usernames: !args.hide_usernames,
            show_legend: !args.hide_legend,
            repos,
            follow: args.camera == CameraMode::Follow,
            outro: args.outro,
            intro: args.intro,
        },
    );
    // When recording, frames are drawn into an offscreen target of exactly the requested size,
    // so the video is unaffected by how the window manager sizes the window.
    scene.font = load_font(args.font.as_deref());
    info!("playing {} commits", scene.commit_count());
    let mut camera_log = args.camera_log.as_ref().map(|p| {
        let mut f = std::io::BufWriter::new(std::fs::File::create(p).expect("cannot create camera log"));
        let _ = writeln!(f, "t,x,y,scale");
        f
    });
    let mut announced_end = false;
    let mut last_status = 0.0;
    let music = match record::music_tracks(&args.music) {
        Ok(m) => m,
        Err(e) => {
            error!("{e}");
            exit(1);
        }
    };
    if !music.is_empty() && args.output.is_none() {
        error!("--music needs -o/--output: music is added to recorded videos");
        exit(1);
    }
    if !music.is_empty() {
        info!("music: {} track(s), played in order: {}", music.len(),
            music.iter().map(|m| m.file_name().unwrap_or_default().to_string_lossy()).collect::<Vec<_>>().join(", "));
    }
    let mut recorder = args.output.clone().map(|o| {
        let target = render_target_msaa(args.width as u32, args.height as u32);
        target.texture.set_filter(FilterMode::Linear);
        (Recorder::new(o, args.fps, music.clone(), args.music_fade), target)
    });

    loop {
        if is_key_pressed(KeyCode::Escape) || is_key_pressed(KeyCode::Q) {
            break;
        }
        let Some((rec, target)) = recorder.as_mut() else {
            scene.handle_input();
            scene.view = vec2(screen_width(), screen_height());
            scene.update(get_frame_time().min(0.1));
            scene.draw();
            if scene.time_since_end().is_some() && !announced_end {
                announced_end = true;
                info!("reached the end of history ({}); press Esc or q to quit", scene.date());
            } else if !announced_end && get_time() - last_status > 0.25 {
                last_status = get_time();
                progress!("{}", scene.status());
            }
            next_frame().await;
            continue;
        };

        // Step by exactly one video frame so the output is smooth however slow rendering is.
        let (w, h) = (args.width as f32, args.height as f32);
        scene.view = vec2(w, h);
        scene.update(1.0 / args.fps as f32);
        if let Some(log) = camera_log.as_mut() {
            let (c, s) = scene.camera_state();
            let _ = writeln!(log, "{},{},{},{}", rec.frames as f32 / args.fps as f32, c.x, c.y, s);
        }
        set_camera(&Camera2D {
            render_target: Some(target.clone()),
            ..Camera2D::from_display_rect(Rect::new(0.0, 0.0, w, h))
        });
        scene.draw();
        set_default_camera();

        // Preview, letterboxed into the window.
        clear_background(BLACK);
        let fit = (screen_width() / w).min(screen_height() / h);
        let size = vec2(w, h) * fit;
        let corner = (vec2(screen_width(), screen_height()) - size) * 0.5;
        draw_texture_ex(
            &target.texture,
            corner.x,
            corner.y,
            WHITE,
            DrawTextureParams { dest_size: Some(size), flip_y: true, ..Default::default() },
        );
        draw_text(format!("recording frame {}", rec.frames), 10.0, 20.0, 18.0, RED);

        if let Err(e) = rec.capture(&target.texture.get_texture_data()) {
            error!("{e}");
            exit(1);
        }
        if get_time() - last_status > 0.25 {
            last_status = get_time();
            progress!("recording frame {} ({:.1}s of video)  {}", rec.frames, rec.frames as f32 / args.fps as f32, scene.status());
        }
        if scene.time_since_end().is_some_and(|t| t > args.outro + HOLD) {
            break;
        }
        next_frame().await;
    }

    if let Some((rec, _)) = recorder {
        let frames = rec.frames;
        let output = args.output.unwrap();
        info!("rendered {frames} frames; waiting for ffmpeg to finish encoding...");
        if !music.is_empty() {
            info!("then adding music (one more quick ffmpeg pass)");
        }
        match rec.finish() {
            Ok(()) => info!(
                "wrote {} of video to {}",
                format_duration(frames as f64 / args.fps as f64),
                output.display()
            ),
            Err(e) => {
                error!("{e}");
                exit(1);
            }
        }
    }
}

/// Common locations of fonts with wide Unicode coverage.
const SYSTEM_FONTS: &[&str] = &[
    "/usr/share/fonts/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
    "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
    "/Library/Fonts/Arial Unicode.ttf",
    "C:\\Windows\\Fonts\\segoeui.ttf",
];

fn load_font(requested: Option<&std::path::Path>) -> Option<Font> {
    let candidates: Vec<PathBuf> = match requested {
        Some(p) => vec![p.to_path_buf()],
        None => SYSTEM_FONTS.iter().map(PathBuf::from).collect(),
    };
    for path in candidates {
        let Ok(bytes) = std::fs::read(&path) else { continue };
        match load_ttf_font_from_bytes(&bytes) {
            Ok(font) => {
                verbose!("using font {}", path.display());
                return Some(font);
            }
            Err(e) => error!("cannot use font {}: {e}", path.display()),
        }
    }
    match requested {
        Some(p) => error!("font {} not loaded; using the built-in font", p.display()),
        None => info!("no system font found (try --font); non-ASCII names may not display"),
    }
    None
}

/// Rough animation length in seconds, mirroring the playback clock and its auto-skip.
fn estimate_length(commits: &[log::Commit], seconds_per_day: f64, auto_skip: f64) -> f64 {
    commits
        .windows(2)
        .map(|w| {
            let gap = (w[1].time - w[0].time) as f64 / 86_400.0 * seconds_per_day;
            if gap > auto_skip { 0.25 } else { gap }
        })
        .sum()
}

fn format_duration(seconds: f64) -> String {
    let s = seconds.round() as u64;
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m{:02}s", s / 60, s % 60),
        _ => format!("{}h{:02}m", s / 3600, s / 60 % 60),
    }
}
