//! Draws the capsule and the icons, pixel by pixel. Needs nothing from Windows, so it can be looked at anywhere.

/// Red, green, blue and strength, each from 0 to 1.
pub type Color = [f32; 4];

pub const WHITE: Color = [1.0, 1.0, 1.0, 1.0];

/// A picture with premultiplied colours, as Windows wants them for see-through windows.
#[derive(Clone)]
pub struct Canvas {
    pub width: usize,
    pub height: usize,
    pixels: Vec<Color>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Box2 {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Canvas {
    pub fn new(width: usize, height: usize) -> Canvas {
        Canvas { width, height, pixels: vec![[0.0; 4]; width * height] }
    }

    /// Puts a colour over the pixel. `cover` is how much of it is covered.
    fn blend(&mut self, x: usize, y: usize, color: Color, cover: f32) {
        let alpha = color[3] * cover.clamp(0.0, 1.0);
        let pixel = &mut self.pixels[y * self.width + x];
        for (channel, value) in pixel.iter_mut().zip([color[0], color[1], color[2], 1.0]) {
            *channel = value * alpha + *channel * (1.0 - alpha);
        }
    }

    pub fn rounded(&mut self, area: Box2, radius: f32, color: Color) {
        self.fill(area, |distance| 0.5 - distance, radius, color);
    }

    /// Only the edge, this thick and inside the shape.
    pub fn outline(&mut self, area: Box2, radius: f32, thickness: f32, color: Color) {
        let edge = move |distance: f32| (0.5 - distance).min(0.5 + distance + thickness).clamp(0.0, 1.0);
        self.fill(area, edge, radius, color);
    }

    fn fill(&mut self, area: Box2, cover: impl Fn(f32) -> f32, radius: f32, color: Color) {
        let (half_width, half_height) = (area.width / 2.0, area.height / 2.0);
        let radius = radius.min(half_width).min(half_height);
        let (center_x, center_y) = (area.x + half_width, area.y + half_height);
        let limit = |value: f32, most: usize| (value.max(0.0) as usize).min(most);
        for y in limit(area.y - 1.0, self.height)..limit(area.y + area.height + 2.0, self.height) {
            for x in limit(area.x - 1.0, self.width)..limit(area.x + area.width + 2.0, self.width) {
                // How far the middle of the pixel is outside the shape.
                let dx = (x as f32 + 0.5 - center_x).abs() - (half_width - radius);
                let dy = (y as f32 + 0.5 - center_y).abs() - (half_height - radius);
                let outside = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius;
                self.blend(x, y, color, cover(outside));
            }
        }
    }

    /// `covers` holds how much of each pixel the text covers, row by row.
    pub fn stamp(&mut self, covers: &[u8], width: usize, left: usize, top: usize, color: Color) {
        for (row, line) in covers.chunks_exact(width.max(1)).enumerate() {
            for (column, cover) in line.iter().enumerate() {
                let (x, y) = (left + column, top + row);
                if *cover > 0 && x < self.width && y < self.height {
                    self.blend(x, y, color, f32::from(*cover) / 255.0);
                }
            }
        }
    }

    /// Blue, green, red, alpha, with everything weakened by `strength`.
    pub fn bgra(&self, strength: f32) -> Vec<u8> {
        let byte = |value: f32| (value * strength * 255.0).round().clamp(0.0, 255.0) as u8;
        self.pixels.iter().flat_map(|[red, green, blue, alpha]| [blue, green, red, alpha].map(|v| byte(*v))).collect()
    }

    /// The same without premultiplied colours, as icons want it.
    pub fn icon_bgra(&self) -> Vec<u8> {
        let byte = |value: f32| (value * 255.0).round().clamp(0.0, 255.0) as u8;
        self.pixels
            .iter()
            .flat_map(|[red, green, blue, alpha]| {
                let whole = if *alpha > 0.0 { 1.0 / alpha } else { 0.0 };
                [byte(blue * whole), byte(green * whole), byte(red * whole), byte(*alpha)]
            })
            .collect()
    }
}

/// Nine bars, or nine dots when `bars` is `None`, in the middle of `area`.
pub fn draw_bars(canvas: &mut Canvas, area: Box2, scale: f32, bars: Option<[f32; 9]>, color: Color) {
    let thickness = if bars.is_some() { 2.5 } else { 3.5 } * scale;
    for index in 0..9 {
        let length = bars.map_or(thickness, |bars| bars[index] * scale).max(thickness);
        let x = area.x + area.width / 2.0 + (index as f32 - 4.0) * 5.5 * scale;
        let bar =
            Box2 { x: x - thickness / 2.0, y: area.y + (area.height - length) / 2.0, width: thickness, height: length };
        canvas.rounded(bar, thickness / 2.0, color);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Normal,
    Recording,
    NeedsAttention,
}

/// The app's icon, drawn for its size. A tile of its own colour shows on light and on dark taskbars.
pub fn icon(kind: Icon, size: usize) -> Canvas {
    let mut canvas = Canvas::new(size, size);
    let unit = size as f32 / 128.0;
    let place = |x: f32, y: f32, width: f32, height: f32| Box2 {
        x: x * unit,
        y: y * unit,
        width: width * unit,
        height: height * unit,
    };
    let tile = match kind {
        Icon::Recording => [0.82, 0.13, 0.16, 1.0],
        _ => [0.17, 0.17, 0.19, 1.0],
    };
    // Small icons use the whole space, and fewer, thicker bars.
    let is_small = size <= 32;
    let margin = if is_small { 2.0 } else { 8.0 };
    canvas.rounded(place(margin, margin, 128.0 - 2.0 * margin, 128.0 - 2.0 * margin), 26.0 * unit, tile);
    canvas.outline(
        place(margin, margin, 128.0 - 2.0 * margin, 128.0 - 2.0 * margin),
        26.0 * unit,
        (3.0 * unit).max(0.8),
        [1.0, 1.0, 1.0, 0.28],
    );
    let bars: &[(f32, f32, f32)] = if is_small {
        &[(27.0, 14.0, 34.0), (57.0, 14.0, 72.0), (87.0, 14.0, 34.0)]
    } else {
        &[(28.0, 8.0, 16.0), (44.0, 8.0, 40.0), (60.0, 8.0, 68.0), (76.0, 8.0, 40.0), (92.0, 8.0, 16.0)]
    };
    for (x, width, height) in bars {
        canvas.rounded(place(*x, 64.0 - height / 2.0, *width, *height), width / 2.0 * unit, WHITE);
    }
    if kind == Icon::NeedsAttention {
        let badge = place(66.0, 66.0, 60.0, 60.0);
        canvas.rounded(badge, 30.0 * unit, [1.0, 0.72, 0.0, 1.0]);
        let dark = [0.1, 0.1, 0.1, 1.0];
        canvas.rounded(place(90.0, 76.0, 12.0, 24.0), 6.0 * unit, dark);
        canvas.rounded(place(90.0, 104.0, 12.0, 12.0), 6.0 * unit, dark);
    }
    canvas
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shape_is_solid_inside_and_nothing_outside() {
        let mut canvas = Canvas::new(40, 20);
        canvas.rounded(Box2 { x: 2.0, y: 2.0, width: 36.0, height: 16.0 }, 8.0, WHITE);
        let bytes = canvas.bgra(1.0);
        let alpha = |x: usize, y: usize| bytes[(y * 40 + x) * 4 + 3];
        assert_eq!((alpha(20, 10), alpha(0, 0), alpha(39, 19)), (255, 0, 0));
        assert!(alpha(2, 2) < 30, "the corner is round");
        assert!(canvas.bgra(0.5).iter().all(|byte| *byte <= 128));
    }

    #[test]
    fn bars_grow_around_the_middle() {
        let area = Box2 { x: 0.0, y: 0.0, width: 72.0, height: 34.0 };
        let covered = |bars| {
            let mut canvas = Canvas::new(72, 34);
            draw_bars(&mut canvas, area, 1.0, bars, WHITE);
            canvas.bgra(1.0).chunks_exact(4).map(|pixel| u32::from(pixel[3])).sum::<u32>()
        };
        assert!(covered(Some([20.0; 9])) > 3 * covered(Some([2.5; 9])));
        assert!(covered(None) > 0);
    }

    #[test]
    fn the_three_icons_differ_at_every_size() {
        for size in [16, 20, 24, 32, 48, 256] {
            let pictures =
                [Icon::Normal, Icon::Recording, Icon::NeedsAttention].map(|kind| icon(kind, size).icon_bgra());
            assert!(pictures[0] != pictures[1] && pictures[1] != pictures[2] && pictures[0] != pictures[2]);
            assert_eq!(pictures[0].len(), size * size * 4);
        }
    }
}
