//! ピクセルバッファへの描画。色は 0x00RRGGBB（softbuffer の形式）。

use cosmic_text::Color;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x as f32
            && y >= self.y as f32
            && x < (self.x + self.w) as f32
            && y < (self.y + self.h) as f32
    }

    pub fn intersect(&self, other: &Rect) -> Rect {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = (self.x + self.w).min(other.x + other.w);
        let y1 = (self.y + self.h).min(other.y + other.h);
        Rect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
    }
}

pub struct Canvas<'a> {
    pixels: &'a mut [u32],
    width: i32,
    height: i32,
    clip: Rect,
}

impl<'a> Canvas<'a> {
    pub fn new(pixels: &'a mut [u32], width: u32, height: u32) -> Self {
        let (width, height) = (width as i32, height as i32);
        Self {
            pixels,
            width,
            height,
            clip: Rect::new(0, 0, width, height),
        }
    }

    /// 以降の描画を `rect` の内側に限る。`None` で解除。
    pub fn set_clip(&mut self, rect: Option<Rect>) {
        let full = Rect::new(0, 0, self.width, self.height);
        self.clip = match rect {
            Some(rect) => rect.intersect(&full),
            None => full,
        };
    }

    pub fn fill(&mut self, rect: Rect, color: Color) {
        let rect = rect.intersect(&self.clip);
        if rect.w == 0 || rect.h == 0 {
            return;
        }
        let alpha = color.a() as u32;
        if alpha == 0 {
            return;
        }
        let opaque = (color.r() as u32) << 16 | (color.g() as u32) << 8 | color.b() as u32;
        for y in rect.y..rect.y + rect.h {
            let start = (y * self.width + rect.x) as usize;
            let row = &mut self.pixels[start..start + rect.w as usize];
            if alpha == 255 {
                row.fill(opaque);
            } else {
                for pixel in row {
                    *pixel = blend(*pixel, color, alpha);
                }
            }
        }
    }
}

fn blend(dst: u32, src: Color, alpha: u32) -> u32 {
    let inverse = 255 - alpha;
    let channel = |shift: u32, value: u8| {
        let below = (dst >> shift) & 0xff;
        ((value as u32 * alpha + below * inverse + 127) / 255) << shift
    };
    channel(16, src.r()) | channel(8, src.g()) | channel(0, src.b())
}
