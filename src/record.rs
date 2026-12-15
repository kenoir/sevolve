//! Writing rendered frames to a video file by piping raw pixels into ffmpeg.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

use macroquad::texture::Image;

pub struct Recorder {
    output: PathBuf,
    /// Where ffmpeg writes the video: the output itself, or a temporary file when music is
    /// added in a second pass.
    video: PathBuf,
    fps: u32,
    music: Vec<PathBuf>,
    music_fade: f32,
    ffmpeg: Option<(Child, u16, u16)>,
    pub frames: u64,
}

impl Recorder {
    pub fn new(output: PathBuf, fps: u32, music: Vec<PathBuf>, music_fade: f32) -> Self {
        let video = if music.is_empty() {
            output.clone()
        } else {
            let stem = output.file_stem().unwrap_or_default().to_string_lossy();
            output.with_file_name(format!(".{stem}.sevolve-video.mp4"))
        };
        Recorder { output, video, fps, music, music_fade, ffmpeg: None, frames: 0 }
    }

    /// Send one frame (bottom-up RGBA rows, as OpenGL reads them). ffmpeg starts on the first.
    pub fn capture(&mut self, image: &Image) -> Result<(), String> {
        if self.ffmpeg.is_none() {
            let child = Command::new("ffmpeg")
                .args(["-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgba"])
                .args(["-s", &format!("{}x{}", image.width, image.height)])
                .args(["-r", &self.fps.to_string(), "-i", "-"])
                // OpenGL rows are bottom-up; yuv420p needs even dimensions.
                .args(["-vf", "vflip,pad=ceil(iw/2)*2:ceil(ih/2)*2"])
                .args(["-c:v", "libx264", "-preset", "medium", "-crf", "20", "-pix_fmt", "yuv420p"])
                .arg(&self.video)
                .stdin(Stdio::piped())
                .spawn()
                .map_err(|e| format!("failed to start ffmpeg (is it installed?): {e}"))?;
            self.ffmpeg = Some((child, image.width, image.height));
        }
        let (child, w, h) = self.ffmpeg.as_mut().unwrap();
        if (image.width, image.height) != (*w, *h) {
            return Err("frame size changed while recording".into());
        }
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(&image.bytes)
            .map_err(|e| format!("ffmpeg stopped accepting frames: {e}"))?;
        self.frames += 1;
        Ok(())
    }

    /// Close the pipe and wait for ffmpeg to finish encoding.
    pub fn finish(mut self) -> Result<(), String> {
        let Some((mut child, _, _)) = self.ffmpeg.take() else {
            return Err("no frames were recorded".into());
        };
        drop(child.stdin.take());
        let status = child.wait().map_err(|e| e.to_string())?;
        if !status.success() {
            return Err(format!("ffmpeg exited with {status}"));
        }
        if self.music.is_empty() {
            return Ok(());
        }
        let result = self.add_music();
        let _ = std::fs::remove_file(&self.video);
        result
    }

    /// Second pass: lay the music under the finished video. Tracks play in order and the
    /// playlist repeats if it is shorter than the video; it is cut to the video's length,
    /// with a short fade in and a fade out at the end. The video stream is copied untouched.
    fn add_music(&self) -> Result<(), String> {
        let length = self.frames as f32 / self.fps as f32;
        let fade = self.music_fade.min(length / 3.0).max(0.0);
        let mut graph = String::new();
        for i in 0..self.music.len() {
            // Tracks may differ in sample rate and channels; concat needs them to match.
            graph += &format!("[{}:a]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo[a{i}];", i + 1);
        }
        for i in 0..self.music.len() {
            graph += &format!("[a{i}]");
        }
        graph += &format!(
            "concat=n={}:v=0:a=1,aloop=loop=-1:size=2147483647,atrim=0:{length:.3},\
             afade=t=in:d={:.3},afade=t=out:st={:.3}:d={fade:.3}[music]",
            self.music.len(),
            fade.min(1.0),
            (length - fade).max(0.0),
        );
        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-loglevel", "error", "-y", "-i"]).arg(&self.video);
        for track in &self.music {
            cmd.arg("-i").arg(track);
        }
        let status = cmd
            .args(["-filter_complex", &graph, "-map", "0:v", "-map", "[music]"])
            .args(["-c:v", "copy", "-c:a", "aac", "-b:a", "192k", "-t", &format!("{length:.3}")])
            .args(["-movflags", "+faststart"])
            .arg(&self.output)
            .status()
            .map_err(|e| format!("failed to start ffmpeg: {e}"))?;
        if status.success() { Ok(()) } else { Err(format!("adding music failed: ffmpeg exited with {status}")) }
    }
}

/// Expand the --music arguments: files are used as given; a directory contributes its audio
/// files in name order. Fails early (before any rendering) if something is missing.
pub fn music_tracks(args: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    const AUDIO: &[&str] = &["mp3", "m4a", "aac", "ogg", "opus", "flac", "wav"];
    let mut tracks = Vec::new();
    for path in args {
        if path.is_dir() {
            let mut found: Vec<PathBuf> = std::fs::read_dir(path)
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    p.extension().and_then(|e| e.to_str()).is_some_and(|e| AUDIO.contains(&e.to_lowercase().as_str()))
                })
                .collect();
            if found.is_empty() {
                return Err(format!("no audio files in {}", path.display()));
            }
            found.sort();
            tracks.extend(found);
        } else if path.is_file() {
            tracks.push(path.clone());
        } else {
            return Err(format!("music file not found: {}", path.display()));
        }
    }
    Ok(tracks)
}
