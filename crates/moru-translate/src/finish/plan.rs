//! Which rows go to a reviewer together. Whole scenes share a call as long
//! as they fit, in reading order; one too long for a call is read in parts,
//! each with the lines before it. The plan follows from the rows alone, so a
//! run that goes on where another stopped makes the same calls again and
//! leaves out the ones that were answered.

/// Rows one call shows at most, and their texts in bytes. Longer calls cost
/// little less and are read less closely.
const CALL_ROWS: usize = 60;
const CALL_BYTES: usize = 14 * 1024;
/// Lines shown before a part of a long scene, and on both sides of a row
/// that is read without the rest of its scene.
const AROUND: usize = 3;

/// One row of a scene as the plan sees it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Line {
    /// Source and translation.
    pub bytes: usize,
    pub read: Reading,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reading {
    /// A reviewer answers for it, and its scene is read with it.
    Scene,
    /// A reviewer answers for it; of its scene only the lines around it show.
    Alone,
    /// It only shows with others.
    Shown,
}

/// Rows of one scene in one call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Part {
    pub scene: usize,
    /// Indexes into the scene's rows, and whether a reviewer answers for it.
    pub rows: Vec<(usize, bool)>,
}

/// The calls that read `scenes`, each the scenes' parts it shows.
pub(crate) fn calls(scenes: impl IntoIterator<Item = Vec<Line>>) -> Vec<Vec<Part>> {
    let mut calls: Vec<Vec<Part>> = Vec::new();
    let (mut rows, mut bytes) = (0, 0);
    for (scene, lines) in scenes.into_iter().enumerate() {
        for (part, size) in parts(scene, &lines) {
            let fits = rows + part.rows.len() <= CALL_ROWS && bytes + size <= CALL_BYTES;
            match calls.last_mut() {
                Some(call) if fits => {
                    rows += part.rows.len();
                    bytes += size;
                    call.push(part);
                }
                _ => {
                    rows = part.rows.len();
                    bytes = size;
                    calls.push(vec![part]);
                }
            }
        }
    }
    calls
}

fn parts(scene: usize, lines: &[Line]) -> Vec<(Part, usize)> {
    let whole = lines.iter().any(|line| line.read == Reading::Scene);
    let asked = |line: &Line| line.read != Reading::Shown;
    let shown = |index: usize| {
        whole
            || lines[index.saturating_sub(AROUND)..(index + AROUND + 1).min(lines.len())]
                .iter()
                .any(asked)
    };
    let mut parts: Vec<(Part, usize)> = Vec::new();
    let (mut rows, mut bytes): (Vec<(usize, bool)>, usize) = (Vec::new(), 0);
    let mut open = false;
    let mut close = |rows: &mut Vec<(usize, bool)>, bytes: &mut usize, open: &mut bool| {
        if std::mem::take(open) {
            let rows = std::mem::take(rows);
            parts.push((Part { scene, rows }, std::mem::take(bytes)));
        } else {
            rows.clear();
            *bytes = 0;
        }
    };
    for (index, line) in lines.iter().enumerate().filter(|(index, _)| shown(*index)) {
        let gap = rows.last().is_some_and(|(last, _)| last + 1 < index);
        let full = rows.len() == CALL_ROWS || bytes + line.bytes > CALL_BYTES;
        if gap && !whole {
            // Somewhere else in the scene: its own part.
            close(&mut rows, &mut bytes, &mut open);
        } else if full {
            let before: Vec<usize> = rows.iter().rev().take(AROUND).map(|row| row.0).collect();
            close(&mut rows, &mut bytes, &mut open);
            // As much of the lines before as leaves most of the call.
            for &index in before.iter() {
                if bytes + lines[index].bytes > CALL_BYTES / 4 {
                    break;
                }
                bytes += lines[index].bytes;
                rows.insert(0, (index, false));
            }
        }
        rows.push((index, asked(line)));
        bytes += line.bytes;
        open |= asked(line);
    }
    close(&mut rows, &mut bytes, &mut open);
    parts
}

