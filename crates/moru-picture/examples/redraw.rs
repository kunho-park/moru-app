//! Set a picture's lettering anew, to look at the result:
//! `redraw <picture.png> <reading.json> <texts.json> <fonts> <out.png> [colours]`.
//! `fonts` holds files named `<face>[-<pixel size>] <anything>.ttf`, and
//! `colours` a line per colour the picture may have.

use std::{env, fs, path::Path};

use moru_picture::{Canvas, Colour, Face, Fonts, Image, Reading, redraw};
use serde::Deserialize;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let [picture, reading, texts, fonts, out, colours @ ..] = args.as_slice() else {
        panic!("see the top of this example");
    };
    let image = read(Path::new(picture));
    let reading: Reading = serde_json::from_slice(&fs::read(reading).unwrap()).unwrap();
    let texts: Vec<Option<String>> = serde_json::from_slice(&fs::read(texts).unwrap()).unwrap();
    let texts: Vec<Option<&str>> = texts.iter().map(Option::as_deref).collect();
    let mut set = Fonts::new(false);
    let mut files: Vec<_> = fs::read_dir(fonts)
        .unwrap()
        .map(|file| file.unwrap())
        .collect();
    files.sort_by_key(|file| file.file_name());
    for file in files {
        let name = file.file_name().into_string().unwrap();
        let kind = name.split(' ').next().unwrap();
        let (face, pixel) = match kind.split_once('-') {
            Some((face, size)) => (face, Some(size.parse().unwrap())),
            None => (kind, None),
        };
        let face = Face::deserialize(serde_json::Value::from(face)).unwrap();
        set.add(fs::read(file.path()).unwrap(), face, pixel)
            .unwrap();
    }
    let colours: Vec<[u8; 3]> = colours
        .iter()
        .flat_map(|file| {
            fs::read_to_string(file)
                .unwrap()
                .lines()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .map(|line| {
            Colour::deserialize(serde_json::Value::from(line))
                .unwrap()
                .0
        })
        .collect();
    let nearest = |[r, g, b]: [u8; 3]| {
        let far = |c: &[u8; 3]| {
            let d = |a: u8, b: u8| (i32::from(a) - i32::from(b)).pow(2);
            2 * d(c[0], r) + 4 * d(c[1], g) + 3 * d(c[2], b)
        };
        *colours.iter().min_by_key(|colour| far(colour)).unwrap()
    };
    let canvas = Canvas {
        image: &image,
        plate: None,
        nearest: (!colours.is_empty()).then_some(&nearest),
        coarse: !colours.is_empty(),
    };
    let start = std::time::Instant::now();
    let (new, outcomes) = redraw(&canvas, &reading, &texts, &mut set);
    for (piece, outcome) in reading.pieces.iter().zip(outcomes) {
        println!("{outcome:?}  {:?}", piece.text);
    }
    println!("{:?}", start.elapsed());
    write(Path::new(out), &new);
}

fn read(path: &Path) -> Image {
    let mut decoder = png::Decoder::new(std::io::BufReader::new(fs::File::open(path).unwrap()));
    decoder.set_transformations(
        png::Transformations::normalize_to_color8() | png::Transformations::ALPHA,
    );
    let mut reader = decoder.read_info().unwrap();
    let mut bytes = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut bytes).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgba, "a colour picture");
    let pixels = bytes[..info.buffer_size()].as_chunks::<4>().0.to_vec();
    Image {
        width: info.width,
        height: info.height,
        pixels,
    }
}

fn write(path: &Path, image: &Image) {
    let mut encoder = png::Encoder::new(fs::File::create(path).unwrap(), image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    let mut writer = encoder.write_header().unwrap();
    writer
        .write_image_data(image.pixels.as_flattened())
        .unwrap();
}
