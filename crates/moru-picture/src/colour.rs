//! Colours, and how far apart they look.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

/// `#rrggbb`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Colour(pub [u8; 3]);

impl Serialize for Colour {
    fn serialize<S: Serializer>(&self, out: S) -> Result<S::Ok, S::Error> {
        let [r, g, b] = self.0;
        out.collect_str(&format_args!("#{r:02x}{g:02x}{b:02x}"))
    }
}

impl<'de> Deserialize<'de> for Colour {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        let text = String::deserialize(input)?;
        let hex = text.strip_prefix('#').unwrap_or(&text);
        let value = u32::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 6);
        let [_, r, g, b] = value
            .ok_or_else(|| D::Error::custom("a colour is #rrggbb"))?
            .to_be_bytes();
        Ok(Colour([r, g, b]))
    }
}

static LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
    std::array::from_fn(|value| {
        let c = value as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    })
});

/// A colour in Oklab, where equal distances look alike: black and white are
/// 1 apart, and 0.02 is just seen.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Lab([f32; 3]);

impl Lab {
    pub fn of([r, g, b]: [u8; 3]) -> Self {
        let [r, g, b] = [r, g, b].map(|c| LINEAR[c as usize]);
        let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
        let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
        let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
        Lab([
            0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
            1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
            0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
        ])
    }

    /// The colour without how light it is; grey has none.
    pub fn hue(self) -> [f32; 2] {
        let [_, a, b] = self.0;
        [a, b]
    }

    pub fn distance(self, other: Lab) -> f32 {
        self.squares(other).sqrt()
    }

    /// The distance times itself.
    pub fn squares(self, other: Lab) -> f32 {
        let squares = self.0.iter().zip(other.0).map(|(a, b)| (a - b) * (a - b));
        squares.sum()
    }

    /// What it has in common with the colours that look the same.
    pub fn cell(self) -> [i16; 3] {
        self.0.map(|c| (c * 50.0).floor() as i16)
    }

    /// Whether it is another colour in more or in less light. Nearly grey ones
    /// have none of their own to tell by.
    pub fn is_shade_of(self, other: Lab) -> bool {
        let ([a, b], [c, d]) = (self.hue(), other.hue());
        let (one, two) = (a.hypot(b), c.hypot(d));
        one.min(two) > 0.05 && (a * c + b * d) > one * two * 0.98
    }

    /// Whether it is one of `colours`, or part one and part another, as a
    /// pixel is where one of them ends on the other.
    pub fn is_mixed(self, colours: &[Lab]) -> bool {
        let pairs = (0..colours.len()).flat_map(|at| (0..=at).map(move |other| (at, other)));
        pairs
            .map(|(one, other)| (colours[one].0, colours[other].0))
            .any(|(one, other)| {
                let way: [f32; 3] = std::array::from_fn(|i| other[i] - one[i]);
                let along: f32 = (0..3).map(|i| (self.0[i] - one[i]) * way[i]).sum();
                let length: f32 = way.iter().map(|step| step * step).sum();
                let share = (along / length.max(f32::MIN_POSITIVE)).clamp(0.0, 1.0);
                let nearest = Lab(std::array::from_fn(|i| one[i] + way[i] * share));
                self.distance(nearest) < 0.06
            })
    }
}

/// About which colours a part of a picture has.
#[derive(Clone)]
pub(crate) struct Shades(HashSet<[i8; 3]>);

impl Shades {
    fn cell(colour: Lab) -> [i8; 3] {
        colour.0.map(|c| (c * 20.0).floor() as i8)
    }

    /// Only those that a good part of them is like.
    pub fn usual(colours: impl Iterator<Item = Lab>) -> Self {
        Self::around(Self::cells(colours, 50).into_iter().collect())
    }

    /// The one most of them are like, in all its shades.
    pub fn one(colours: impl Iterator<Item = Lab>) -> Self {
        let mut cells = Self::cells(colours, 20);
        let mut one: Vec<[i8; 3]> = cells.pop().into_iter().collect();
        let mut at = 0;
        while let Some(shade) = one.get(at).copied() {
            let near = |cell: &mut [i8; 3]| cell.iter().zip(shade).all(|(a, b)| a.abs_diff(b) <= 2);
            one.extend(cells.extract_if(.., near));
            at += 1;
        }
        Self::around(one.into_iter().collect())
    }

    /// Where on a scale of colours one of `few` lies, the most usual last.
    fn cells(colours: impl Iterator<Item = Lab>, few: usize) -> Vec<[i8; 3]> {
        let (mut counts, mut all) = (HashMap::<[i8; 3], usize>::new(), 0);
        for colour in colours {
            *counts.entry(Self::cell(colour)).or_default() += 1;
            all += 1;
        }
        let mut usual: Vec<([i8; 3], usize)> = counts.into_iter().collect();
        usual.retain(|(_, count)| count * few >= all);
        usual.sort_by_key(|(cell, count)| (*count, *cell));
        usual.into_iter().map(|(cell, _)| cell).collect()
    }

    pub fn of(colours: impl Iterator<Item = Lab>) -> Self {
        Self::around(colours.map(Self::cell).collect())
    }

    fn around(cells: HashSet<[i8; 3]>) -> Self {
        let around = |[l, a, b]: [i8; 3]| {
            let steps = (0..27).map(|at| [at / 9 - 1, at / 3 % 3 - 1, at % 3 - 1]);
            steps.map(move |step| [l + step[0], a + step[1], b + step[2]])
        };
        Shades(cells.into_iter().flat_map(around).collect())
    }

    /// Whether there is one like `colour`.
    pub fn have(&self, colour: Lab) -> bool {
        self.0.contains(&Self::cell(colour))
    }
}

/// The colour most of `colours` are close to, and the share of them that are.
pub(crate) fn main_colour(
    colours: impl Iterator<Item = [u8; 3]> + Clone,
) -> Option<([u8; 3], f32)> {
    let bin = |colour: [u8; 3]| {
        let steps = colour.map(|c| usize::from(c >> 4));
        steps.into_iter().fold(0, |bin, step| bin * 16 + step)
    };
    let mut counts = [0_usize; 1 << 12];
    colours.clone().for_each(|colour| counts[bin(colour)] += 1);
    let counts = counts.iter().enumerate();
    let (most, _) = counts.max_by_key(|(bin, count)| (**count, *bin))?;
    let middle = median(colours.clone().filter(|c| bin(*c) == most).collect())?;
    let lab = Lab::of(middle);
    let (mut close, mut all) = (Vec::new(), 0);
    for colour in colours {
        all += 1;
        if Lab::of(colour).distance(lab) < 0.05 {
            close.push(colour);
        }
    }
    let share = close.len() as f32 / all as f32;
    // A flat ground is one colour, not the middle of its shades.
    let mut exact = HashMap::<[u8; 3], usize>::new();
    close
        .iter()
        .for_each(|colour| *exact.entry(*colour).or_default() += 1);
    let most = exact
        .iter()
        .max_by_key(|(colour, count)| (**count, **colour));
    match most {
        Some((colour, count)) if count * 3 >= close.len() => Some((*colour, share)),
        _ => Some((median(close)?, share)),
    }
}

/// Channel by channel, which one odd pixel can't move.
pub(crate) fn median(mut colours: Vec<[u8; 3]>) -> Option<[u8; 3]> {
    let middle = colours.len().checked_sub(1)? / 2;
    Some(std::array::from_fn(|channel| {
        colours.select_nth_unstable_by_key(middle, |colour| colour[channel]);
        colours[middle][channel]
    }))
}
