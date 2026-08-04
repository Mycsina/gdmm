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

#[cfg(test)]
mod tests {
    use super::*;

    fn header(frames: u32, fps: u32) -> Vec<u8> {
        let mut data = vec![0u8; 32];
        data[..4].copy_from_slice(b"ANM\x02");
        data[4..8].copy_from_slice(&56u32.to_le_bytes());
        data[8..12].copy_from_slice(&frames.to_le_bytes());
        data[12..16].copy_from_slice(&fps.to_le_bytes());
        data
    }

    #[test]
    fn parses_frames_and_fps_into_duration() {
        let anm = parse_anm_header(&header(19, 30)).expect("valid ANM parses");
        assert_eq!(anm.frames, 19);
        assert_eq!(anm.fps, 30);
        assert!((anm.duration_seconds() - 19.0 / 30.0).abs() < 1e-6);
    }

    #[test]
    fn truncated_header_errors() {
        assert!(parse_anm_header(&[]).is_err());
        assert!(parse_anm_header(&[0u8; 15]).is_err());
    }

    #[test]
    fn wrong_magic_errors() {
        let mut data = header(19, 30);
        data[0] = b'X';
        let err = parse_anm_header(&data).expect_err("bad magic rejected");
        assert!(err.contains("ANM v2"), "{err}");
    }

    #[test]
    fn zero_frames_or_fps_errors() {
        assert!(parse_anm_header(&header(0, 30)).is_err());
        assert!(parse_anm_header(&header(19, 0)).is_err());
    }
}
