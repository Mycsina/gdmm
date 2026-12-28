//! Decoding and painting icons from locally installed Grim Dawn archives.

use eframe::egui;
use gd_data::record::{FieldValue, Record};

const TEX_HEADER_SIZE: usize = 12;
const DDS_HEADER_SIZE: usize = 128;
const MAX_DIMENSION: usize = 512;

const BITMAP_FIELDS: [&str; 6] = [
    "bitmap",
    "artifactBitmap",
    "artifactFormulaBitmapName",
    "relicBitmap",
    "shardBitmap",
    "bitmapFemale",
];

/// Try paths in field priority order, including later candidates if an archive
/// is missing or cannot decode an earlier texture.
pub(crate) fn item_bitmaps(record: &Record) -> impl Iterator<Item = &str> {
    BITMAP_FIELDS.into_iter().flat_map(|name| {
        record
            .fields
            .iter()
            .filter(move |field| field.name == name)
            .flat_map(|field| &field.values)
            .filter_map(|value| match value {
                FieldValue::Str(path) if !path.trim().is_empty() => Some(path.trim()),
                _ => None,
            })
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DecodedIcon {
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) rgba: Vec<u8>,
}

#[derive(Clone, Copy)]
enum BlockFormat {
    Bc1,
    Bc2,
    Bc3,
}

impl BlockFormat {
    fn block_bytes(self) -> usize {
        match self {
            Self::Bc1 => 8,
            Self::Bc2 | Self::Bc3 => 16,
        }
    }
}

enum PixelFormat {
    Bgr(usize),
    Block(BlockFormat),
}

impl PixelFormat {
    fn from_header(dds: &[u8]) -> Result<Self, String> {
        let flags = u32_at(dds, 80);
        if flags & 0x4 != 0 {
            return Ok(Self::Block(match &dds[84..88] {
                b"DXT1" => BlockFormat::Bc1,
                b"DXT3" => BlockFormat::Bc2,
                b"DXT5" => BlockFormat::Bc3,
                _ => return Err("unsupported DDS compression".into()),
            }));
        }
        let bits = u32_at(dds, 88);
        let masks = [92, 96, 100, 104].map(|offset| u32_at(dds, offset));
        // Installed DDSR files may omit the masks and alpha flag, including
        // for BGRA textures with meaningful alpha.
        let bgr_masks = masks[..3] == [0x00ff0000, 0x0000ff00, 0x000000ff];
        let supported_masks = masks == [0; 4]
            || (bgr_masks && (masks[3] == 0 || (bits == 32 && masks[3] == 0xff000000)));
        if flags & 0x40 == 0 || !matches!(bits, 24 | 32) || !supported_masks {
            return Err("unsupported DDS pixel format".into());
        }
        Ok(Self::Bgr((bits / 8) as usize))
    }

    fn level_bytes(&self, width: usize, height: usize, row_alignment: usize) -> usize {
        match *self {
            Self::Bgr(bytes) => (width * bytes).next_multiple_of(row_alignment) * height,
            Self::Block(format) => width.div_ceil(4) * height.div_ceil(4) * format.block_bytes(),
        }
    }
}

/// Decode the largest image from a TEX v2/v3 wrapper or a bare DDS surface.
pub(crate) fn decode_tex(data: &[u8]) -> Result<DecodedIcon, String> {
    let dds = match data.get(..4) {
        Some(b"DDSR" | b"DDS ") => data,
        Some(b"TEX\x02" | b"TEX\x03") if data.len() >= TEX_HEADER_SIZE => {
            let size = u32_at(data, 8) as usize;
            data[TEX_HEADER_SIZE..]
                .get(..size)
                .ok_or("truncated TEX payload")?
        }
        _ => return Err("unsupported or truncated TEX header".into()),
    };
    if dds.len() < DDS_HEADER_SIZE {
        return Err("truncated DDS header".into());
    }
    let reversed = match &dds[..4] {
        b"DDSR" => true,
        b"DDS " => false,
        _ => return Err("unsupported DDS magic".into()),
    };
    if u32_at(dds, 4) != 124 || u32_at(dds, 76) != 32 {
        return Err("invalid DDS header size".into());
    }
    let (width, height) = (u32_at(dds, 16) as usize, u32_at(dds, 12) as usize);
    if !(1..=MAX_DIMENSION).contains(&width) || !(1..=MAX_DIMENSION).contains(&height) {
        return Err("unsupported icon dimensions".into());
    }

    let format = PixelFormat::from_header(dds)?;
    let mut row_alignment = 1;
    if let PixelFormat::Bgr(bytes) = format
        && u32_at(dds, 8) & 0x8 != 0
    {
        let row_bytes = width * bytes;
        let pitch = u32_at(dds, 20) as usize;
        if pitch != row_bytes && pitch != row_bytes.next_multiple_of(4) {
            return Err("unsupported DDS row pitch".into());
        }
        if pitch > row_bytes {
            row_alignment = 4;
        }
    }

    let mip0_bytes = format.level_bytes(width, height, row_alignment);
    let mut mip0_offset = DDS_HEADER_SIZE;
    if reversed {
        // DDSR puts the smallest declared mips first. Standard DDS and
        // single-mip DDSR both start with mip0 immediately after the header.
        let mip_count = u32_at(dds, 28);
        if mip_count > width.max(height).ilog2() + 1 {
            return Err("invalid DDSR mip count".into());
        }
        for level in 1..mip_count {
            mip0_offset += format.level_bytes(
                (width >> level).max(1),
                (height >> level).max(1),
                row_alignment,
            );
        }
    }
    let mip0 = dds
        .get(mip0_offset..mip0_offset + mip0_bytes)
        .ok_or("truncated DDS mip0")?;

    let rgba = match format {
        PixelFormat::Bgr(bytes) => {
            let row_bytes = width * bytes;
            let mut rgba = Vec::with_capacity(width * height * 4);
            for row in mip0.chunks_exact(row_bytes.next_multiple_of(row_alignment)) {
                for pixel in row[..row_bytes].chunks_exact(bytes) {
                    rgba.extend([
                        pixel[2],
                        pixel[1],
                        pixel[0],
                        pixel.get(3).copied().unwrap_or(255),
                    ]);
                }
            }
            rgba
        }
        PixelFormat::Block(format) => decode_blocks(mip0, width, height, format),
    };
    Ok(DecodedIcon {
        width,
        height,
        rgba,
    })
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn decode_blocks(data: &[u8], width: usize, height: usize, format: BlockFormat) -> Vec<u8> {
    let mut rgba = vec![0; width * height * 4];
    let blocks_per_row = width.div_ceil(4);
    for (index, block) in data.chunks_exact(format.block_bytes()).enumerate() {
        let x = index % blocks_per_row * 4;
        let y = index / blocks_per_row * 4;
        let (colors, alpha) = match format {
            BlockFormat::Bc1 => (block, None),
            BlockFormat::Bc2 => {
                let bits = u64::from_le_bytes(block[..8].try_into().unwrap());
                let alpha = std::array::from_fn(|i| ((bits >> (4 * i)) & 15) as u8 * 17);
                (&block[8..], Some(alpha))
            }
            BlockFormat::Bc3 => (&block[8..], Some(decode_bc3_alpha(&block[..8]))),
        };

        let palette = color_palette(colors, alpha.is_some());
        let indices = u32_at(colors, 4);
        for row in 0..4.min(height - y) {
            for col in 0..4.min(width - x) {
                let i = row * 4 + col;
                let mut pixel = palette[((indices >> (2 * i)) & 3) as usize];
                if let Some(alpha) = alpha {
                    pixel[3] = alpha[i];
                }
                let dest = ((y + row) * width + x + col) * 4;
                rgba[dest..dest + 4].copy_from_slice(&pixel);
            }
        }
    }
    rgba
}

fn color_palette(block: &[u8], force_four_colors: bool) -> [[u8; 4]; 4] {
    let first = u16::from_le_bytes([block[0], block[1]]);
    let second = u16::from_le_bytes([block[2], block[3]]);
    let a = rgb565(first);
    let b = rgb565(second);
    if force_four_colors || first > second {
        [a, b, mix_color(a, b, 1, 3), mix_color(a, b, 2, 3)]
    } else {
        [a, b, mix_color(a, b, 1, 2), [0; 4]]
    }
}

fn rgb565(value: u16) -> [u8; 4] {
    let r = (value >> 11) as u8;
    let g = ((value >> 5) & 63) as u8;
    let b = (value & 31) as u8;
    [
        (r << 3) | (r >> 2),
        (g << 2) | (g >> 4),
        (b << 3) | (b >> 2),
        255,
    ]
}

fn mix_color(a: [u8; 4], b: [u8; 4], weight: u16, total: u16) -> [u8; 4] {
    std::array::from_fn(|i| interpolate(a[i], b[i], weight, total))
}

fn interpolate(a: u8, b: u8, weight: u16, total: u16) -> u8 {
    ((u16::from(a) * (total - weight) + u16::from(b) * weight) / total) as u8
}

fn decode_bc3_alpha(block: &[u8]) -> [u8; 16] {
    let (a, b) = (block[0], block[1]);
    let palette = if a > b {
        [
            a,
            b,
            interpolate(a, b, 1, 7),
            interpolate(a, b, 2, 7),
            interpolate(a, b, 3, 7),
            interpolate(a, b, 4, 7),
            interpolate(a, b, 5, 7),
            interpolate(a, b, 6, 7),
        ]
    } else {
        [
            a,
            b,
            interpolate(a, b, 1, 5),
            interpolate(a, b, 2, 5),
            interpolate(a, b, 3, 5),
            interpolate(a, b, 4, 5),
            0,
            255,
        ]
    };
    let bits = u64::from_le_bytes(block.try_into().unwrap()) >> 16;
    std::array::from_fn(|i| palette[((bits >> (3 * i)) & 7) as usize])
}

/// Center an aspect-fitted source image in the available rectangle.
pub(crate) fn fit_icon(tile: egui::Rect, source: egui::Vec2) -> egui::Rect {
    let scale = (tile.width() / source.x).min(tile.height() / source.y);
    egui::Rect::from_center_size(tile.center(), source * scale)
}

/// Draw a fixed-size tile for an item icon, with a quiet missing-icon mark.
pub(crate) fn draw_item_tile(
    ui: &mut egui::Ui,
    texture: Option<&egui::TextureHandle>,
    tile_size: egui::Vec2,
    rarity: crate::palette::Rarity,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(tile_size, egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);
        let inner = rect.shrink(2.0_f32.min(tile_size.min_elem() / 4.0));
        if let Some(texture) = texture {
            painter.image(
                texture.id(),
                fit_icon(inner, texture.size_vec2()),
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        } else {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "—",
                egui::FontId::proportional(12.0),
                crate::palette::NEUTRAL,
            );
        }
        painter.rect_stroke(
            rect,
            4.0,
            egui::Stroke::new(1.0, rarity.color().gamma_multiply(0.45)),
        );
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use gd_data::record::Field;

    fn texture(width: u32, height: u32, fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut data = vec![0; TEX_HEADER_SIZE + DDS_HEADER_SIZE];
        data[..4].copy_from_slice(b"TEX\x02");
        data[8..12].copy_from_slice(&((DDS_HEADER_SIZE + payload.len()) as u32).to_le_bytes());
        let dds = &mut data[TEX_HEADER_SIZE..];
        dds[..4].copy_from_slice(b"DDSR");
        write_u32(dds, 4, 124);
        write_u32(dds, 12, height);
        write_u32(dds, 16, width);
        write_u32(dds, 76, 32);
        write_u32(dds, 80, if *fourcc == [0; 4] { 0x40 } else { 0x4 });
        dds[84..88].copy_from_slice(fourcc);
        write_u32(dds, 88, 32);
        data.extend_from_slice(payload);
        data
    }

    fn write_u32(data: &mut [u8], offset: usize, value: u32) {
        data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    #[test]
    fn dxt1_handles_both_color_modes_and_clips_edge_blocks() {
        // RGB565 endpoints red/blue then blue/red, with selectors 0, 1, 2, 3.
        let blocks = [
            0x00, 0xf8, 0x1f, 0x00, 0xe4, 0xe4, 0xe4, 0xe4, 0x1f, 0x00, 0x00, 0xf8, 0x0e, 0x0e,
            0x0e, 0x0e,
        ];
        let decoded = decode_tex(&texture(6, 3, b"DXT1", &blocks)).unwrap();
        let row: [[u8; 4]; 6] = [
            [255, 0, 0, 255],
            [0, 0, 255, 255],
            [170, 0, 85, 255],
            [85, 0, 170, 255],
            [127, 0, 127, 255],
            [0, 0, 0, 0],
        ];
        assert_eq!((decoded.width, decoded.height), (6, 3));
        assert_eq!(decoded.rgba, row.as_flattened().repeat(3));
    }

    #[test]
    fn dxt3_uses_four_color_mode_and_expands_explicit_alpha() {
        let block = [
            0xf0, 0x81, 0, 0, 0, 0, 0, 0, // Alpha for first row: 0, 15, 1, 8.
            0x1f, 0, 0, 0xf8, 0xe4, 0, 0, 0, // Ascending endpoints still make four colors.
        ];
        let decoded = decode_tex(&texture(4, 1, b"DXT3", &block)).unwrap();
        assert_eq!(
            decoded.rgba,
            [
                0, 0, 255, 0, 255, 0, 0, 255, 85, 0, 170, 17, 170, 0, 85, 136
            ]
        );
    }

    #[test]
    fn dxt5_interpolates_both_alpha_modes() {
        let selectors: u64 = (0..8).map(|i| i << (3 * i)).sum();
        for (a, b, expected) in [
            (210, 0, [210, 0, 180, 150, 120, 90, 60, 30]),
            (10, 110, [10, 110, 30, 50, 70, 90, 0, 255]),
        ] {
            let mut block = [0; 16];
            block[..2].copy_from_slice(&[a, b]);
            block[2..8].copy_from_slice(&selectors.to_le_bytes()[..6]);
            block[8..].copy_from_slice(&[0x1f, 0, 0, 0xf8, 0xff, 0xff, 0xff, 0xff]);
            let decoded = decode_tex(&texture(4, 2, b"DXT5", &block)).unwrap();
            for (pixel, alpha) in decoded.rgba.chunks_exact(4).zip(expected) {
                assert_eq!(pixel, [170, 0, 85, alpha]);
            }
        }
    }

    #[test]
    fn v2_ddsr_bgra_retains_alpha_and_ignores_trailing_bytes() {
        let tex = texture(2, 1, &[0; 4], &[1, 2, 3, 0, 7, 8, 9, 128, 88, 99]);
        assert_eq!(decode_tex(&tex).unwrap().rgba, [3, 2, 1, 0, 9, 8, 7, 128]);
    }

    #[test]
    fn v3_standard_dds_keeps_mip0_and_accepts_512_pixel_sources() {
        let mut payload = [4, 17, 250, 128].repeat(512 * 2);
        payload.extend([99; 256 * 4]);
        let mut tex = texture(512, 2, &[0; 4], &payload);
        tex[3] = 3;
        let dds = &mut tex[TEX_HEADER_SIZE..];
        dds[..4].copy_from_slice(b"DDS ");
        write_u32(dds, 28, 2);
        write_u32(dds, 80, 0x41);
        for (offset, mask) in [(92, 0xff0000), (96, 0xff00), (100, 0xff), (104, 0xff000000)] {
            write_u32(dds, offset, mask);
        }
        let decoded = decode_tex(&tex).unwrap();
        assert_eq!((decoded.width, decoded.height), (512, 2));
        assert_eq!(decoded.rgba, [250, 17, 4, 128].repeat(512 * 2));
    }

    #[test]
    fn ddsr_mip0_follows_smaller_levels() {
        let mut tex = texture(
            2,
            2,
            &[0; 4],
            &[
                9, 8, 7, 6, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 99,
            ],
        );
        write_u32(&mut tex[TEX_HEADER_SIZE..], 28, 2);
        assert_eq!(
            decode_tex(&tex).unwrap().rgba,
            [3, 2, 1, 4, 7, 6, 5, 8, 11, 10, 9, 12, 15, 14, 13, 16]
        );
    }

    #[test]
    fn bgr24_accepts_pitch_padding_and_sets_opaque_alpha() {
        let mut tex = texture(1, 2, &[0; 4], &[1, 2, 3, 99, 4, 5, 6, 99]);
        let dds = &mut tex[TEX_HEADER_SIZE..];
        write_u32(dds, 8, 0x8);
        write_u32(dds, 20, 4);
        write_u32(dds, 88, 24);
        assert_eq!(decode_tex(dds).unwrap().rgba, [3, 2, 1, 255, 6, 5, 4, 255]);
    }

    #[test]
    fn rejects_missing_mip0_and_dimensions_over_the_limit() {
        let truncated = texture(5, 4, b"DXT1", &[0; 15]);
        assert!(decode_tex(&truncated).is_err());
        assert!(decode_tex(&texture(513, 1, b"DXT1", &[0; 8])).is_err());
        assert!(decode_tex(&texture(0, 1, b"DXT1", &[0; 8])).is_err());
        for len in 0..TEX_HEADER_SIZE + DDS_HEADER_SIZE {
            assert!(decode_tex(&truncated[..len]).is_err());
        }
    }

    #[test]
    fn fits_weapon_and_armor_shapes_in_both_square_and_rectangular_tiles() {
        let square = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(40.0, 40.0));
        let wide = fit_icon(square, egui::vec2(192.0, 96.0));
        assert_eq!(wide.size(), egui::vec2(40.0, 20.0));
        assert_eq!(wide.center(), square.center());
        let rectangle = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(48.0, 64.0));
        let tall = fit_icon(rectangle, egui::vec2(96.0, 192.0));
        assert_eq!(tall.size(), egui::vec2(32.0, 64.0));
        assert_eq!(tall.center(), rectangle.center());
    }

    #[test]
    fn bitmap_lookup_follows_field_priority_and_skips_empty_or_nonstring_values() {
        let mut record = Record {
            path: "example.dbr".into(),
            type_name: "Item".into(),
            fields: [
                ("bitmapFemale", "female.tex"),
                ("shardBitmap", "shard.tex"),
                ("artifactFormulaBitmapName", "formula.tex"),
                ("relicBitmap", "relic.tex"),
                ("artifactBitmap", "artifact.tex"),
                ("bitmap", "base.tex"),
            ]
            .into_iter()
            .map(|(name, path)| Field {
                name: name.into(),
                values: vec![
                    FieldValue::UInt(0),
                    FieldValue::Str(" ".into()),
                    FieldValue::Str(path.into()),
                ],
            })
            .collect(),
        };
        let expected = [
            "base.tex",
            "artifact.tex",
            "formula.tex",
            "relic.tex",
            "shard.tex",
            "female.tex",
        ];
        assert_eq!(item_bitmaps(&record).collect::<Vec<_>>(), expected);
        record.fields.last_mut().unwrap().values.pop();
        assert_eq!(item_bitmaps(&record).next(), Some("artifact.tex"));
    }
}
