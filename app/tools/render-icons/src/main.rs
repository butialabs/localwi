//! Renders assets/icons/svg/*.svg into the icons localwi.exe embeds (app/assets/icons: tray 32 px,
//! window 128 px, localwi.ico) and the macOS 1024 px app icon. Rerun after editing an SVG.

use std::path::{Path, PathBuf};

use resvg::{tiny_skia, usvg};

const STATES: [&str; 4] = ["running", "starting", "stopped", "error"];
const ICO_SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

fn main() {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let out = app.join("assets").join("icons");
    let src = out.join("svg");
    std::fs::create_dir_all(&out).expect("create assets/icons");
    for state in STATES {
        let svg = svg_tree(&src.join(format!("stack-{state}.svg")));
        for size in [32, 128] {
            let path = out.join(format!("{state}-{size}.png"));
            render(&svg, size).save_png(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            println!("{}", path.display());
        }
    }
    let svg = svg_tree(&src.join("stack-running.svg"));
    let mut dir = ico::IconDir::new(ico::ResourceType::Icon);
    for size in ICO_SIZES {
        let pix = render(&svg, size);
        let img = ico::IconImage::from_rgba_data(size, size, unpremultiply(pix.data()));
        dir.add_entry(ico::IconDirEntry::encode(&img).expect("encode icon"));
    }
    let ico_path: PathBuf = out.join("localwi.ico");
    dir.write(std::fs::File::create(&ico_path).expect("create localwi.ico")).expect("write localwi.ico");
    println!("{}", ico_path.display());

    let svg = svg_tree(&src.join("app-macos.svg"));
    let mac_path = app.join("packaging").join("macos").join("localwi-1024.png");
    render_canvas(&svg, 1024).save_png(&mac_path).unwrap_or_else(|e| panic!("{}: {e}", mac_path.display()));
    println!("{}", mac_path.display());
}

/// The whole canvas, margins included: the macOS icon's transparent border is part of Apple's grid.
fn render_canvas(tree: &usvg::Tree, size: u32) -> tiny_skia::Pixmap {
    let canvas = tree.size();
    let mut pix = tiny_skia::Pixmap::new(size, size).expect("pixmap");
    let transform = tiny_skia::Transform::from_scale(size as f32 / canvas.width(), size as f32 / canvas.height());
    resvg::render(tree, transform, &mut pix.as_mut());
    pix
}

fn svg_tree(path: &Path) -> usvg::Tree {
    let data = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    usvg::Tree::from_data(&data, &usvg::Options::default()).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The visible drawing fitted and centred in a `size` square, with a small margin.
fn render(tree: &usvg::Tree, size: u32) -> tiny_skia::Pixmap {
    let bbox = tree.root().abs_bounding_box();
    let margin = (size as f32 * 0.03).max(0.5);
    let room = size as f32 - 2.0 * margin;
    let scale = room / bbox.width().max(bbox.height());
    let dx = margin + (room - bbox.width() * scale) / 2.0 - bbox.x() * scale;
    let dy = margin + (room - bbox.height() * scale) / 2.0 - bbox.y() * scale;
    let mut pix = tiny_skia::Pixmap::new(size, size).expect("pixmap");
    resvg::render(tree, tiny_skia::Transform::from_row(scale, 0.0, 0.0, scale, dx, dy), &mut pix.as_mut());
    pix
}

/// tiny-skia keeps premultiplied alpha; ICO wants plain RGBA.
fn unpremultiply(data: &[u8]) -> Vec<u8> {
    data.chunks_exact(4)
        .flat_map(|p| {
            let a = p[3] as u32;
            if a == 0 {
                [0, 0, 0, 0]
            } else {
                let f = |c: u8| ((c as u32 * 255 + a / 2) / a).min(255) as u8;
                [f(p[0]), f(p[1]), f(p[2]), p[3]]
            }
        })
        .collect()
}
