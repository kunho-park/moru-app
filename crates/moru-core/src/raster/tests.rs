use std::fs;
use std::io::Write;
use std::path::Path;

use super::*;

const SIZE: (u32, u32) = (40, 32);
const BOX: Rect = Rect {
    x: 7,
    y: 5,
    width: 11,
    height: 4,
};

fn in_box(rect: Rect, x: u32, y: u32) -> bool {
    x >= rect.x && x < rect.x + rect.width && y >= rect.y && y < rect.y + rect.height
}

fn artwork() -> Vec<u8> {
    let (width, height) = SIZE;
    (0..height)
        .flat_map(|y| {
            (0..width).flat_map(move |x| {
                let alpha = if in_box(BOX, x, y) {
                    255
                } else {
                    ((x + 3 * y) % 255) as u8
                };
                [(x * 3 + 17) as u8, (y * 5 + 19) as u8, (x ^ y) as u8, alpha]
            })
        })
        .collect()
}

fn png(size: (u32, u32), color: ColorType, pixels: &[u8]) -> Vec<u8> {
    encode(Header::new(size, color), pixels).unwrap()
}

fn pixels(bytes: &[u8]) -> Vec<u8> {
    decode(bytes, inspect(bytes).unwrap()).unwrap()
}

#[test]
fn full_image_proposal_cannot_write_outside_selected_rgba() {
    let original = artwork();
    let original_png = png(SIZE, ColorType::Rgba, &original);
    let proposal = png(
        SIZE,
        ColorType::Rgba,
        &[81, 177, 224, 255].repeat((SIZE.0 * SIZE.1) as usize),
    );
    let result = composite(&original_png, &proposal, &[BOX]).unwrap();
    assert_eq!(dimensions(&result).unwrap(), SIZE);
    for (i, (before, after)) in original
        .as_chunks::<4>()
        .0
        .iter()
        .zip(pixels(&result).as_chunks::<4>().0)
        .enumerate()
    {
        if in_box(BOX, i as u32 % SIZE.0, i as u32 / SIZE.0) {
            assert_eq!(*after, [81, 177, 224, 255]);
        } else {
            assert_eq!(after, before);
        }
    }
    assert_eq!(&original[..4], [17, 19, 0, 0]); // hidden RGB is not discarded
}

#[test]
fn edit_requires_opaque_approved_pixels_and_a_visible_change() {
    let bytes = artwork();
    let original = png(SIZE, ColorType::Rgba, &bytes);
    let mut no_visible_change = bytes.clone();
    no_visible_change[..4].copy_from_slice(&[255; 4]);
    let outside_edit = png(SIZE, ColorType::Rgba, &no_visible_change);
    assert!(composite(&original, &outside_edit, &[BOX]).is_err());
    let translucent = Rect { x: 0, y: 0, ..BOX };
    assert!(composite(&original, &outside_edit, &[translucent]).is_err());
    assert!(edit_canvas(&original, &[translucent]).is_err());

    let mut transparent = bytes;
    transparent[(BOX.x + BOX.y * SIZE.0) as usize * 4 + 3] = 0;
    let transparent = png(SIZE, ColorType::Rgba, &transparent);
    assert!(composite(&original, &transparent, &[BOX]).is_err());
}

#[test]
fn canvas_uses_original_pixel_coordinates_and_never_exports_padding() {
    let original = artwork();
    let original_png = png(SIZE, ColorType::Rgba, &original);
    let (canvas, mask) = edit_canvas(&original_png, &[BOX]).unwrap();
    assert_eq!(dimensions(&canvas).unwrap(), (1024, 1024));
    assert_eq!(dimensions(&mask).unwrap(), (1024, 1024));
    let canvas = pixels(&canvas);
    let mask = pixels(&mask);
    for y in 0..1024 {
        for x in 0..1024 {
            let i = ((y * 1024 + x) * 4) as usize;
            let expected = if x < SIZE.0 && y < SIZE.1 {
                let at = ((y * SIZE.0 + x) * 4) as usize;
                &original[at..at + 4]
            } else {
                &[0; 4]
            };
            assert_eq!(&canvas[i..i + 4], expected);
            assert_eq!(mask[i + 3], if in_box(BOX, x, y) { 0 } else { 255 });
        }
    }

    let mut proposal = vec![247; 1024 * 1024 * 3];
    let aligned = ((BOX.y * 1024 + BOX.x) * 3) as usize;
    proposal[aligned..aligned + 3].copy_from_slice(&[55, 66, 77]);
    let proposal = png((1024, 1024), ColorType::Rgb, &proposal);
    let composed = composite_canvas(&original_png, &proposal, &[BOX]).unwrap();
    let mut expected = original;
    for y in BOX.y..BOX.y + BOX.height {
        for x in BOX.x..BOX.x + BOX.width {
            let at = ((y * SIZE.0 + x) * 4) as usize;
            expected[at..at + 3].copy_from_slice(if x == BOX.x && y == BOX.y {
                &[55, 66, 77]
            } else {
                &[247; 3]
            });
        }
    }
    assert_eq!(dimensions(&composed).unwrap(), SIZE);
    assert_eq!(pixels(&composed), expected);
    assert!(composite_canvas(&original_png, &original_png, &[BOX]).is_err());
    assert!(composite(&original_png, &proposal, &[BOX]).is_err());

    let larger = png((1025, 32), ColorType::Rgb, &vec![0; 1025 * 32 * 3]);
    assert_eq!(dimensions(&larger).unwrap(), (1025, 32));
    assert!(edit_canvas(&larger, &[BOX]).is_err());
}

