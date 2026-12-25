//! The colours a map item's cells can have.
//! https://minecraft.wiki/w/Map_item_format#Color_table

use std::array;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// What blocks look like on a map, by the game's numbers. The first of them
/// is nothing at all.
const BASES: [[u8; 3]; 62] = [
    [0, 0, 0],
    [127, 178, 56],
    [247, 233, 163],
    [199, 199, 199],
    [255, 0, 0],
    [160, 160, 255],
    [167, 167, 167],
    [0, 124, 0],
    [255, 255, 255],
    [164, 168, 184],
    [151, 109, 77],
    [112, 112, 112],
    [64, 64, 255],
    [143, 119, 72],
    [255, 252, 245],
    [216, 127, 51],
    [178, 76, 216],
    [102, 153, 216],
    [229, 229, 51],
    [127, 204, 25],
    [242, 127, 165],
    [76, 76, 76],
    [153, 153, 153],
    [76, 127, 153],
    [127, 63, 178],
    [51, 76, 178],
    [102, 76, 51],
    [102, 127, 51],
    [153, 51, 51],
    [25, 25, 25],
    [250, 238, 77],
    [92, 219, 213],
    [74, 128, 255],
    [0, 217, 58],
    [129, 86, 49],
    [112, 2, 0],
    [209, 177, 161],
    [159, 82, 36],
    [149, 87, 108],
    [112, 108, 138],
    [186, 133, 36],
    [103, 117, 53],
    [160, 77, 78],
    [57, 41, 35],
    [135, 107, 98],
    [87, 92, 92],
    [122, 73, 88],
    [76, 62, 92],
    [76, 50, 35],
    [76, 82, 42],
    [142, 60, 46],
    [37, 22, 16],
    [189, 48, 49],
    [148, 63, 97],
    [92, 25, 29],
    [22, 126, 134],
    [58, 142, 140],
    [86, 44, 62],
    [20, 180, 133],
    [100, 100, 100],
    [216, 175, 147],
    [127, 167, 150],
];

/// Whose shades are for the depth of it.
pub(super) const WATER: u8 = 12;

/// How bright each base colour's four shades are, of 255.
const SHADES: [u16; 4] = [180, 220, 255, 135];
/// The shade of a block as high as the one north of it. A lower one is
/// darker, and a higher one brighter.
pub(super) const LEVEL: u8 = 1;
pub(super) const DARKEST: u8 = 3;

/// Cells with a number from here on show nothing.
pub(in crate::world) const COLORS: usize = 4 * BASES.len();

static TABLE: [[u8; 4]; 256] = {
    let mut table = [[0; 4]; 256];
    let mut index = SHADES.len();
    while index < COLORS {
        let [red, green, blue] = BASES[index / 4];
        let shade = SHADES[index % 4];
        table[index] = [
            shaded(red, shade),
            shaded(green, shade),
            shaded(blue, shade),
            255,
        ];
        index += 1;
    }
    table
};

const fn shaded(part: u8, shade: u16) -> u8 {
    (part as u16 * shade / 255) as u8
}

/// The red, green, blue and alpha of a cell: opaque, or nothing at all for 0
/// to 3 and the numbers the game has no colour for.
pub fn map_color(index: u8) -> [u8; 4] {
    TABLE[usize::from(index)]
}

/// The opaque colour a cell can have that looks most like `rgb`.
pub fn nearest_map_color(rgb: [u8; 3]) -> u8 {
    const BITS: u32 = 12;
    /// Answers given before, each beside its question: a picture asks for the
    /// same few colours again and again. No answer is 0.
    static KNOWN: [AtomicU32; 1 << BITS] = [const { AtomicU32::new(0) }; 1 << BITS];
    let [red, green, blue] = rgb;
    let asked = u32::from_be_bytes([0, red, green, blue]);
    let place = asked.wrapping_mul(0x9E37_79B1) >> (u32::BITS - BITS);
    let known = &KNOWN[place as usize];
    let [question @ .., answer] = known.load(Relaxed).to_be_bytes();
    if question == rgb && answer != 0 {
        return answer;
    }
    let answer = nearest(rgb, COLORS);
    known.store(u32::from_be_bytes([red, green, blue, answer]), Relaxed);
    answer
}

/// The nearest among the colours below `end`.
fn nearest(rgb: [u8; 3], end: usize) -> u8 {
    /// The table's colours, each part by itself: compared several at a time.
    static LAB: LazyLock<[[f32; COLORS]; 3]> = LazyLock::new(|| {
        let mut lab = [[0.0; COLORS]; 3];
        for index in 0..COLORS {
            let [red, green, blue, _] = TABLE[index];
            for (part, own) in lab.iter_mut().zip(oklab([red, green, blue])) {
                part[index] = own;
            }
        }
        lab
    });
    let [light, green_red, blue_yellow] = &*LAB;
    let [l, a, b] = oklab(rgb);
    let mut far = [0; COLORS];
    let table = light.iter().zip(green_red).zip(blue_yellow);
    for (far, ((light, green_red), blue_yellow)) in far.iter_mut().zip(table) {
        let (l, a, b) = (light - l, green_red - a, blue_yellow - b);
        // Numbers that aren't negative have bits in the same order.
        *far = (l * l + a * a + b * b).to_bits();
    }
    let first = SHADES.len();
    let far = &far[first..end];
    let least = far.iter().fold(u32::MAX, |least, far| least.min(*far));
    let place = far.iter().position(|far| *far == least);
    (first + place.unwrap_or(0)) as u8
}

/// A colour where distances are as far as they look.
/// https://bottosson.github.io/posts/oklab/
fn oklab(rgb: [u8; 3]) -> [f32; 3] {
    static LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
        array::from_fn(|part| {
            let part = part as f32 / 255.0;
            match part <= 0.04045 {
                true => part / 12.92,
                false => ((part + 0.055) / 1.055).powf(2.4),
            }
        })
    });
    let [r, g, b] = rgb.map(|part| LINEAR[usize::from(part)]);
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// The number to write for each colour into a map that a game of `version`
/// saved: older ones know fewer, and crash at one they don't.
pub(super) fn known_to(version: i32) -> [u8; 256] {
    // Java 1.12, 1.16 and 1.17 added some.
    let bases = match version {
        ..1139 => 36,
        1139..2566 => 52,
        2566..2724 => 59,
        2724.. => BASES.len(),
    };
    array::from_fn(|index| match TABLE[index] {
        [.., 0] => (index % SHADES.len()) as u8,
        [red, green, blue, _] if index >= 4 * bases => nearest([red, green, blue], 4 * bases),
        _ => index as u8,
    })
}
