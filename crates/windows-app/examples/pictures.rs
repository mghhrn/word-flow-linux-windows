//! Developer tool: writes the icon of the program, the picture of the installer beside it, and pictures of it and the capsule to look at.
//! `cargo run -p wordflow-windows-app --example pictures -- packaging/windows/word-flow.ico [folder]`

use std::fs;
use std::path::Path;
use wordflow_windows_app::shape::{Box2, Canvas, Icon, WHITE, draw_bars, icon};

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    fs::write(&arguments[0], ico(&[16, 20, 24, 32, 40, 48, 64, 256])).unwrap();
    fs::write(Path::new(&arguments[0]).with_file_name("welcome.bmp"), welcome()).unwrap();
    let Some(folder) = arguments.get(1) else { return };
    for (name, kind) in [("normal", Icon::Normal), ("recording", Icon::Recording), ("attention", Icon::NeedsAttention)]
    {
        for size in [16, 24, 32, 256] {
            let canvas = icon(kind, size);
            fs::write(Path::new(folder).join(format!("{name}-{size}.bmp")), bmp(&canvas)).unwrap();
        }
    }
    for (name, bars) in [("bars", Some([6.0, 9.0, 13.0, 17.0, 20.0, 17.0, 13.0, 9.0, 6.0])), ("dots", None)] {
        let mut canvas = Canvas::new(288, 136);
        let whole = Box2 { x: 0.0, y: 0.0, width: 288.0, height: 136.0 };
        canvas.rounded(whole, 68.0, [0.114, 0.114, 0.125, 1.0]);
        canvas.outline(whole, 68.0, 4.0, [1.0, 1.0, 1.0, 0.25]);
        draw_bars(&mut canvas, whole, 4.0, bars, WHITE);
        fs::write(Path::new(folder).join(format!("{name}.bmp")), bmp(&canvas)).unwrap();
    }
}

/// The left side of the installer's first and last page, in the size and format it wants: 164 by 314, 24 bit.
fn welcome() -> Vec<u8> {
    let (width, height) = (164, 314);
    let mut canvas = Canvas::new(width, height);
    let whole = Box2 { x: 0.0, y: 0.0, width: width as f32, height: height as f32 };
    canvas.rounded(whole, 0.0, [0.114, 0.114, 0.125, 1.0]);
    let middle = Box2 { x: 0.0, y: 97.0, width: width as f32, height: 120.0 };
    draw_bars(&mut canvas, middle, 2.4, Some([6.0, 9.0, 13.0, 17.0, 20.0, 17.0, 13.0, 9.0, 6.0]), WHITE);
    let pixels: Vec<u8> =
        upside_down(&canvas).chunks_exact(4).flat_map(|pixel| [pixel[0], pixel[1], pixel[2]]).collect();
    let mut file = b"BM".to_vec();
    file.extend([54 + pixels.len() as u32, 0, 54].into_iter().flat_map(u32::to_le_bytes));
    let mut about = header(width, height as i32, pixels.len());
    about[14] = 24; // bits per pixel
    file.extend(about);
    file.extend(pixels);
    file
}

/// The header of a picture with 32 bits per pixel. Icons give twice the height, for a mask after the picture.
fn header(width: usize, height: i32, size: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend(40u32.to_le_bytes());
    bytes.extend((width as i32).to_le_bytes());
    bytes.extend(height.to_le_bytes());
    bytes.extend([1u16, 32].into_iter().flat_map(u16::to_le_bytes));
    bytes.extend([0, size as u32, 0, 0, 0, 0].into_iter().flat_map(u32::to_le_bytes));
    bytes
}

fn upside_down(canvas: &Canvas) -> Vec<u8> {
    canvas.icon_bgra().chunks_exact(canvas.width * 4).rev().flatten().copied().collect()
}

fn bmp(canvas: &Canvas) -> Vec<u8> {
    let pixels = upside_down(canvas);
    let mut file = b"BM".to_vec();
    file.extend([54 + pixels.len() as u32, 0, 54].into_iter().flat_map(u32::to_le_bytes));
    file.extend(header(canvas.width, canvas.height as i32, pixels.len()));
    file.extend(pixels);
    file
}

fn ico(sizes: &[usize]) -> Vec<u8> {
    let pictures: Vec<Vec<u8>> = sizes
        .iter()
        .map(|size| {
            let pixels = upside_down(&icon(Icon::Normal, *size));
            let mask = vec![0u8; size.div_ceil(32) * 4 * size];
            [header(*size, 2 * *size as i32, pixels.len() + mask.len()), pixels, mask].concat()
        })
        .collect();
    let mut file = Vec::new();
    file.extend([0u16, 1, sizes.len() as u16].into_iter().flat_map(u16::to_le_bytes));
    let mut place = 6 + 16 * sizes.len();
    for (size, picture) in sizes.iter().zip(&pictures) {
        // 256 is written as 0.
        file.extend([*size as u8, *size as u8, 0, 0, 1, 0, 32, 0]);
        file.extend([picture.len() as u32, place as u32].into_iter().flat_map(u32::to_le_bytes));
        place += picture.len();
    }
    pictures.iter().for_each(|picture| file.extend(picture));
    file
}
