use std::fmt;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use vibe_render::{AnimationClip, AnimationFrame, AnimationSet, Playback, TextureId};

#[derive(Deserialize)]
struct Sheet {
    #[serde(deserialize_with = "deserialize_frames")]
    frames: Vec<(String, Frame)>,
    meta: Metadata,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    size: Size,
    #[serde(default)]
    frame_tags: Vec<Tag>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Frame {
    filename: Option<String>,
    frame: Rect,
    duration: u64,
    #[serde(default)]
    rotated: bool,
    #[serde(default)]
    trimmed: bool,
    sprite_source_size: Option<Rect>,
    source_size: Option<Size>,
}

#[derive(Deserialize)]
struct Rect {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

#[derive(Deserialize)]
struct Size {
    w: u32,
    h: u32,
}

#[derive(Deserialize)]
struct Tag {
    name: String,
    from: usize,
    to: usize,
    #[serde(default)]
    direction: Direction,
    repeat: Option<Repeat>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Direction {
    #[default]
    Forward,
    Reverse,
    #[serde(rename = "pingpong")]
    PingPong,
    #[serde(rename = "pingpong_reverse")]
    PingPongReverse,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Repeat {
    Number(u32),
    String(String),
}

fn deserialize_frames<'de, D>(deserializer: D) -> Result<Vec<(String, Frame)>, D::Error>
where
    D: Deserializer<'de>,
{
    struct FramesVisitor;

    impl<'de> Visitor<'de> for FramesVisitor {
        type Value = Vec<(String, Frame)>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("Aseprite frames in JSON array or hash format")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Self::Value, A::Error> {
            let mut frames = Vec::new();
            while let Some(mut frame) = sequence.next_element::<Frame>()? {
                let name = frame
                    .filename
                    .take()
                    .ok_or_else(|| de::Error::missing_field("filename"))?;
                frames.push((name, frame));
            }
            Ok(frames)
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut frames = Vec::new();
            // Tags refer to positions in the export, including for JSON hashes.
            while let Some(entry) = map.next_entry()? {
                frames.push(entry);
            }
            Ok(frames)
        }
    }

    deserializer.deserialize_any(FramesVisitor)
}

pub(crate) fn import(texture: TextureId, size: [u32; 2], json: &[u8]) -> Result<AnimationSet> {
    let sheet: Sheet = serde_json::from_slice(json).context("read Aseprite sheet JSON")?;
    let declared_size = [sheet.meta.size.w, sheet.meta.size.h];
    ensure!(
        declared_size == size,
        "Aseprite metadata describes a {declared_size:?} atlas, but the texture is {size:?}"
    );
    let mut set = AnimationSet::new(texture, size)?;
    let frames = sheet
        .frames
        .into_iter()
        .map(|(name, frame)| frame.into_animation_frame(name, size))
        .collect::<Result<Vec<_>>>()?;
    ensure!(!frames.is_empty(), "Aseprite sheet contains no frames");
    if sheet.meta.frame_tags.is_empty() {
        set.insert("default", AnimationClip::new(frames, Playback::Loop)?)?;
    } else {
        for tag in sheet.meta.frame_tags {
            let clip = tag
                .clip(&frames)
                .with_context(|| format!("read Aseprite tag {:?}", tag.name))?;
            set.insert(tag.name, clip)?;
        }
    }
    Ok(set)
}

impl Frame {
    fn into_animation_frame(
        self,
        name: String,
        [width, height]: [u32; 2],
    ) -> Result<AnimationFrame> {
        ensure!(!name.is_empty(), "Aseprite frame name is empty");
        ensure!(
            !self.rotated,
            "Aseprite frame {name:?} uses rotated atlas packing"
        );
        ensure!(
            self.duration > 0,
            "Aseprite frame {name:?} has zero duration"
        );
        let Rect { x, y, w, h } = self.frame;
        ensure!(
            w > 0 && h > 0 && x <= width && w <= width - x && y <= height && h <= height - y,
            "Aseprite frame {name:?} exceeds the atlas or has an empty rectangle"
        );
        let frame = AnimationFrame::new(name, [x, y, w, h], Duration::from_millis(self.duration));
        if !self.trimmed {
            return Ok(frame);
        }
        let source = self
            .sprite_source_size
            .with_context(|| format!("trimmed frame {:?} needs spriteSourceSize", frame.name()))?;
        let canvas = self
            .source_size
            .with_context(|| format!("trimmed frame {:?} needs sourceSize", frame.name()))?;
        ensure!(
            [source.w, source.h] == [w, h],
            "trimmed frame {:?} has mismatched atlas and source rectangles",
            frame.name()
        );
        frame.with_source_canvas([source.x, source.y], [canvas.w, canvas.h])
    }
}

impl Tag {
    fn clip(&self, frames: &[AnimationFrame]) -> Result<AnimationClip> {
        ensure!(
            self.from <= self.to && self.to < frames.len(),
            "frame range {}..={} exceeds {} exported frames",
            self.from,
            self.to,
            frames.len()
        );
        let repeat = match &self.repeat {
            None => 0,
            Some(Repeat::Number(count)) => *count,
            Some(Repeat::String(count)) => count.parse().context("invalid repeat count")?,
        };
        let mut sequence = frames[self.from..=self.to].to_vec();
        if matches!(
            self.direction,
            Direction::Reverse | Direction::PingPongReverse
        ) {
            sequence.reverse();
        }
        let count = sequence.len();
        let ping_pong = count > 1
            && matches!(
                self.direction,
                Direction::PingPong | Direction::PingPongReverse
            );
        if ping_pong {
            // The turn and the loop boundary share a frame with the next leg.
            sequence.extend_from_within(1..count - 1);
            sequence[count..].reverse();
        }
        let clip = AnimationClip::new(sequence, Playback::Loop)?;
        if repeat == 0 {
            return Ok(clip);
        }
        let duration = if ping_pong {
            let cycle = clip.duration();
            let tail = if repeat % 2 == 0 {
                let first = match self.direction {
                    Direction::PingPongReverse => self.to,
                    _ => self.from,
                };
                frames[first].duration()
            } else {
                frames[self.from..=self.to]
                    .iter()
                    .map(AnimationFrame::duration)
                    .sum()
            };
            cycle
                .checked_mul(repeat / 2)
                .and_then(|time| time.checked_add(tail))
        } else {
            clip.duration().checked_mul(repeat)
        };
        clip.play_for(duration.context("tag playback duration is too long")?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibe_render::AnimationPlayer;

    #[test]
    fn array_import_preserves_trim_geometry_and_tag_playback() -> Result<()> {
        let json = br#"{
            "frames": [
                {"filename":"start","frame":{"x":0,"y":0,"w":4,"h":2},"duration":100,
                 "trimmed":true,"spriteSourceSize":{"x":2,"y":3,"w":4,"h":2},
                 "sourceSize":{"w":10,"h":10}},
                {"filename":"middle","frame":{"x":4,"y":0,"w":4,"h":4},"duration":200},
                {"filename":"end","frame":{"x":8,"y":0,"w":4,"h":4},"duration":300}
            ],
            "meta":{"size":{"w":12,"h":4},"frameTags":[
                {"name":"walk","from":0,"to":2,"direction":"forward"},
                {"name":"return","from":0,"to":2,"direction":"reverse","repeat":"2"},
                {"name":"bounce","from":0,"to":2,"direction":"pingpong","repeat":2},
                {"name":"back_bounce","from":0,"to":2,"direction":"pingpong_reverse"}
            ]}
        }"#;
        let set = import(TextureId(3), [12, 4], json)?;
        let mut player = AnimationPlayer::default();
        player.play(&set, "walk")?;
        let frame = player.frame(&set).context("missing initial frame")?;
        assert_eq!(
            set.region(frame),
            (TextureId(3), [0.0, 0.0, 4.0 / 12.0, 0.5])
        );
        assert_eq!(
            frame.destination([10.0, 20.0, 20.0, 30.0], 0.0),
            [14.0, 29.0, 8.0, 6.0]
        );
        let rotated = frame.destination([10.0, 20.0, 20.0, 30.0], std::f32::consts::FRAC_PI_2);
        assert!((rotated[0] - 19.0).abs() < 0.001);
        assert!((rotated[1] - 30.0).abs() < 0.001);

        for (tag, time, name) in [
            ("walk", 600, "start"),
            ("return", 0, "end"),
            ("return", 1199, "start"),
            ("return", 1200, "start"),
            ("bounce", 600, "middle"),
            ("bounce", 800, "start"),
            ("bounce", 950, "start"),
            ("back_bounce", 0, "end"),
            ("back_bounce", 600, "middle"),
            ("back_bounce", 800, "end"),
        ] {
            let clip = set
                .clip(tag)
                .with_context(|| format!("missing tag {tag}"))?;
            assert_eq!(
                clip.frame_at(Duration::from_millis(time)).name(),
                name,
                "{tag}"
            );
        }
        player.play(&set, "return")?;
        player.advance(Duration::from_millis(1199));
        assert!(!player.is_finished(&set));
        player.advance(Duration::from_millis(1));
        assert!(player.is_finished(&set));
        Ok(())
    }

    #[test]
    fn hash_import_uses_export_order_and_supplies_a_default_clip() -> Result<()> {
        let json = br#"{
            "frames": {
                "sprite 2.aseprite":{"frame":{"x":0,"y":0,"w":4,"h":4},"duration":10},
                "sprite 10.aseprite":{"frame":{"x":4,"y":0,"w":4,"h":4},"duration":20}
            },
            "meta":{"size":{"w":8,"h":4}}
        }"#;
        let set = import(TextureId(0), [8, 4], json)?;
        let clip = set.clip("default").context("missing default clip")?;
        assert_eq!(clip.frame_at(Duration::ZERO).name(), "sprite 2.aseprite");
        assert_eq!(
            clip.frame_at(Duration::from_millis(10)).name(),
            "sprite 10.aseprite"
        );
        assert_eq!(
            clip.frame_at(Duration::from_millis(30)).name(),
            "sprite 2.aseprite"
        );
        assert!(import(TextureId(0), [16, 4], json).is_err());
        Ok(())
    }

    #[test]
    fn invalid_ranges_and_unsupported_packing_report_context() {
        let json = r#"{
            "frames":[{"filename":"only","frame":{"x":0,"y":0,"w":4,"h":4},"duration":10}],
            "meta":{"size":{"w":4,"h":4},"frameTags":[{"name":"invalid","from":0,"to":1}]}
        }"#;
        let error = import(TextureId(0), [4, 4], json.as_bytes()).expect_err("invalid frame range");
        let details = format!("{error:#}");
        assert!(details.contains("invalid"));
        assert!(details.contains("frame range"));

        let json = json.replace(r#""duration":10"#, r#""duration":10,"rotated":true"#);
        let error = import(TextureId(0), [4, 4], json.as_bytes()).expect_err("rotated packing");
        assert!(error.to_string().contains("rotated atlas packing"));
    }
}
