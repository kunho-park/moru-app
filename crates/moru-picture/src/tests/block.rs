//! What is read as one and what isn't, in pictures of real maps.

use crate::{Colour, Piece, Role, blocks};

fn piece(text: &str, bounds: [f32; 4], angle: f32) -> Piece {
    Piece {
        text: text.to_owned(),
        bounds,
        angle,
        align: Default::default(),
        role: Role::Words,
        face: Default::default(),
        weight: Default::default(),
        color: Colour([0; 3]),
        outline: None,
        depth: None,
    }
}

fn together(size: (u32, u32), pieces: &[Piece]) -> Vec<Vec<&str>> {
    let blocks = blocks(size.0, size.1, pieces);
    let mut seen: Vec<usize> = blocks.clone();
    seen.sort_unstable();
    seen.dedup();
    let of = |block: usize| {
        pieces
            .iter()
            .zip(&blocks)
            .filter(move |(_, own)| **own == block)
    };
    seen.into_iter()
        .map(|block| of(block).map(|(piece, _)| piece.text.as_str()).collect())
        .collect()
}

#[test]
fn a_heading_and_its_list_are_one_block_and_the_next_heading_starts_another() {
    let notes = [
        piece("IMPORTANT NOTES:", [28.0, 566.0, 377.0, 598.0], 0.0),
        piece("- GAMEMODE IS ADVENTURE", [28.0, 648.0, 541.0, 680.0], 0.0),
        piece("- AUTOMATIC RESETS", [28.0, 689.0, 428.0, 721.0], 0.0),
        piece("FOR SPEEDRUNNERS:", [28.0, 812.0, 403.0, 846.0], 0.0),
        piece(
            "- USE /FUNCTION\nTO RESET",
            [28.0, 856.0, 691.0, 928.0],
            0.0,
        ),
        piece("DO NOT SPAM", [33.0, 937.0, 623.0, 969.0], 0.0),
        piece("See our trailer", [630.0, 504.0, 999.0, 564.0], 0.0),
    ];
    assert_eq!(
        together((640, 512), &notes),
        [
            vec!["IMPORTANT NOTES:"],
            vec!["- GAMEMODE IS ADVENTURE", "- AUTOMATIC RESETS"],
            vec![
                "FOR SPEEDRUNNERS:",
                "- USE /FUNCTION\nTO RESET",
                "DO NOT SPAM"
            ],
            vec!["See our trailer"],
        ]
    );
    let sign = [
        piece("Sustainable", [22.0, 268.0, 202.0, 307.0], 0.0),
        piece(
            "Only the finest materials",
            [22.0, 340.0, 331.0, 381.0],
            0.0,
        ),
        piece("Low cost and effort", [22.0, 456.0, 323.0, 492.0], 0.0),
        piece("KASIMIR\nBUILDING INC.", [519.0, 145.0, 995.0, 391.0], 0.0),
    ];
    let blocks = together((384, 256), &sign);
    assert_eq!(blocks.len(), 3, "{blocks:?}");
    assert_eq!(blocks[0], ["Sustainable", "Only the finest materials"]);
}

#[test]
fn a_name_over_two_lines_is_one_and_a_label_beside_it_is_not() {
    let poster = [
        piece("TOODLEPIPS", [65.0, 158.0, 602.0, 262.0], 0.0),
        piece("NOODLE DIPS", [370.0, 293.0, 979.0, 404.0], 0.0),
        piece("NEW", [11.0, 716.0, 176.0, 834.0], -35.0),
    ];
    assert_eq!(together((384, 256), &poster).len(), 2);
    let film = [
        piece("a Toodlepip production", [178.0, 560.0, 812.0, 583.0], 0.0),
        piece("KILL\nDILL", [133.0, 626.0, 873.0, 863.0], 0.0),
        piece("COMING SOON", [166.0, 906.0, 832.0, 929.0], 0.0),
    ];
    assert_eq!(together((256, 384), &film).len(), 3);
    // A logo stays whatever is below it.
    let mut sign = [
        piece("Mill", [100.0, 100.0, 900.0, 200.0], 0.0),
        piece("Open", [100.0, 210.0, 900.0, 300.0], 0.0),
    ];
    assert_eq!(together((256, 256), &sign).len(), 1);
    sign[0].role = Role::Title;
    assert_eq!(together((256, 256), &sign).len(), 2);
}

#[test]
fn tilted_lines_are_followed_along_their_tilt() {
    // Two lines of one label at 45 degrees, side by side on the screen.
    let label = [
        piece("CLOSED", [200.0, 450.0, 600.0, 550.0], 45.0),
        piece("FOREVER", [278.0, 528.0, 678.0, 628.0], 45.0),
    ];
    assert_eq!(together((512, 512), &label).len(), 1);
    let apart = [
        piece("CLOSED", [200.0, 450.0, 600.0, 550.0], 45.0),
        piece("FOREVER", [500.0, 150.0, 900.0, 250.0], 45.0),
    ];
    assert_eq!(together((512, 512), &apart).len(), 2);
}
