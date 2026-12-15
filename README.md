# sevolve

sevolve turns the history of one or more git repositories into an animation, in the spirit
of [gource](https://gource.io). Folders grow outward as a gently moving tree. Files show up
as dots coloured by file type, and contributors move between the files they change, drawing
a line to each one: green for added, orange for modified, red for deleted.

You can watch it live in a window, or record it to an MP4 with an optional soundtrack.

## Requirements

- **Rust** (stable, 2024 edition) to build it.
- **git** on your `PATH`. sevolve reads history by running `git log`.
- **ffmpeg** on your `PATH`, only if you want to record videos.
- On Linux, the usual X11 and OpenGL libraries needed to open a window.

## Install

```sh
cargo build --release          # the program is then at ./target/release/sevolve
# or put it on your PATH:
cargo install --path .
```

The examples below assume `sevolve` is on your `PATH`. If it isn't, use `./target/release/sevolve`.

## Quick start

```sh
# Watch a repository's history in a window
sevolve path/to/repo

# Watch the repository you're in
sevolve

# Record it to a video instead
sevolve path/to/repo -o history.mp4
```

When it starts, sevolve prints what it's doing: reading history (with a live count),
how many commits, files and authors it found, and **roughly how long playback will take**.
Use that estimate to pick a speed (see below).

## Choosing a playback speed

`-s` / `--seconds-per-day` sets how many seconds of animation each day of history gets.
The default is `0.5`. Some starting points:

| History | Try |
| --- | --- |
| A few months | `-s 1` |
| 1–3 years | `-s 0.2` |
| 5–10 years | `-s 0.05` |
| Many repositories over 10+ years | `-s 0.02` |

Long gaps with no commits are skipped automatically (`--auto-skip`), so quiet months don't
make you wait. While watching, `+` and `-` double or halve the speed.

Slower speeds let the camera zoom in further, because each moment covers less work.
At fast speeds a second of animation covers weeks of commits across the whole codebase.

## Recording a video

```sh
sevolve path/to/repo -o history.mp4 --width 1920 --height 1080 -s 0.1
```

- The video is drawn off-screen at exactly `--width` × `--height` and `--fps` (default 60),
  so it comes out smooth however long each frame takes. The window only shows a preview.
- The only file written is the one you name. It's **overwritten without asking** if it
  already exists. A relative path is relative to where you run the command.
- When history ends, the camera slowly zooms out to show everything (`--outro`, 8 seconds),
  then holds that view for 4 seconds before the video ends.
- The terminal shows frames rendered and seconds of video so far, then the final length and
  path when ffmpeg finishes.

### Adding music

```sh
# One track
sevolve repo -o history.mp4 --music track.mp3

# Several tracks, played in order
sevolve repo -o history.mp4 --music intro.mp3 --music loop.mp3

# Every audio file in a folder, in name order
sevolve repo -o history.mp4 --music ~/Music/lofi
```

- Accepts mp3, m4a, aac, ogg, opus, flac and wav.
- If the video is longer than the tracks, the playlist starts again from the top. If it's
  shorter, the music is cut at the end of the video.
- The music fades in briefly at the start and fades out over the last `--music-fade` seconds
  (default 4).
- The files are checked before rendering starts, so a typo fails straight away.
- `--music` only works with `-o`.

### A soundtrack made from the history

```sh
sevolve repo -o history.mp4 --soundtrack
```

`--soundtrack` composes music from the history itself, so what you hear follows what you see.
Before recording, sevolve works out when every commit will appear (a few seconds), writes the
music to that, then records the video and adds the music as with `--music`.

- Commits are shown on the 16th notes of the music's tempo (`--bpm`, default 122). Over the
  first 16 bars they go from landing loosely to landing on the beat, so the picture and the
  music move from scattered to in step together.
- Every commit makes a small sound when it appears: a tick for additions, a click for edits
  and a thud for deletions. Busier stretches bring in the kick, bass and hats, and quiet ones
  drop into breakdowns. An arpeggio plays where work happened, and each of the ten busiest
  contributors has a bell.
- The tree swells on each kick. Very large commits land with an impact, and a shockwave
  spreads out from their files.
- The music is generated, not sampled, and is the same every time for the same history and
  options.

## Several repositories at once

```sh
sevolve ~/code/frontend ~/code/backend ~/code/infra
```

- The histories are merged into one timeline. Each repository becomes its own cluster,
  drawn inside a labelled circle that glows while it's being worked on.
- Someone who commits to more than one repository travels between them. People are matched
  by **exact author name**, so "Jane Doe" and "jane" count as two people.
- Busy repositories drift towards the middle and gather together. Quiet ones move outward
  and pack in around them. New repositories appear close to where the work is.
- The camera keeps every repository with recent activity in view. It widens quickly when
  work starts somewhere new, and closes in slowly when a repository goes quiet.
- Repositories are named after their folders. Two folders with the same name get `-2`, `-3`
  and so on.

## What's on screen

- **Top left:** the title. It defaults to the repository names (blank for more than three);
  set it with `-t "My project"`.
- **Top right:** counts of repositories, files and contributors, plus the playback speed
  or pause state.
- **Left, centred:** the 18 most common file types with their counts. Entries slide to new
  positions when their ranking changes.
- **Bottom:** a timeline of the whole history, with commit activity as faint bars, year
  marks, and a pointer showing the current date.
- **Start:** a short pulsing circle (`--intro`, 3 seconds), then the first repository builds
  out from its root. Use `--intro 0` to skip it.

Only the 10 busiest contributors get full-size circles and names; everyone else is a small
dot, still with their change lines. Only the most recent folder and file names are labelled.
You can hide labels with `--hide-filenames`, `--hide-dirnames`, `--hide-usernames` and
`--hide-legend`.

## Controls

| Key | Action |
| --- | --- |
| Space | Pause / resume |
| `+` / `-` | Double / halve playback speed |
| Right arrow | Jump to the next commit |
| Mouse wheel | Zoom (`0` resets) |
| `c` | Switch between following activity and showing everything |
| Esc / `q` | Quit |

## All options

| Option | Default | Meaning |
| --- | --- | --- |
| `PATHS...` | `.` | Repositories (or custom log files) to show |
| `-s, --seconds-per-day` | `0.5` | Seconds of animation per day of history |
| `--auto-skip` | `1` | Skip ahead when nothing would happen for this many seconds |
| `--layout-speed` | `1` | How fast the tree rearranges: below 1 is calmer, above 1 is snappier |
| `--camera` | `follow` | `follow` frames recent activity; `overview` always shows everything |
| `--intro` | `3` | Seconds of pulsing circle before the first repository builds out (`0` skips) |
| `--outro` | `8` | Seconds to zoom out to everything after the last commit |
| `--user-idle` | `3` | Seconds a contributor stays visible after their last commit |
| `-t, --title` | repo names | Title in the top-left corner |
| `--width`, `--height` | `1280`, `720` | Window size, and video size when recording |
| `-f, --fullscreen` | | Start fullscreen |
| `-o, --output` | | Record to this video file instead of opening a window |
| `--fps` | `60` | Frame rate of the recording |
| `--music` | | Audio file or folder to add to the recording; repeat for more |
| `--music-fade` | `4` | Seconds over which the music fades out at the end |
| `--font` | system font | TrueType font for labels |
| `--hide-filenames`, `--hide-dirnames`, `--hide-usernames`, `--hide-legend` | | Hide those labels |
| `-v, --verbose` | | Print every commit as it plays, skipped gaps, and the font used |
| `--quiet` | | Print only errors |

`sevolve --help` shows the same list.

## Other version control systems

Instead of a repository you can pass a text file in gource's custom log format, one change
per line:

```
# unix timestamp | author | A (added), M (modified) or D (deleted) | path
1700000000|Ada|A|src/main.rs
1700000000|Ada|A|README.md
1700086400|Grace|M|src/main.rs
```

Lines next to each other with the same timestamp and author count as one commit. You can mix
log files and git repositories in one run.

## Troubleshooting

- **Nothing seems to happen.** On a large repository, reading history can take a while; the
  terminal shows a live count while it does. Run with `-v` and check the last line printed
  to see which stage it's at. The window may also have opened on another workspace.
- **Playback will take far too long.** Raise `-s` (for example `-s 0.05`). The estimate is
  printed before playback starts.
- **"X Error … BadAlloc" when the window opens.** The graphics card is out of memory, usually
  because other programs are using it. Close them, or try a smaller `--width`/`--height`.
- **Names show as boxes.** The label font lacks those characters (for example Chinese,
  Japanese or Korean). Pass a font that has them with `--font`.
- **The camera barely zooms in.** If the busy repositories cover most of the picture, there's
  little to zoom into. Slower playback (a larger `-s`) gives tighter framing.

## For developers

The code is in `src/`:

- `log.rs` reads `git log --name-status` (or a custom log) into time-ordered commits.
- `tree.rs` holds the live file tree and the force-directed layout, including how
  repositories arrange themselves.
- `scene.rs` plays commits against a clock, moves contributors, runs the camera and draws
  everything on top of the tree (labels, legend, timeline).
- `backdrop.rs` draws the background from textures generated at startup.
- `record.rs` pipes frames into ffmpeg and adds the music.
- `main.rs` handles the command line and the main loop.

`cargo test --release` runs the unit tests. There are also some opt-in measurements that
replay real history without opening a window:

```sh
# Layout movement, rotation and settling
SEVOLVE_LAYOUT_REPO=path/to/repo cargo test --release stability -- --ignored --nocapture

# Multi-repository behaviour: clustering, halo overlap, off-screen activity, zoom depth
SEVOLVE_PLAYBACK=repo1,repo2,repo3 SEVOLVE_SPD=0.05 cargo test --release playback -- --ignored --nocapture
```

To check camera smoothness, record with the hidden `--camera-log cam.csv` option and run
`python3 tools/camstats.py cam.csv`.

The soundtrack lives in `src/sound/`: `mod.rs` arranges it, `voices.rs` has the instruments
and `dsp.rs` the filters and effects. Hidden options help when tuning it:
`--soundtrack-only out.wav` writes just the music without recording, `--grid-ramp` sets how
many bars commits take to land on the beat, and `--event-log events.csv` writes each commit
with the time it was shown.
