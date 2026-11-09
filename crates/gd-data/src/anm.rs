/// ANM animation files (Titan Quest engine lineage, used by Grim Dawn for
/// player and creature animations) carry a small fixed header. Only the
/// frame count and frame rate are needed to derive a base duration; the
/// rest of the file is bone/sample data.
#[derive(Debug)]
pub struct AnmHeader {
    /// Number of animation frames.
    pub frames: u32,
    /// Frames per second the animation is authored at.
    pub fps: u32,
}

impl AnmHeader {
    /// Base duration of the animation in seconds.
    pub fn duration_seconds(&self) -> f32 {
        self.frames as f32 / self.fps as f32
    }
}

/// Parse the header of an ANM v2 animation file.
pub fn parse_anm_header(data: &[u8]) -> Result<AnmHeader, String> {
    if data.len() < 16 {
        return Err("ANM header truncated".into());
    }
    if &data[..4] != b"ANM\x02" {
        return Err(format!(
            "not an ANM v2 animation (magic {:02x} {:02x} {:02x} {:02x})",
            data[0], data[1], data[2], data[3]
        ));
    }
    let frames = u32::from_le_bytes(data[8..12].try_into().unwrap());
    let fps = u32::from_le_bytes(data[12..16].try_into().unwrap());
    if frames == 0 {
        return Err("ANM has zero frames".into());
    }
    if fps == 0 {
        return Err("ANM has zero frame rate".into());
    }
    Ok(AnmHeader { frames, fps })
}
