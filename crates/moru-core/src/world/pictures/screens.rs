//! What commands show in frames: walls of map items they put up, and change
//! to the next picture by the tags of the frames.

use std::collections::{BTreeSet, HashMap};

use super::frames::{Block, Facing, Frame, Framed, Framing, Framings, Hung};

/// Every screen the commands of a map show. `hung` are the frames that are
/// there without them.
pub(super) fn of<'f>(
    framings: &'f [Framings],
    hung: impl Iterator<Item = &'f Framed>,
) -> Vec<Vec<Hung>> {
    let up = framings.iter().flat_map(|framings| &framings.all);
    let up = up.filter_map(|framing| match framing {
        Framing::Up(framed) => Some(framed),
        Framing::Into(..) => None,
    });
    let tagged = Tagged::new(hung.chain(up));
    let screens = framings
        .iter()
        .flat_map(|framings| shown(framings, &tagged));
    screens.collect()
}

/// Frames by their tags, each with all it has.
struct Tagged<'f>(HashMap<&'f str, BTreeSet<(Frame, &'f [String])>>);

impl<'f> Tagged<'f> {
    fn new(frames: impl Iterator<Item = &'f Framed>) -> Self {
        let mut tagged: HashMap<&str, BTreeSet<_>> = HashMap::new();
        for Framed { frame, tags, .. } in frames {
            for tag in tags {
                let same = tagged.entry(tag).or_default();
                same.insert((*frame, tags.as_slice()));
            }
        }
        Tagged(tagged)
    }

    /// The frame with all of `tags`, if there is just one.
    fn find(&self, tags: &[String]) -> Option<Frame> {
        let by_tag = tags.iter().map(|tag| self.0.get(tag.as_str()));
        let by_tag: Vec<_> = by_tag.collect::<Option<_>>()?;
        // All frames of a screen can share one of them.
        let rarest = by_tag.into_iter().min_by_key(|frames| frames.len())?;
        let mut found = rarest
            .iter()
            .filter(|(_, own)| tags.iter().all(|tag| own.contains(tag)));
        let (frame, _) = found.next()?;
        found.all(|(other, _)| other == frame).then_some(*frame)
    }
}

/// What the commands of one document show, screen after screen: the first map
/// item each frame gets, the second, and so on. When nobody can tell which of
/// them come first, a frame that gets several is on none.
fn shown(framings: &Framings, tagged: &Tagged<'_>) -> Vec<Vec<Hung>> {
    let mut screens: Vec<Vec<Hung>> = Vec::new();
    let mut given: HashMap<(Facing, Block), usize> = HashMap::new();
    for framing in &framings.all {
        let hung = match framing {
            Framing::Up(framed) => framed.hung(),
            Framing::Into(tags, map) => tagged.find(tags).map(|frame| Hung { map: *map, frame }),
        };
        let Some(hung) = hung else { continue };
        let place = (hung.frame.facing, hung.frame.block);
        let times = given.entry(place).or_default();
        match screens.get_mut(*times) {
            Some(screen) => screen.push(hung),
            None => screens.push(vec![hung]),
        }
        *times += 1;
    }
    if !framings.in_order {
        screens.truncate(1);
        for screen in &mut screens {
            screen.retain(|Hung { frame, .. }| given[&(frame.facing, frame.block)] == 1);
        }
    }
    screens
}