/// What to ask after an unusable answer: the call as two, or a row on its
/// own that was asked with others around it. Nothing when that is what failed.
pub(crate) fn smaller(mut call: Vec<Part>) -> Vec<Vec<Part>> {
    if call.len() > 1 {
        let second = call.split_off(call.len() / 2);
        return vec![call, second];
    }
    let Some(Part { scene, rows }) = call.pop() else {
        return Vec::new();
    };
    let part = |rows| vec![Part { scene, rows }];
    let asked: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, (_, asked))| *asked)
        .map(|(at, _)| at)
        .collect();
    let [_, _, ..] = asked[..] else {
        let alone = asked.first().filter(|_| rows.len() > 1);
        return alone.map(|at| part(vec![rows[*at]])).into_iter().collect();
    };
    let at = asked[asked.len() / 2];
    let around = rows[at.saturating_sub(AROUND)..at]
        .iter()
        .map(|(row, _)| (*row, false));
    let second = around.chain(rows[at..].iter().copied()).collect();
    vec![part(rows[..at].to_vec()), part(second)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(bytes: usize, read: Reading) -> Line {
        Line { bytes, read }
    }

    fn asked(calls: &[Vec<Part>]) -> Vec<(usize, usize)> {
        calls
            .iter()
            .flatten()
            .flat_map(|part| {
                part.rows
                    .iter()
                    .filter(|(_, asked)| *asked)
                    .map(|(row, _)| (part.scene, *row))
            })
            .collect()
    }

    #[test]
    fn every_row_is_read_once_and_a_scene_is_only_split_when_it_has_to_be() {
        let short = vec![line(100, Reading::Scene); 25];
        let long = vec![line(1000, Reading::Scene); 40];
        let scenes = [short.clone(), short.clone(), short, long];
        let calls = calls(scenes.clone());
        let every: Vec<_> = scenes
            .iter()
            .enumerate()
            .flat_map(|(scene, lines)| (0..lines.len()).map(move |row| (scene, row)))
            .collect();
        assert_eq!(asked(&calls), every);
        // Two short scenes share a call, the third does not fit any more.
        assert_eq!(calls[0].len(), 2);
        assert!(calls[1].iter().any(|part| part.scene == 2));
        for call in &calls {
            assert!(call.iter().map(|part| part.rows.len()).sum::<usize>() <= CALL_ROWS);
        }
        // Each later part of the long one starts with the lines before it.
        let parts: Vec<&Part> = calls
            .iter()
            .flatten()
            .filter(|part| part.scene == 3)
            .collect();
        assert!(parts.len() > 2);
        for pair in parts.windows(2) {
            let last = pair[0].rows.last().unwrap().0;
            assert_eq!(pair[1].rows[0], (last + 1 - AROUND, false));
        }
    }

    #[test]
    fn a_flagged_row_is_read_with_the_lines_around_it() {
        let mut lines = vec![line(10, Reading::Shown); 30];
        lines[1].read = Reading::Alone;
        lines[20].read = Reading::Alone;
        let calls = calls([vec![line(10, Reading::Shown); 5], lines]);
        assert_eq!(calls.len(), 1);
        let rows: Vec<Vec<usize>> = calls[0]
            .iter()
            .map(|part| part.rows.iter().map(|row| row.0).collect())
            .collect();
        assert_eq!(rows, [vec![0, 1, 2, 3, 4], (17..=23).collect()]);
        assert_eq!(asked(&calls), [(1, 1), (1, 20)]);
    }

    #[test]
    fn a_call_is_halved_down_to_its_rows() {
        let mut open = calls([
            vec![line(10, Reading::Scene); 9],
            vec![line(9, Reading::Scene)],
        ]);
        let mut read = Vec::new();
        while let Some(call) = open.pop() {
            let mut calls = smaller(call.clone());
            // A row is asked about without the others around it last.
            if calls.is_empty() {
                assert_eq!(call[0].rows.len(), 1);
                read.extend(asked(&[call]));
            }
            calls.reverse();
            open.extend(calls);
        }
        let every: Vec<_> = (0..9).map(|row| (0, row)).chain([(1, 0)]).collect();
        assert_eq!(read, every);
    }

    #[test]
    fn a_row_too_long_for_any_call_gets_its_own() {
        let mut lines = vec![line(50, Reading::Scene); 3];
        lines[1].bytes = 4 * CALL_BYTES;
        let calls = calls([lines]);
        assert_eq!(asked(&calls), [(0, 0), (0, 1), (0, 2)]);
        assert!(
            calls
                .iter()
                .any(|call| { asked(std::slice::from_ref(call)) == [(0, 1)] && call.len() == 1 })
        );
    }
}