#[test]
fn rejected_regions_and_touching_edges() {
    assert!(validate(40, 32, &[]).is_err());
    assert!(validate(40, 32, &[BOX; MAX_RECTS + 1]).is_err());
    assert!(validate(40, 32, &[Rect { width: 0, ..BOX }]).is_err());
    assert!(validate(40, 32, &[Rect { x: u32::MAX, ..BOX }]).is_err());
    assert!(
        validate(
            40,
            32,
            &[Rect {
                width: u32::MAX,
                ..BOX
            }]
        )
        .is_err()
    );
    assert!(
        validate(
            40,
            32,
            &[Rect {
                x: 0,
                y: 0,
                width: 40,
                height: 17
            }]
        )
        .is_err()
    );
    assert!(
        validate(
            40,
            32,
            &[
                BOX,
                Rect {
                    x: BOX.x + BOX.width - 1,
                    ..BOX
                }
            ]
        )
        .is_err()
    );
    assert!(
        validate(
            40,
            32,
            &[
                BOX,
                Rect {
                    x: BOX.x + BOX.width,
                    ..BOX
                }
            ]
        )
        .is_ok()
    );
}

fn with_chunks(pixels: &[u8], chunks: &[(chunk::ChunkType, &[u8])]) -> Vec<u8> {
    let mut output = Vec::new();
    let mut encoder = Encoder::new(&mut output, SIZE.0, SIZE.1);
    encoder.set_color(ColorType::Rgba);
    let mut writer = encoder.write_header().unwrap();
    for &(kind, bytes) in chunks {
        writer.write_chunk(kind, bytes).unwrap();
    }
    writer.write_image_data(pixels).unwrap();
    writer.finish().unwrap();
    output
}

fn animated() -> Vec<u8> {
    let mut output = Vec::new();
    let mut encoder = Encoder::new(&mut output, SIZE.0, SIZE.1);
    encoder.set_color(ColorType::Rgba);
    encoder.set_animated(1, 0).unwrap();
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&artwork()).unwrap();
    writer.finish().unwrap();
    output
}

#[test]
fn static_only_and_no_implicit_color_changes() {
    let plain = png(SIZE, ColorType::Rgba, &artwork());
    let apng = animated();
    assert!(dimensions(&apng).is_err());
    assert!(composite(&plain, &apng, &[BOX]).is_err());

    let unknown_gamma = with_chunks(&artwork(), &[(chunk::gAMA, &100_000_u32.to_be_bytes())]);
    assert!(dimensions(&unknown_gamma).is_err());
    let profile = with_chunks(
        &[130_u8, 45, 233, 255].repeat((SIZE.0 * SIZE.1) as usize),
        &[(chunk::iCCP, b"EncoderProfile\0\0not-inflated")],
    );
    assert!(dimensions(&profile).is_err());
    let composed = composite(&plain, &profile, &[BOX]).unwrap();
    assert!(!composed.windows(4).any(|chunk| chunk == b"iCCP"));
    let at = ((BOX.y * SIZE.0 + BOX.x) * 4) as usize;
    assert_eq!(&pixels(&composed)[at..at + 4], &[130, 45, 233, 255]);

    let mut truncated = plain.clone();
    truncated.pop();
    assert!(dimensions(&truncated).is_err());
    let mut extended = plain;
    extended.extend_from_slice(b"unexpected tail");
    assert!(dimensions(&extended).is_err());
}

#[test]
fn preview_strips_private_text_and_keeps_srgb_samples_and_tags() {
    let original = with_chunks(
        &artwork(),
        &[
            (chunk::gAMA, &45_455_u32.to_be_bytes()),
            (chunk::sRGB, &[1]),
            (chunk::tEXt, b"Comment\0local fixture metadata"),
        ],
    );
    let preview = model_png(&original).unwrap();
    assert!(!preview.windows(4).any(|chunk| chunk == b"tEXt"));
    assert_eq!(pixels(&preview), artwork());
    assert_eq!(inspect(&preview).unwrap().srgb, Some(&[1][..]));
    assert_eq!(
        inspect(&preview).unwrap().gamma,
        Some(&45_455_u32.to_be_bytes()[..])
    );
}

