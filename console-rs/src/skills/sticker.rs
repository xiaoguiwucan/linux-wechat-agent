//! The group chat path uses only local artwork. Never send conversation text
//! to an external image search or deliver an unreviewed third-party image.
use ab_glyph::{point, Font, ScaleFont};
const N: usize = 360;
type Color = [u8; 3];
const INK: Color = [58, 43, 42];
const FUR: Color = [255, 250, 230];
const PINK: Color = [253, 147, 137];

struct Canvas(Vec<u8>);
impl Canvas {
    fn oval(&mut self, x: i32, y: i32, rx: i32, ry: i32, color: Color) {
        for j in (y - ry).max(0)..=(y + ry).min(N as i32 - 1) {
            for i in (x - rx).max(0)..=(x + rx).min(N as i32 - 1) {
                if ((i - x) * ry).pow(2) + ((j - y) * rx).pow(2) <= (rx * ry).pow(2) {
                    let at = (j as usize * N + i as usize) * 3;
                    self.0[at..at + 3].copy_from_slice(&color);
                }
            }
        }
    }
    fn label(&mut self, text: &str) -> Result<(), String> {
        let font = crate::report::font()?;
        let size = (306. / text.chars().count().max(1) as f32).min(60.);
        let scale =
            font.as_scaled(size * font.height_unscaled() / font.units_per_em().unwrap_or(1000.));
        let width: f32 = text
            .chars()
            .map(|c| scale.h_advance(scale.glyph_id(c)))
            .sum();
        let mut x = (N as f32 - width) / 2.;
        for c in text.chars() {
            let id = scale.glyph_id(c);
            let g = id.with_scale_and_position(scale.scale(), point(x, 300. + size / 3.));
            if let Some(shape) = font.outline_glyph(g) {
                let bounds = shape.px_bounds();
                shape.draw(|gx, gy, a| {
                    let i = gx as i32 + bounds.min.x as i32;
                    let j = gy as i32 + bounds.min.y as i32;
                    if (0..N as i32).contains(&i) && (0..N as i32).contains(&j) {
                        let at = (j as usize * N + i as usize) * 3;
                        for (dst, src) in self.0[at..at + 3].iter_mut().zip(INK) {
                            *dst = (*dst as f32 * (1. - a) + src as f32 * a).round() as u8;
                        }
                    }
                });
            }
            x += scale.h_advance(id);
        }
        Ok(())
    }
}

fn draw(text: &str) -> Result<Vec<u8>, String> {
    let sad = ["哭", "难过", "委屈", "累", "裂开", "烦", "无语"]
        .iter()
        .any(|p| text.contains(p));
    let bg = if sad {
        [200, 225, 250]
    } else {
        [252, 221, 143]
    };
    let mut c = Canvas(bg.repeat(N * N));
    for x in [107, 253] {
        c.oval(x, 77, 47, 52, INK);
        c.oval(x, 77, 40, 45, FUR);
        c.oval(x, 77, 28, 32, PINK);
    }
    c.oval(180, 148, 141, 103, INK);
    c.oval(180, 148, 134, 96, FUR);
    for x in [119, 241] {
        c.oval(x, 138, 15, 21, INK);
        c.oval(x - 4, 130, 5, 6, [255; 3]);
        if sad {
            c.oval(x, 177, 10, 24, [115, 191, 238]);
        } else {
            c.oval(x + (x - 180) / 3, 178, 21, 11, PINK);
        }
    }
    c.oval(180, 154, 9, 6, INK);
    if sad {
        c.oval(180, 199, 27, 17, INK);
        c.oval(180, 206, 30, 18, FUR);
    } else {
        c.oval(180, 185, 24, 21, INK);
        c.oval(180, 194, 16, 8, PINK);
    }
    let label: String = text.trim().chars().take(12).collect();
    c.label(&label)?;
    let mut data = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut data, N as u32, N as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|_| "表情图编码失败")?;
        writer
            .write_image_data(&c.0)
            .map_err(|_| "表情图写入失败")?;
        writer.finish().map_err(|_| "表情图写入失败")?;
    }
    Ok(data)
}

pub(super) async fn render(label: &str) -> Result<Vec<u8>, String> {
    let text = label.to_owned();
    tokio::task::spawn_blocking(move || draw(&text))
        .await
        .map_err(|_| "本地表情生成任务失败")?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn png_uses_label_and_mood() {
        if crate::report::font().is_err() {
            return;
        }
        let a = draw("笑死").unwrap();
        let b = draw("委屈").unwrap();
        assert_ne!(a, b);
        let decoder = png::Decoder::new(a.as_slice());
        let reader = decoder.read_info().unwrap();
        assert_eq!(reader.info().width, 360);
    }
}
