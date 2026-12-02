use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Result, bail, ensure};

use crate::TextureId;

/// A named rectangle in a sprite sheet, displayed for a positive duration.
#[derive(Debug, Clone)]
pub struct AnimationFrame {
    name: String,
    pixels: [u32; 4],
    duration: Duration,
    source_canvas: Option<([u32; 2], [u32; 2])>,
}

impl AnimationFrame {
    /// Define a frame using a pixel rectangle `[x, y, width, height]`.
    pub fn new(name: impl Into<String>, pixels: [u32; 4], duration: Duration) -> Self {
        Self {
            name: name.into(),
            pixels,
            duration,
            source_canvas: None,
        }
    }

    /// Define a frame in a regular grid with cells of `[width, height]` pixels.
    pub fn grid(
        name: impl Into<String>,
        cell: [u32; 2],
        cell_size: [u32; 2],
        duration: Duration,
    ) -> Result<Self> {
        let [width, height] = cell_size;
        let Some(x) = cell[0].checked_mul(width) else {
            bail!("animation grid column exceeds pixel coordinate range");
        };
        let Some(y) = cell[1].checked_mul(height) else {
            bail!("animation grid row exceeds pixel coordinate range");
        };
        Ok(Self::new(name, [x, y, width, height], duration))
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn pixels(&self) -> [u32; 4] {
        self.pixels
    }

    pub fn duration(&self) -> Duration {
        self.duration
    }

    /// Position the atlas rectangle inside its original untrimmed canvas.
    pub fn with_source_canvas(mut self, offset: [u32; 2], size: [u32; 2]) -> Result<Self> {
        let [x, y] = offset;
        let [width, height] = size;
        ensure!(
            width > 0
                && height > 0
                && x <= width
                && self.pixels[2] <= width - x
                && y <= height
                && self.pixels[3] <= height - y,
            "frame {} exceeds its source canvas",
            self.name
        );
        self.source_canvas = Some((offset, size));
        Ok(self)
    }

    /// Map the atlas rectangle to its destination while preserving the canvas pivot.
    pub fn destination(&self, [x, y, width, height]: [f32; 4], rotation: f32) -> [f32; 4] {
        let Some(([offset_x, offset_y], [canvas_width, canvas_height])) = self.source_canvas else {
            return [x, y, width, height];
        };
        let scale_x = width / canvas_width as f32;
        let scale_y = height / canvas_height as f32;
        let left = offset_x as f32 * scale_x;
        let top = offset_y as f32 * scale_y;
        let trimmed_width = self.pixels[2] as f32 * scale_x;
        let trimmed_height = self.pixels[3] as f32 * scale_y;
        if rotation == 0.0 {
            return [x + left, y + top, trimmed_width, trimmed_height];
        }

        // The sprite renderer rotates about the cropped rectangle's center.
        // Move that center around the original canvas center before drawing.
        let (sin, cos) = rotation.sin_cos();
        let center_x = left + (trimmed_width - width) * 0.5;
        let center_y = top + (trimmed_height - height) * 0.5;
        [
            x + (width - trimmed_width) * 0.5 + center_x * cos - center_y * sin,
            y + (height - trimmed_height) * 0.5 + center_x * sin + center_y * cos,
            trimmed_width,
            trimmed_height,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Playback {
    Loop,
    Once,
}

/// An ordered list of frames and its playback mode.
#[derive(Debug, Clone)]
pub struct AnimationClip {
    frames: Vec<AnimationFrame>,
    ends: Vec<u128>,
    cycle_duration: Duration,
    playback_duration: Option<Duration>,
}

impl AnimationClip {
    pub fn new(frames: Vec<AnimationFrame>, mode: Playback) -> Result<Self> {
        ensure!(!frames.is_empty(), "animation clip must contain a frame");
        let mut ends = Vec::with_capacity(frames.len());
        let mut duration = Duration::ZERO;
        for frame in &frames {
            ensure!(!frame.name.is_empty(), "animation frame needs a name");
            ensure!(
                !frame.duration.is_zero(),
                "frame {} has zero duration",
                frame.name
            );
            ensure!(
                frame.pixels[2] > 0 && frame.pixels[3] > 0,
                "frame {} is empty",
                frame.name
            );
            duration = duration
                .checked_add(frame.duration)
                .ok_or_else(|| anyhow::anyhow!("animation clip duration is too long"))?;
            ends.push(duration.as_nanos());
        }
        Ok(Self {
            frames,
            ends,
            cycle_duration: duration,
            playback_duration: (mode == Playback::Once).then_some(duration),
        })
    }

    pub fn duration(&self) -> Duration {
        self.playback_duration.unwrap_or(self.cycle_duration)
    }

    /// Repeat the frame sequence until the specified positive total duration.
    /// Playback then holds the last frame shown before the time limit.
    pub fn play_for(mut self, duration: Duration) -> Result<Self> {
        ensure!(!duration.is_zero(), "playback duration must be positive");
        self.playback_duration = Some(duration);
        Ok(self)
    }

    pub fn frame(&self, name: &str) -> Option<&AnimationFrame> {
        self.frames.iter().find(|frame| frame.name == name)
    }

    /// Find the current frame. Once clips hold the final frame after they end.
    pub fn frame_at(&self, elapsed: Duration) -> &AnimationFrame {
        self.frame_at_nanos(elapsed.as_nanos())
    }

    fn frame_at_nanos(&self, elapsed: u128) -> &AnimationFrame {
        let elapsed = self
            .playback_duration
            .map_or(elapsed, |duration| elapsed.min(duration.as_nanos() - 1))
            % self.cycle_duration.as_nanos();
        let index = self.ends.partition_point(|end| *end <= elapsed);
        &self.frames[index]
    }
}

/// Named clips sharing one texture. Clone or share the set among players.
#[derive(Debug, Clone)]
pub struct AnimationSet {
    texture: TextureId,
    size: [u32; 2],
    clips: HashMap<String, AnimationClip>,
}

impl AnimationSet {
    pub fn new(texture: TextureId, size: [u32; 2]) -> Result<Self> {
        ensure!(size[0] > 0 && size[1] > 0, "sprite sheet is empty");
        Ok(Self {
            texture,
            size,
            clips: HashMap::new(),
        })
    }

    /// Add a named clip. All frame rectangles must fit within the sheet.
    pub fn insert(&mut self, name: impl Into<String>, clip: AnimationClip) -> Result<()> {
        let name = name.into();
        ensure!(!name.is_empty(), "animation clip needs a name");
        ensure!(
            !self.clips.contains_key(&name),
            "duplicate animation clip {name}"
        );
        for frame in &clip.frames {
            let [x, y, width, height] = frame.pixels;
            ensure!(
                x <= self.size[0]
                    && width <= self.size[0] - x
                    && y <= self.size[1]
                    && height <= self.size[1] - y,
                "frame {} in {name} exceeds sprite sheet bounds",
                frame.name,
            );
        }
        self.clips.insert(name, clip);
        Ok(())
    }

    pub fn clip(&self, name: &str) -> Option<&AnimationClip> {
        self.clips.get(name)
    }

    /// Get the texture and normalized rectangle for a frame in this sheet.
    pub fn region(&self, frame: &AnimationFrame) -> (TextureId, [f32; 4]) {
        let [x, y, width, height] = frame.pixels;
        let [sheet_width, sheet_height] = self.size.map(|value| value as f32);
        (
            self.texture,
            [
                x as f32 / sheet_width,
                y as f32 / sheet_height,
                width as f32 / sheet_width,
                height as f32 / sheet_height,
            ],
        )
    }
}

/// The current clip and elapsed time for a single animated sprite.
#[derive(Debug, Default, Clone)]
pub struct AnimationPlayer {
    clip: Option<String>,
    elapsed: u128,
}

impl AnimationPlayer {
    /// Select a clip, preserving its position if it is already playing.
    pub fn play(&mut self, set: &AnimationSet, name: &str) -> Result<()> {
        ensure!(set.clip(name).is_some(), "unknown animation clip {name}");
        if self.clip.as_deref() != Some(name) {
            self.clip = Some(name.to_owned());
            self.restart();
        }
        Ok(())
    }

    pub fn restart(&mut self) {
        self.elapsed = 0;
    }

    pub fn advance(&mut self, delta: Duration) {
        self.elapsed = self.elapsed.saturating_add(delta.as_nanos());
    }

    pub fn frame<'a>(&self, set: &'a AnimationSet) -> Option<&'a AnimationFrame> {
        let clip = set.clip(self.clip.as_deref()?)?;
        Some(clip.frame_at_nanos(self.elapsed))
    }

    pub fn is_finished(&self, set: &AnimationSet) -> bool {
        self.clip
            .as_deref()
            .and_then(|name| set.clip(name))
            .and_then(|clip| clip.playback_duration)
            .is_some_and(|duration| self.elapsed >= duration.as_nanos())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(mode: Playback) -> AnimationClip {
        AnimationClip::new(
            vec![
                AnimationFrame::grid("first", [1, 0], [8, 8], Duration::from_millis(100))
                    .expect("valid grid"),
                AnimationFrame::new("second", [16, 8, 9, 4], Duration::from_millis(50)),
            ],
            mode,
        )
        .expect("valid clip")
    }

    #[test]
    fn frame_durations_and_playback_modes() {
        let looping = clip(Playback::Loop);
        let once = clip(Playback::Once);
        assert_eq!(looping.frame_at(Duration::from_millis(99)).name(), "first");
        assert_eq!(
            looping.frame_at(Duration::from_millis(100)).name(),
            "second"
        );
        assert_eq!(looping.frame_at(Duration::from_millis(450)).name(), "first");
        assert_eq!(once.frame_at(Duration::MAX).name(), "second");
    }

    #[test]
    fn named_playback_and_uv_from_pixel_rect() {
        let mut set = AnimationSet::new(TextureId(4), [32, 16]).expect("valid dimensions");
        set.insert("jump", clip(Playback::Once))
            .expect("valid clip");
        let mut player = AnimationPlayer::default();
        player.play(&set, "jump").expect("known clip");
        player.advance(Duration::from_millis(150));
        player.play(&set, "jump").expect("known clip");
        assert!(player.is_finished(&set));
        let frame = player.frame(&set).expect("selected frame");
        assert_eq!(set.region(frame), (TextureId(4), [0.5, 0.5, 0.28125, 0.25]));
        player.restart();
        assert_eq!(player.frame(&set).map(AnimationFrame::name), Some("first"));
    }

    #[test]
    fn invalid_atlas_data_returns_errors() {
        assert!(AnimationFrame::grid("x", [u32::MAX, 0], [2, 3], Duration::ZERO).is_err());
        let frame = AnimationFrame::new("x", [0, 0, 8, 8], Duration::ZERO);
        assert!(AnimationClip::new(vec![frame], Playback::Loop).is_err());
        let mut set = AnimationSet::new(TextureId(0), [16, 16]).expect("valid dimensions");
        assert!(set.insert("too wide", clip(Playback::Loop)).is_err());
    }
}