fn write_file(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn write_zip(root: &Path, rel: &str, entries: &[(&str, &[u8])]) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for &(name, bytes) in entries {
        zip.start_file(name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
}

#[test]
fn discovery_is_pack_scoped_and_revalidates_source_and_sidecars() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let image = png(SIZE, ColorType::Rgba, &artwork());
    let assets = [
        "assets/moru/textures/guides/local.png",
        "kubejs/assets/moru/textures/gui/guide/workbench.png",
        "kubejs/resources/assets/moru/textures/tutorial/page.png",
        "resources/assets/moru/textures/book/intro.png",
        "resources/moru/textures/manual/step.png",
        "resourcepacks/Example Pack/assets/moru/textures/menu/title.png",
    ];
    for path in assets {
        write_file(root, path, &image);
    }
    write_zip(
        root,
        "mods/guide.jar",
        &[
            ("assets/moru/textures/gui/jar_menu.png", &image),
            ("assets/moru/textures/gui/jar_animation.png", &image),
            ("assets/moru/textures/gui/jar_animation.png.mcmeta", b"{}"),
            ("assets/moru/textures/gui/hidden_labels.png", &image),
            ("../assets/moru/textures/gui/wrong.png", &image),
        ],
    );
    write_zip(root, "resourcepacks/labels.zip", &[
        ("assets/moru/textures/guides/zip_page.png", &image),
        ("assets/moru/textures/guides/clipped_note.png", &image),
        ("assets/moru/atlases/gui.json", br#"{"sources":[{"type":"minecraft:unstitch","resource":"moru:guides/clipped_note"},{"type":"directory","source":"gui/custom"}]}"#),
    ]);
    write_file(root, "kubejs/assets/moru/font/guide.json", br#"{"providers":[{"type":"bitmap","file":"moru:gui/hidden_labels.png","chars":["\ud800"]}]}"#);
    write_file(root, "assets/moru/textures/gui/animated.png", &image);
    write_file(root, "assets/moru/textures/gui/animated.png.mcmeta", b"{}");
    write_file(
        root,
        "assets/moru/textures/gui/custom/custom_label.png",
        &image,
    );
    write_file(root, "assets/moru/textures/gui/apng.png", &animated());
    write_file(
        root,
        "assets/moru/textures/gui/tiny.png",
        &png((8, 8), ColorType::Rgb, &[0; 8 * 8 * 3]),
    );
    let too_big = root.join("assets/moru/textures/gui/oversized.png");
    fs::File::create(too_big)
        .unwrap()
        .set_len(MAX_PNG_BYTES as u64 + 1)
        .unwrap();
    for rel in [
        "screenshots/assets/moru/textures/gui/personal.png",
        "resourcepacks/screenshots/assets/moru/textures/gui/personal.png",
        "saves/world/assets/moru/textures/gui/personal.png",
        "assets/moru/textures/gui/sprites/label.png",
        "assets/moru/textures/gui/font/label.png",
        "assets/moru/textures/gui/custom_atlas.png",
        "assets/moru/textures/items/guide.png",
        "assets/moru/textures/block/guide.png",
        "assets/moru/textures/mob_effect/guide.png",
    ] {
        write_file(root, rel, &image);
    }

    let found = discover(root).unwrap();
    let mut expected = assets.to_vec();
    expected.extend([
        "mods/guide.jar!/assets/moru/textures/gui/jar_menu.png",
        "resourcepacks/labels.zip!/assets/moru/textures/guides/zip_page.png",
    ]);
    expected.sort_unstable();
    assert_eq!(
        found.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(),
        expected
    );
    for candidate in &found {
        assert!(candidate.asset.starts_with("assets/moru/textures/"));
        assert_eq!(load(root, candidate).unwrap(), image);
    }

    let legitimate = &found[0];
    assert!(
        load(
            root,
            &Candidate {
                path: format!("../{}", legitimate.path),
                ..legitimate.clone()
            }
        )
        .is_err()
    );
    assert!(
        load(
            root,
            &Candidate {
                asset: "assets/moru/textures/../gui/guide.png".into(),
                ..legitimate.clone()
            }
        )
        .is_err()
    );
    write_file(root, &format!("{}.mcmeta", legitimate.path), b"{}");
    assert!(load(root, legitimate).is_err());
}

#[cfg(unix)]
#[test]
fn neither_candidates_nor_selected_ids_follow_symlinks() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let asset = "assets/moru/textures/guide/reference.png";
    let real = root.path().join(asset);
    let image = png(SIZE, ColorType::Rgba, &artwork());
    write_file(root.path(), asset, &image);
    write_file(outside.path(), asset, &image);
    let candidate = discover(root.path()).unwrap().pop().unwrap();

    fs::remove_file(&real).unwrap();
    symlink(outside.path().join(asset), &real).unwrap();
    assert!(load(root.path(), &candidate).is_err());
    assert!(discover(root.path()).unwrap().is_empty());
    fs::remove_file(real).unwrap();
    fs::remove_dir(root.path().join("assets/moru/textures/guide")).unwrap();
    symlink(
        outside.path().join("assets/moru/textures/guide"),
        root.path().join("assets/moru/textures/guide"),
    )
    .unwrap();
    assert!(load(root.path(), &candidate).is_err());
    assert!(discover(root.path()).unwrap().is_empty());
}
