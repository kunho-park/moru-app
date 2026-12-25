//! Pictures on map items: read as they hang, painted anew, shared.

use std::sync::Arc;

use super::*;
use crate::world::nbt::Tag;
use crate::world::patch::{Applied, Patch, apply, apply_zip};
use crate::world::pictures::{
    Facing, MapPicture, MapPixels, MapTile, PicturePlace, map_color, nearest_map_color, pictures,
    pictures_of,
};

const SIDE: usize = 128;
const CELLS: usize = SIDE * SIDE;
const VERSION: i32 = 3465;
/// A colour that is on no [`painted`] map item.
const NEW: u8 = 246;

/// Cells that are others for every `seed`, and look like themselves from no
/// other side.
fn painted(seed: usize) -> Vec<u8> {
    let cell = |at: usize| 4 + ((at % SIDE + 3 * (at / SIDE) + 31 * seed) % 240) as u8;
    (0..CELLS).map(cell).collect()
}

/// The NBT of a map item someone locked.
fn item(cells: &[u8]) -> Vec<u8> {
    let banner = r#"{Color:"red",Name:'{"text":"North gate"}',Pos:{X:1,Y:2,Z:3}}"#;
    item_with(cells, &format!("xCenter:64,banners:[{banner}],locked:1b"))
}

/// One with this in its data.
fn item_with(cells: &[u8], data: &str) -> Vec<u8> {
    let around = format!("{{data:{{{data},colors:[B;],scale:0b}},DataVersion:3465}}");
    let mut nbt = sample::nbt(&around);
    let name = b"colors";
    let own = nbt.windows(name.len()).position(|own| own == name);
    let length = own.unwrap() + name.len();
    let array = [&(cells.len() as i32).to_be_bytes(), cells].concat();
    nbt.splice(length..length + 4, array);
    nbt
}

fn cells(file: &[u8]) -> Vec<u8> {
    let nbt = match file.starts_with(&[0x1f, 0x8b]) {
        true => {
            let mut nbt = Vec::new();
            std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(file), &mut nbt).unwrap();
            nbt
        }
        false => file.to_vec(),
    };
    let root = Tag::root(&nbt).unwrap();
    let colors = root.get(b"data").unwrap().get(b"colors").unwrap();
    colors.array().to_vec()
}

fn file(map: i32) -> String {
    format!("data/map_{map}.dat")
}

/// A frame with a map item, as Java 1.13 to 1.20.4 saves it.
fn frame(facing: u8, [x, y, z]: [i32; 3], map: i32, turns: u8) -> String {
    format!(
        r#"{{id:"minecraft:item_frame",TileX:{x},TileY:{y},TileZ:{z},Facing:{facing}b,ItemRotation:{turns}b,
            Item:{{id:"minecraft:filled_map",Count:1b,tag:{{map:{map}}}}}}}"#
    )
}

/// A map with these map items and frames.
fn gallery(items: &[(i32, Vec<u8>)], frames: &[String]) -> World {
    let world = small(VERSION, "1.20.1", &sign(["Way out", "", "", ""]), "");
    for (map, cells) in items {
        world.file(&file(*map), sample::gzip(&item(cells)));
    }
    hang(&world, frames);
    world
}

fn hang(world: &World, frames: &[String]) {
    let entities = format!("{{DataVersion:{VERSION},Entities:[{}]}}", frames.join(","));
    world.region(ENTITIES, &[(0, 2, &entities)]);
}

fn place(block: [i32; 3], facing: Facing) -> PicturePlace {
    PicturePlace {
        dimension: "overworld".to_owned(),
        block,
        facing,
    }
}

/// Upright map items by number, row by row.
fn upright<const N: usize>(maps: [i32; N]) -> Vec<Option<(i32, u8)>> {
    maps.map(|map| Some((map, 0))).to_vec()
}

/// The one picture there is.
fn only(world: &World) -> (MapPicture, MapPixels) {
    let mut found = pictures(&world.root).unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    found.remove(0)
}

/// `pixels` with a box of one colour in it: from column and row to column and
/// row.
fn with_box(pixels: &MapPixels, from: (usize, usize), to: (usize, usize), color: u8) -> MapPixels {
    let mut new = pixels.clone();
    for y in from.1..to.1 {
        let row = y * pixels.width as usize;
        new.colors[row + from.0..row + to.0].fill(color);
    }
    new
}

#[test]
fn a_frame_is_read_the_way_each_version_saved_it() {
    let nether = |kind: &str| format!("DIM-1/{kind}/r.0.0.mca");
    let forms: [(i32, String, &str, &str, PicturePlace, u8); 9] = [
        // Before Java 1.8: numbers for items, and the block behind the frame.
        (
            0,
            TERRAIN.to_owned(),
            r#"{Level:{Entities:[{id:"ItemFrame",TileX:4,TileY:70,TileZ:9,Direction:0b,Dir:2b,ItemRotation:3b,
                Item:{id:358s,Damage:7s,Count:1b}}]}}"#,
            "data/map_7.dat",
            place([4, 70, 10], Facing::South),
            3,
        ),
        // Java 1.8: names, and the block it is in.
        (
            0,
            TERRAIN.to_owned(),
            r#"{Level:{Entities:[{id:"ItemFrame",TileX:4,TileY:70,TileZ:9,Facing:1b,ItemRotation:5b,
                Item:{id:"minecraft:filled_map",Damage:7s,Count:1b}}]}}"#,
            "data/map_7.dat",
            place([4, 70, 9], Facing::West),
            1,
        ),
        (
            1343,
            nether("region"),
            r#"{DataVersion:1343,Level:{Entities:[{id:"minecraft:item_frame",TileX:4,TileY:70,TileZ:9,Facing:2b,ItemRotation:0b,
                Item:{id:"minecraft:filled_map",Damage:7s,Count:1b}}]}}"#,
            "data/map_7.dat",
            PicturePlace {
                dimension: "the_nether".to_owned(),
                ..place([4, 70, 9], Facing::North)
            },
            0,
        ),
        // Java 1.13: six sides, and the number in the item's data.
        (
            2586,
            TERRAIN.to_owned(),
            r#"{DataVersion:2586,Level:{Entities:[{id:"minecraft:item_frame",TileX:4,TileY:70,TileZ:-9,Facing:1b,ItemRotation:0b,
                Item:{id:"minecraft:filled_map",Count:1b,tag:{map:7}}}]}}"#,
            "data/map_7.dat",
            place([4, 70, -9], Facing::Up),
            0,
        ),
        // Java 1.17: entities in files of their own, but not those of a chunk
        // nobody was in since.
        (
            VERSION,
            nether("entities"),
            r#"{DataVersion:3465,Entities:[{id:"minecraft:glow_item_frame",TileX:4,TileY:70,TileZ:9,Facing:4b,ItemRotation:2b,
                Item:{id:"minecraft:filled_map",Count:1b,tag:{map:7}}}]}"#,
            "data/map_7.dat",
            PicturePlace {
                dimension: "the_nether".to_owned(),
                ..place([4, 70, 9], Facing::West)
            },
            2,
        ),
        (
            VERSION,
            TERRAIN.to_owned(),
            r#"{DataVersion:2586,Level:{Entities:[{id:"minecraft:item_frame",TileX:4,TileY:70,TileZ:9,Facing:0b,ItemRotation:0b,
                Item:{id:"minecraft:filled_map",Count:1b,tag:{map:7}}}]}}"#,
            "data/map_7.dat",
            place([4, 70, 9], Facing::Down),
            0,
        ),
        // Java 1.20.5: components.
        (
            3839,
            ENTITIES.to_owned(),
            r#"{DataVersion:3839,Entities:[{id:"minecraft:item_frame",TileX:4,TileY:70,TileZ:9,Facing:5b,ItemRotation:0b,
                Item:{id:"minecraft:filled_map",count:1,components:{"minecraft:map_id":7}}}]}"#,
            "data/map_7.dat",
            place([4, 70, 9], Facing::East),
            0,
        ),
        // Java 1.21.5: one array for the block.
        (
            4440,
            ENTITIES.to_owned(),
            r#"{DataVersion:4440,Entities:[{id:"minecraft:item_frame",block_pos:[I;-4,70,9],Facing:3b,ItemRotation:0b,
                Item:{id:"minecraft:filled_map",count:1,components:{"minecraft:map_id":7}}}]}"#,
            "data/map_7.dat",
            place([-4, 70, 9], Facing::South),
            0,
        ),
        // Java 26.1: other folders.
        (
            4786,
            "dimensions/castle/deep/cellar/entities/r.0.0.mca".to_owned(),
            r#"{DataVersion:4786,Entities:[{id:"minecraft:item_frame",block_pos:[I;4,70,9],Facing:2b,ItemRotation:1b,
                Item:{id:"minecraft:filled_map",count:1,components:{"minecraft:map_id":7}}}]}"#,
            "data/minecraft/maps/7.dat",
            PicturePlace {
                dimension: "castle_deep_cellar".to_owned(),
                ..place([4, 70, 9], Facing::North)
            },
            1,
        ),
    ];
    for (version, region, chunk, map, place, turns) in forms {
        let world = World::new(version, "1.20.1", "");
        world.file(map, sample::gzip(&item(&painted(0))));
        world.region(&region, &[(5, 2, chunk)]);
        let (picture, _) = only(&world);
        assert_eq!(picture.places, [place], "{chunk}");
        assert_eq!(picture.tiles, [Some((7, turns))], "{chunk}");
    }

    // A map item without a number was the first until Java 1.17.
    for (version, shown) in [(2586, 1), (2730, 0)] {
        let world = World::new(version, "1.17.1", "");
        world.file(&file(0), sample::gzip(&item(&painted(0))));
        let chunk = format!(
            r#"{{DataVersion:{version},Entities:[{{id:"minecraft:item_frame",TileX:4,TileY:70,TileZ:9,Facing:2b,
                Item:{{id:"minecraft:filled_map",Count:1b}}}}]}}"#
        );
        world.region(ENTITIES, &[(5, 2, &chunk)]);
        assert_eq!(pictures(&world.root).unwrap().len(), shown, "{version}");
    }
}

#[test]
fn a_picture_reads_the_same_on_every_side() {
    let items: Vec<_> = (1..=4).map(|map| (map as i32, painted(map))).collect();
    // Its four tiles as someone who looks at them reads them.
    let sides: [(u8, u8, Facing, [[i32; 3]; 4]); 7] = [
        (
            2,
            0,
            Facing::North,
            [[5, 70, 3], [4, 70, 3], [5, 69, 3], [4, 69, 3]],
        ),
        (
            3,
            0,
            Facing::South,
            [[4, 70, 8], [5, 70, 8], [4, 69, 8], [5, 69, 8]],
        ),
        (
            4,
            0,
            Facing::West,
            [[30, 70, 4], [30, 70, 5], [30, 69, 4], [30, 69, 5]],
        ),
        (
            5,
            0,
            Facing::East,
            [[40, 70, 5], [40, 70, 4], [40, 69, 5], [40, 69, 4]],
        ),
        (
            1,
            0,
            Facing::Up,
            [[4, 60, 14], [5, 60, 14], [4, 60, 15], [5, 60, 15]],
        ),
        (
            0,
            0,
            Facing::Down,
            [[4, 65, 15], [5, 65, 15], [4, 65, 14], [5, 65, 14]],
        ),
        // On the floor for who comes from the west: its top is in the east.
        (
            1,
            1,
            Facing::Up,
            [[25, 60, 24], [25, 60, 25], [24, 60, 24], [24, 60, 25]],
        ),
    ];
    let frames = sides.iter().flat_map(|(facing, turns, _, blocks)| {
        (1..)
            .zip(blocks)
            .map(|(map, block)| frame(*facing, *block, map, *turns))
    });
    let world = gallery(&items, &frames.collect::<Vec<_>>());
    let (picture, pixels) = only(&world);
    assert_eq!((picture.columns, picture.rows), (2, 2));
    assert_eq!(picture.tiles, upright([1, 2, 3, 4]));
    let mut places: Vec<PicturePlace> = sides
        .iter()
        .map(|(_, _, facing, blocks)| place(blocks[0], *facing))
        .collect();
    places.sort();
    assert_eq!(picture.places, places);
    assert_eq!((pixels.width, pixels.height), (256, 256));
    for (tile, (_, cells)) in items.iter().enumerate() {
        for (y, row) in cells.chunks(SIDE).enumerate() {
            let start = (tile / 2 * SIDE + y) * 256 + tile % 2 * SIDE;
            assert_eq!(pixels.colors[start..start + SIDE], *row);
        }
    }
    // The same out of a zip that is no file.
    let zip: Arc<[u8]> = std::fs::read(shared(&world, "Old Castle/", "map.zip"))
        .unwrap()
        .into();
    assert_eq!(pictures_of(Arc::new(zip)).unwrap(), [(picture, pixels)]);
}

#[test]
fn a_turned_map_item_is_seen_and_painted_turned() {
    // One corner cell is black, the others white.
    let mut cells = vec![34; CELLS];
    cells[0] = 119;
    let corners = |pixels: &MapPixels| {
        let at = |x: usize, y: usize| pixels.colors[y * pixels.width as usize + x];
        [at(0, 0), at(127, 0), at(127, 127), at(0, 127)]
    };
    for turns in 0..4 {
        let world = gallery(&[(7, cells.clone())], &[frame(2, [0, 70, 0], 7, turns)]);
        let (picture, old) = only(&world);
        assert_eq!(picture.tiles, [Some((7, turns))]);
        let mut seen = [34; 4];
        seen[usize::from(turns)] = 119;
        assert_eq!(corners(&old), seen, "clockwise, {turns} times");
        // What is painted at the top left there is somewhere else on the item.
        let new = with_box(&old, (0, 0), (1, 1), NEW);
        let tiles = picture.tiles_of(&new, &old);
        let mut own = cells.clone();
        own[[0, 127 * SIDE, CELLS - 1, 127][usize::from(turns)]] = NEW;
        assert_eq!(
            tiles,
            [MapTile {
                map: 7,
                colors: own
            }],
            "{turns}"
        );
        assert_eq!(picture.tiles_of(&old, &old), []);
    }
    // Looks count, not numbers: 1 is nothing, as 0 is.
    let mut clear = painted(0);
    clear[5] = 0;
    let world = gallery(&[(7, clear)], &[frame(2, [0, 70, 0], 7, 0)]);
    let (picture, old) = only(&world);
    let new = with_box(&old, (5, 0), (6, 1), 1);
    assert_eq!(picture.tiles_of(&new, &old), []);
}

#[test]
fn what_hangs_in_one_block_is_told_apart() {
    let items = [
        (1, painted(1)),
        (2, painted(2)),
        (3, vec![0; CELLS]),
        (4, vec![34; CELLS]),
    ];
    let frames = [
        // One over the other, with something on one of them only.
        frame(2, [0, 70, 0], 3, 0),
        frame(2, [0, 70, 0], 1, 0),
        frame(2, [0, 70, 0], 4, 0),
        // On another side of the same block.
        frame(4, [0, 70, 0], 2, 0),
        // Nothing on it at all, or nothing there is.
        frame(5, [9, 70, 0], 4, 0),
        frame(5, [9, 70, 9], 99, 0),
    ];
    let world = gallery(&items, &frames);
    world.file(&file(5), sample::gzip(&item(&[4; 100])));
    world.file(&file(6), b"not a map item");
    world.file("data/map_007.dat", sample::gzip(&item(&painted(7))));
    let found = pictures(&world.root).unwrap();
    let found: Vec<_> = found
        .iter()
        .map(|(picture, _)| (&picture.tiles, &picture.places))
        .collect();
    assert_eq!(
        found,
        [
            (&upright([1]), &vec![place([0, 70, 0], Facing::North)]),
            (&upright([2]), &vec![place([0, 70, 0], Facing::West)]),
        ]
    );
}

#[test]
fn one_picture_has_all_its_places() {
    let items: Vec<_> = [1, 2, 3, 4, 1, 2]
        .into_iter()
        .zip([1, 2, 3, 4, 11, 12])
        .map(|(seed, map)| (map, painted(seed)))
        .collect();
    let wall = |z: i32, maps: [Option<i32>; 4]| {
        let blocks = [[5, 70, z], [4, 70, z], [5, 69, z], [4, 69, z]];
        let hung = blocks.into_iter().zip(maps);
        hung.filter_map(move |(block, map)| Some(frame(2, block, map?, 0)))
    };
    let frames: Vec<String> = [
        wall(0, [Some(1), Some(2), Some(3), Some(4)]),
        // Other map items with the same on them.
        wall(3, [Some(11), Some(12), Some(3), Some(4)]),
        // One fell off, and in the next place all but one.
        wall(6, [Some(1), None, Some(3), Some(4)]),
        wall(9, [None, None, None, Some(4)]),
    ]
    .into_iter()
    .flatten()
    // And upside down.
    .chain([
        frame(2, [4, 69, 12], 1, 2),
        frame(2, [5, 69, 12], 2, 2),
        frame(2, [4, 70, 12], 3, 2),
        frame(2, [5, 70, 12], 4, 2),
    ])
    .collect();
    let (picture, old) = only(&gallery(&items, &frames));
    assert_eq!(picture.tiles, upright([1, 2, 3, 4]));
    assert_eq!(picture.copies, [[Some((11, 0)), Some((12, 0)), None, None]]);
    // Upside down its top left tile is at the bottom right.
    let blocks: Vec<_> = picture.places.iter().map(|place| place.block).collect();
    assert_eq!(
        blocks,
        [[4, 69, 12], [5, 70, 0], [5, 70, 3], [5, 70, 6], [5, 70, 9]]
    );

    // All of them get what is new.
    let new = with_box(&old, (100, 10), (140, 20), NEW);
    let tiles = picture.tiles_of(&new, &old);
    let maps: Vec<i32> = tiles.iter().map(|tile| tile.map).collect();
    assert_eq!(maps, [1, 2, 11, 12]);
    assert_eq!(tiles[0].colors, tiles[2].colors);

    // The next release of the map: other numbers, and more on the wall.
    let items: Vec<_> = (0..4)
        .map(|map| (map + 50, painted(map as usize + 1)))
        .collect();
    let frames: Vec<String> = wall(0, [50, 51, 52, 53].map(Some)).collect();
    assert_eq!(only(&gallery(&items, &frames)).0.id, picture.id);
}

#[test]
fn pictures_that_touch_are_told_apart_when_one_hangs_alone() {
    let items: Vec<_> = (1..=5).map(|map| (map as i32, painted(map))).collect();
    let row = |z: i32, maps: &[i32]| {
        let hung = (0..).zip(maps);
        let hung = hung.map(|(at, map)| frame(3, [at, 70, z], *map, 0));
        hung.collect::<Vec<_>>()
    };
    let listed = |frames: &[Vec<String>]| {
        let found = pictures(&gallery(&items, &frames.concat()).root).unwrap();
        let found = found
            .into_iter()
            .filter(|(picture, _)| !picture.places.is_empty());
        let found = found.map(|(picture, _)| {
            let maps: Vec<i32> = picture
                .tiles
                .iter()
                .flatten()
                .map(|(map, _)| *map)
                .collect();
            (maps, picture.places.len())
        });
        found.collect::<Vec<_>>()
    };
    let one = |maps: &[i32], places: usize| (maps.to_vec(), places);
    // Nothing says where one ends.
    assert_eq!(listed(&[row(0, &[1, 2, 3, 4])]), [one(&[1, 2, 3, 4], 1)]);
    assert_eq!(
        listed(&[row(0, &[1, 2, 3, 4]), row(5, &[2, 3])]),
        [one(&[1], 1), one(&[2, 3], 2), one(&[4], 1)]
    );
    // A single tile of a picture may have been left over somewhere.
    assert_eq!(
        listed(&[row(0, &[1, 2, 3]), row(5, &[3])]),
        [one(&[1, 2, 3], 2)]
    );
    assert_eq!(
        listed(&[row(0, &[1, 2, 3]), row(5, &[3]), row(7, &[3])]),
        [one(&[1, 2], 1), one(&[3], 3)]
    );
}

/// A map item in a stack, as Java 1.13 to 1.20.4 has it.
fn stack(map: i32) -> String {
    format!(r#"{{Slot:0b,id:"minecraft:filled_map",Count:1b,tag:{{map:{map}}}}}"#)
}

/// The numbers of the map items `world` has pictures on that hang nowhere.
fn loose(world: &World) -> Vec<i32> {
    let found = pictures(&world.root).unwrap().into_iter();
    let loose = found.filter(|(picture, _)| picture.places.is_empty());
    loose
        .flat_map(|(picture, _)| picture.tiles)
        .map(|tile| tile.unwrap().0)
        .collect()
}

/// A map item for each of these numbers, and one nobody ever sees.
fn drawn(world: &World, maps: std::ops::RangeInclusive<i32>) {
    for map in maps.chain([99]) {
        world.file(&file(map), sample::gzip(&item(&painted(map as usize))));
    }
}

#[test]
fn a_map_item_in_no_frame_counts_where_a_player_can_come_by_it() {
    let chest = |item: &str| format!(r#"{{id:"minecraft:chest",x:1,y:1,z:1,Items:[{item}]}}"#);
    let command = |command: &str| {
        format!(r#"{{id:"minecraft:command_block",x:2,y:1,z:1,Command:"{command}"}}"#)
    };
    let shulker = format!(
        r#"{{Slot:1b,id:"minecraft:shulker_box",Count:1b,tag:{{BlockEntityTag:{{Items:[{}]}}}}}}"#,
        stack(2)
    );
    let blocks = [
        chest(&stack(1)),
        chest(&shulker),
        command("give @p filled_map{map:3}"),
        // Asked for, and by a player who has to have it from somewhere.
        command("clear @p filled_map{map:21}"),
        command("execute if data entity @p {SelectedItem:{tag:{map:22}}} run say Hi"),
    ];
    let function = "\
item replace entity @s weapon.offhand with filled_map{map:4}
data modify entity @e[tag=screen,limit=1] Item.tag.map set value 5
execute at @p run summon item ~ ~ ~ {Item:{id:\"minecraft:filled_map\",Count:1b,tag:{map:6}}}
execute as @a[nbt={SelectedItem:{id:\"minecraft:filled_map\",tag:{map:23}}}] run say Hi
";
    let world = small(VERSION, "1.20.1", &blocks.join(","), function);
    drawn(&world, 1..=30);
    let entities = [
        format!(r#"{{id:"minecraft:chest_minecart",Items:[{}]}}"#, stack(7)),
        format!(r#"{{id:"minecraft:item_display",item:{}}}"#, stack(8)),
        format!(
            r#"{{id:"minecraft:armor_stand",HandItems:[{},{{}}]}}"#,
            stack(9)
        ),
        format!(r#"{{id:"minecraft:item",Item:{}}}"#, stack(10)),
        format!(
            r#"{{id:"minecraft:villager",Offers:{{Recipes:[{{buy:{{id:"minecraft:emerald",Count:1b}},sell:{}}}]}}}}"#,
            stack(11)
        ),
    ];
    hang(&world, &entities);
    let loot = |function: &str| {
        format!(
            r#"{{"pools":[{{"rolls":1,"entries":[{{"type":"minecraft:item","name":"minecraft:filled_map","functions":[{function}]}}]}}]}}"#
        )
    };
    world.file(
        "datapacks/p/data/p/loot_tables/prize.json",
        loot(r#"{"function":"minecraft:set_nbt","tag":"{map:12}"}"#),
    );
    world.file(
        "datapacks/q.zip",
        zipped(&[(
            "data/q/item_modifiers/turn.json",
            br#"{"function":"minecraft:set_nbt","tag":"{\"map\":13}"}"#,
        )]),
    );
    let template = format!(
        "{{DataVersion:{VERSION},blocks:[{{pos:[0,0,0],state:0,nbt:{{id:\"minecraft:barrel\",Items:[{}]}}}}]}}",
        stack(14)
    );
    let template = sample::gzip(&sample::nbt(&template));
    world.file("generated/p/structures/hut.nbt", template);
    // What players have on them may be from anywhere.
    let player = format!(
        "{{DataVersion:{VERSION},Inventory:[{}],EnderItems:[{}]}}",
        stack(24),
        stack(25)
    );
    world.file("playerdata/a.dat", sample::gzip(&sample::nbt(&player)));
    assert_eq!(loose(&world), (1..=14).collect::<Vec<_>>());

    // Since Java 1.20.5.
    let blocks = [
        chest(r#"{Slot:0b,id:"minecraft:filled_map",count:1,components:{"minecraft:map_id":1}}"#),
        command("give @p filled_map[map_id=2]"),
        command("clear @p filled_map[map_id=20]"),
    ];
    let function = "data modify entity @s Item.components.\"minecraft:map_id\" set value 3";
    let world = small(3839, "1.20.6", &blocks.join(","), function);
    drawn(&world, 1..=20);
    world.file(
        "datapacks/p/data/p/loot_tables/prize.json",
        loot(r#"{"function":"minecraft:set_components","components":{"minecraft:map_id":4}}"#),
    );
    assert_eq!(loose(&world), [1, 2, 3, 4]);

    // Before 1.13, and before 1.8, when items had numbers.
    for (id, name) in [(r#""minecraft:filled_map""#, "filled_map"), ("358s", "358")] {
        let world = World::new(0, "1.7.10", "");
        drawn(&world, 1..=20);
        let blocks = [
            chest(&format!("{{Slot:0b,id:{id},Damage:1s,Count:1b}}")),
            command(&format!("give @p {name} 1 2")),
            command(&format!("clear @p {name} 20")),
            chest(r#"{Slot:0b,id:"minecraft:iron_sword",Damage:19s,Count:1b}"#),
        ];
        let chunk = format!("{{Level:{{TileEntities:[{}]}}}}", blocks.join(","));
        world.region(TERRAIN, &[(0, 2, &chunk)]);
        world.file(
            "data/loot_tables/p/prize.json",
            loot(r#"{"function":"set_data","data":3}"#),
        );
        assert_eq!(loose(&world), [1, 2, 3], "{name}");
    }
}

#[test]
fn any_picture_counts_when_a_command_picks_them_by_a_score() {
    let store = "execute store result entity @e[tag=screen,limit=1] Item.tag.map int 1 run scoreboard players get slide show";
    let copy =
        "data modify entity @e[tag=screen,limit=1] Item.tag.map set from storage p:show slide";
    for function in [store, copy, "$give @s filled_map{map:$(slide)}"] {
        let world = small(VERSION, "1.20.1", "", function);
        drawn(&world, 1..=3);
        assert_eq!(loose(&world), [1, 2, 3, 99], "{function}");
    }
}

/// The map items of each picture of a map where none hangs.
fn screens(world: &World) -> Vec<Vec<i32>> {
    let found = pictures(&world.root).unwrap().into_iter();
    let maps = found.map(|(picture, _)| {
        assert!(picture.places.is_empty(), "{picture:?}");
        let tiles = picture.tiles.iter();
        tiles.map(|tile| tile.unwrap().0).collect()
    });
    maps.collect()
}

#[test]
fn what_commands_show_in_frames_side_by_side_is_one_picture() {
    // Who looks east at them sees the lower z on the left.
    let up = |map: i32, y: i32, z: i32, tag: &str| {
        format!(
            r#"summon glow_item_frame 9 {y} {z} {{Facing:-4b,Fixed:true,Item:{{id:"minecraft:filled_map",Count:1b,tag:{{map:{map}}}}},Tags:[screen,{tag}]}}"#
        )
    };
    let first = [
        up(1, 5, 1, "a"),
        up(2, 5, 2, "b"),
        up(3, 4, 1, "c"),
        up(4, 4, 2, "d"),
    ];
    let world = small(VERSION, "1.20.1", "", &first.join("\n"));
    drawn(&world, 1..=17);
    // One has nothing on it, and one would be no picture by itself.
    world.file(&file(4), sample::gzip(&item(&[34; CELLS])));
    let hills: Vec<u8> = (0..CELLS).map(|at| 4 + (at / 7 % 3) as u8).collect();
    let view = item_with(&hills, "trackingPosition:1b,locked:0b");
    world.file(&file(6), sample::gzip(&view));
    let function = |name: &str, lines: &str| {
        world.file(
            &format!("datapacks/p/data/p/functions/{name}.mcfunction"),
            lines,
        );
    };
    function(
        "next",
        "\
data modify entity @e[tag=a,limit=1] Item.tag.map set value 5
data modify entity @e[tag=b,limit=1] Item.tag.map set value 6
data modify entity @e[tag=c,limit=1] Item.tag.map set value 7
data modify entity @e[tag=d,limit=1] Item.tag.map set value 8",
    );
    // Two pictures of one function, frame by frame and in other words.
    function(
        "last",
        r#"
item replace entity @e[type=glow_item_frame,tag=screen,tag=a] container.0 with filled_map{map:9}
item replace entity @e[type=glow_item_frame,tag=screen,tag=a] container.0 with filled_map{map:13}
execute as @e[tag=b] run data modify entity @s Item.tag set value {map:10}
execute as @e[tag=b] if score show slide matches 2 run data modify entity @s Item.tag set value {map:14}
data merge entity @e[tag="c",limit=1] {Item:{tag:{map:11}}}
data merge entity @e[tag="c",limit=1] {Item:{tag:{map:15}}}
data modify entity @e[tag=d,limit=1] Item set value {id:"minecraft:filled_map",Count:1b,tag:{map:12}}
data modify entity @e[tag=d,limit=1] Item set value {id:"minecraft:filled_map",Count:1b,tag:{map:16}}
# Any of the four.
data modify entity @e[tag=screen,limit=1,sort=random] Item.tag.map set value 17"#,
    );
    assert_eq!(
        screens(&world),
        [
            vec![1, 2, 3, 4],
            vec![5, 6, 7, 8],
            vec![9, 10, 11, 12],
            vec![13, 14, 15, 16],
            vec![17]
        ]
    );
    let (first, _) = &pictures(&world.root).unwrap()[0];
    assert_eq!((first.columns, first.rows), (2, 2));

    // Command blocks fill frames that hang there empty. Which of them runs
    // first is not said anywhere.
    let command = |x: i32, command: &str| {
        format!(r#"{{id:"minecraft:command_block",x:{x},y:1,z:1,Command:'{command}'}}"#)
    };
    let put = |x: i32, tag: &str, map: i32| {
        let slot = format!("@e[tag={tag},limit=1] container.0");
        command(
            x,
            &format!("item replace entity {slot} with filled_map{{map:{map}}}"),
        )
    };
    let blocks = [
        put(1, "left", 1),
        put(2, "right", 2),
        put(3, "top", 3),
        put(4, "low", 4),
        put(5, "top", 5),
        put(6, "low", 6),
    ];
    let world = small(VERSION, "1.20.1", &blocks.join(","), "");
    drawn(&world, 1..=6);
    let empty = |[x, y]: [i32; 2], tag: &str| {
        format!(
            r#"{{id:"minecraft:item_frame",TileX:{x},TileY:{y},TileZ:9,Facing:3b,Tags:["{tag}"]}}"#
        )
    };
    let frames = [
        empty([4, 70], "left"),
        empty([5, 70], "right"),
        empty([9, 70], "top"),
        empty([9, 69], "low"),
    ];
    hang(&world, &frames);
    assert_eq!(
        screens(&world),
        [vec![1, 2], vec![3], vec![4], vec![5], vec![6]]
    );

    // Before Java 1.13 a frame had other numbers for its sides.
    let world = World::new(1343, "1.12.2", "");
    drawn(&world, 1..=4);
    let item = |map: i32| format!(r#"Item:{{id:"minecraft:filled_map",Damage:{map}s,Count:1b}}"#);
    let lines = [
        format!(
            r#"summon ItemFrame 5 70 4 {{Facing:3b,{},Tags:["a"]}}"#,
            item(1)
        ),
        format!(
            r#"summon item_frame 5 70 3 {{Facing:3b,{},Tags:["b"]}}"#,
            item(2)
        ),
        format!("entitydata @e[type=ItemFrame,tag=a] {{{}}}", item(3)),
        format!("entitydata @e[type=ItemFrame,tag=b] {{{}}}", item(4)),
    ];
    world.file("data/functions/p/f.mcfunction", lines.join("\n"));
    assert_eq!(screens(&world), [[1, 2], [3, 4]]);
}

#[test]
fn a_view_of_the_world_is_no_picture_unless_it_hangs() {
    // As the game draws hills, and as it draws a picture laid out in blocks.
    let hills = |from: usize| -> Vec<u8> {
        let shades = (from..from + CELLS).map(|at| (at / 7 % 3) as u8);
        shades.map(|shade| 4 + shade).collect()
    };
    let blocks = (0..CELLS).map(|at| 14 + (at / 64 % 9) as u8);
    let floor: Vec<u8> = blocks.map(|block| 4 * block + 1).collect();
    let mut dark = hills(4);
    dark[77] = 7;
    let sea = [48, 49, 50, 48, 49, 50, 49, 48].repeat(CELLS / 8);
    let explored = "trackingPosition:1b,unlimitedTracking:0b,locked:0b,xCenter:0,zCenter:0";
    let treasure = "trackingPosition:1b,unlimitedTracking:1b,locked:0b";
    let kept = [
        (1, floor.clone(), explored),
        (2, hills(2), "trackingPosition:0b"),
        (3, hills(3), "trackingPosition:1b,locked:1b"),
        (4, dark.clone(), explored),
    ];
    let left = [
        (11, hills(11), explored),
        // Since Java 1.21.5 only what is unusual is written.
        (12, hills(12), "xCenter:0,zCenter:0"),
        (13, dark, treasure),
        (14, floor, treasure),
        (15, sea, explored),
    ];
    let items = kept.iter().chain(&left);
    let stacks: Vec<String> = items.clone().map(|(map, ..)| stack(*map)).collect();
    let chest = format!(
        r#"{{id:"minecraft:chest",x:1,y:1,z:1,Items:[{}]}}"#,
        stacks.join(",")
    );
    let world = small(VERSION, "1.20.1", &chest, "");
    for (map, cells, data) in items {
        world.file(&file(*map), sample::gzip(&item_with(cells, data)));
    }
    assert_eq!(loose(&world), [1, 2, 3, 4]);
    // Whoever made the map put these up for everyone.
    hang(
        &world,
        &[frame(3, [0, 70, 0], 11, 0), frame(3, [9, 70, 0], 12, 0)],
    );
    let found = pictures(&world.root).unwrap();
    let hung = found
        .iter()
        .filter(|(picture, _)| !picture.places.is_empty());
    let hung: Vec<_> = hung.map(|(picture, _)| picture.tiles.clone()).collect();
    assert_eq!(hung, [upright([11]), upright([12])]);
}

/// Every file of a copy is the source's but for the cells of `tiles`.
fn assert_painted(before: &[(String, Vec<u8>)], after: &[(String, Vec<u8>)], tiles: &[MapTile]) {
    assert_eq!(before.len(), after.len());
    for ((path, old), (name, new)) in before.iter().zip(after) {
        assert_eq!(path, name);
        let Some(tile) = tiles.iter().find(|tile| file(tile.map) == *path) else {
            assert!(old == new, "{path} changed");
            continue;
        };
        let packed = |bytes: &[u8]| bytes.starts_with(&[0x1f, 0x8b]);
        assert_eq!(packed(old), packed(new), "{path}");
        assert!(cells(new) == tile.colors, "{path}");
        let unpacked = |bytes: &[u8]| match packed(bytes) {
            true => gzipped_text(bytes),
            false => sample::text(bytes),
        };
        assert_eq!(unpacked(old), unpacked(new), "{path}");
        let size = |bytes: &[u8]| match packed(bytes) {
            true => u32::from_le_bytes(bytes[bytes.len() - 4..].try_into().unwrap()) as usize,
            false => bytes.len(),
        };
        assert_eq!(size(old), size(new), "{path}");
    }
}

#[test]
fn a_copy_gets_new_cells_and_keeps_everything_else() {
    let items = [(1, painted(1)), (2, painted(2)), (3, painted(3))];
    let frames = [frame(3, [0, 70, 0], 1, 0), frame(3, [1, 70, 0], 2, 0)];
    let world = gallery(&items, &frames);
    // Some tools don't pack them.
    world.file(&file(2), item(&painted(2)));
    let found = pictures(&world.root).unwrap();
    let (picture, old) = &found[0];
    let new = with_box(old, (64, 40), (192, 60), NEW);
    let tiles = picture.tiles_of(&new, old);
    assert_eq!(tiles.len(), 2);
    let differ = tiles[0]
        .colors
        .iter()
        .zip(&items[0].1)
        .filter(|(new, old)| new != old);
    assert_eq!(differ.count(), 64 * 20);

    let before = files_below(&world.root);
    let to = |source: &Path, files: &[FileOutput], tiles: &[MapTile], name: &str| {
        let destination = world.out.join(name);
        translate(
            source,
            files,
            tiles,
            &destination,
            "en_us",
            "ko_kr",
            &|_| (),
        )
        .unwrap()
    };
    let copy = to(&world.root, &[], &tiles, "folder");
    assert_eq!((copy.changed, copy.translated), (2, 0));
    assert_painted(&before, &files_below(&copy.path), &tiles);
    assert!(files_below(&world.root) == before, "the map is only read");
    let shown = pictures(&copy.path).unwrap();
    assert_eq!((&shown[0].0.places, &shown[0].1), (&picture.places, &new));

    // A zip gives the same, as a zip and unpacked.
    let zip = shared(&world, "Old Castle/", "map.zip");
    let unpacked = to(&zip, &[], &tiles, "unpacked");
    assert_painted(&before, &files_below(&unpacked.path), &tiles);
    let zipped = to(&zip, &[], &tiles, "copy.zip");
    assert_eq!(pictures(&zipped.path).unwrap(), shown);
    // Nothing new is no change, and the last of two is the one.
    let same: Vec<MapTile> = items
        .iter()
        .map(|(map, colors)| MapTile {
            map: *map,
            colors: colors.clone(),
        })
        .collect();
    assert_eq!(to(&world.root, &[], &same, "same").changed, 0);
    let twice = [&same[..1], &tiles].concat();
    let copy = to(&world.root, &[], &twice, "twice");
    assert_painted(&before, &files_below(&copy.path), &tiles);

    // Banners on a map item have names, and those are translated.
    let files = outputs(&scan(&world.root), |_, text| Some(loud(text)));
    let both = to(&world.root, &files, &tiles, "both");
    let painted = std::fs::read(both.path.join(file(1))).unwrap();
    assert!(cells(&painted) == tiles[0].colors);
    assert!(gzipped_text(&painted).contains("NORTH GATE"));

    let gone = MapTile {
        map: 8,
        colors: vec![NEW; CELLS],
    };
    let error = translate(
        &world.root,
        &[],
        &[gone],
        &world.out.join("gone"),
        "en_us",
        "ko_kr",
        &|_| (),
    );
    assert!(error.unwrap_err().starts_with("world-changed:"));
}

#[test]
fn an_old_game_gets_no_colour_it_doesnt_know() {
    let colors: Vec<u8> = (0..CELLS).map(|at| (at % 256) as u8).collect();
    let tile = MapTile { map: 1, colors };
    for (version, bases) in [(1000, 36), (1343, 52), (2586, 59), (2730, 62), (5141, 62)] {
        let world = World::new(version, "1.20.1", "");
        let path = match version > 4774 {
            true => "data/minecraft/maps/1.dat".to_owned(),
            false => file(1),
        };
        world.file(&path, sample::gzip(&item(&painted(0))));
        let copy = world.out.join("copy");
        translate(
            &world.root,
            &[],
            std::slice::from_ref(&tile),
            &copy,
            "en_us",
            "ko_kr",
            &|_| (),
        )
        .unwrap();
        let written = cells(&std::fs::read(copy.join(&path)).unwrap());
        for (own, color) in written.iter().zip(&tile.colors) {
            assert!(usize::from(*own) < 4 * bases, "{version}: {own}");
            if usize::from(*color) < 4 * bases {
                assert_eq!(own, color);
            } else {
                assert_eq!(map_color(*own)[3], map_color(*color)[3]);
            }
        }
    }
}

#[test]
fn the_palette_is_the_games() {
    // https://minecraft.wiki/w/Map_item_format#Full_color_tables_(historical)
    for (index, color) in [
        (4, [89, 125, 39]),
        (7, [67, 94, 29]),
        (34, [255, 255, 255]),
        (119, [13, 13, 13]),
        (163, [98, 70, 19]),
        (247, [67, 88, 79]),
    ] {
        assert_eq!(map_color(index)[..3], color, "{index}");
    }
    for index in 0..=255 {
        let [red, green, blue, alpha] = map_color(index);
        let there = (4..248).contains(&index);
        assert_eq!(alpha, if there { 255 } else { 0 }, "{index}");
        if there {
            let nearest = map_color(nearest_map_color([red, green, blue]));
            assert_eq!(nearest, [red, green, blue, 255], "{index}");
        }
    }
}

/// https://bottosson.github.io/posts/oklab/
fn oklab([red, green, blue, _]: [u8; 4]) -> [f64; 3] {
    let linear = |part: u8| match f64::from(part) / 255.0 {
        part if part <= 0.04045 => part / 12.92,
        part => ((part + 0.055) / 1.055).powf(2.4),
    };
    let [red, green, blue] = [red, green, blue].map(linear);
    let l = (0.4122214708 * red + 0.5363325363 * green + 0.0514459929 * blue).cbrt();
    let m = (0.2119034982 * red + 0.6806995451 * green + 0.1073969566 * blue).cbrt();
    let s = (0.0883024619 * red + 0.2817188376 * green + 0.6299787005 * blue).cbrt();
    [
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    ]
}

#[test]
fn the_nearest_colour_is_the_one_that_looks_most_alike() {
    let palette: Vec<[f64; 3]> = (4..248).map(|index| oklab(map_color(index))).collect();
    let far = |one: [f64; 3], other: [f64; 3]| -> f64 {
        one.iter()
            .zip(other)
            .map(|(one, other)| (one - other).powi(2))
            .sum()
    };
    // Twice, as it is asked for the same ones all the time.
    let grid = || (0..18usize.pow(3)).map(|at| [at / 324, at / 18 % 18, at % 18]);
    for part in grid().chain(grid()) {
        let [red, green, blue] = part.map(|part| part as u8 * 15);
        let color = oklab([red, green, blue, 255]);
        let nearest = nearest_map_color([red, green, blue]);
        let found = far(color, oklab(map_color(nearest)));
        let best = palette
            .iter()
            .map(|other| far(color, *other))
            .fold(f64::MAX, f64::min);
        assert!(found < best + 1e-6, "{red} {green} {blue}: {nearest}");
    }
}

// --- shared -------------------------------------------------------------------------

/// A map with a picture of two tiles, what is new on it, and the patch with
/// that.
fn shared_picture() -> (World, Vec<MapTile>, Patch) {
    let items = [(1, painted(1)), (2, painted(2)), (3, painted(3))];
    let frames = [frame(3, [0, 70, 0], 1, 0), frame(3, [1, 70, 0], 2, 1)];
    let world = gallery(&items, &frames);
    let found = pictures(&world.root).unwrap();
    let (picture, old) = &found[0];
    let new = with_box(old, (64, 40), (192, 60), NEW);
    let tiles = picture.tiles_of(&new, old);
    let patch = words(&world).with_pictures(&world.root, &tiles).unwrap();
    (world, tiles, patch)
}

/// A map's texts and those in its picture, translated.
fn spoken(world: &World) -> Vec<FileOutput> {
    let mut files = outputs(&scan(&world.root), |_, text| Some(loud(text)));
    files.push(FileOutput {
        source_path: crate::world::PICTURES.to_owned(),
        source: [("0123456789ab.1".to_owned(), "Way in".to_owned())].into(),
        fresh: [("0123456789ab.1".to_owned(), "WAY IN".to_owned())].into(),
        full: [("0123456789ab.1".to_owned(), "WAY IN".to_owned())].into(),
        ..FileOutput::default()
    });
    files
}

fn words(world: &World) -> Patch {
    let info = scan(&world.root).map.unwrap();
    let pair = ("en_us", "ko_kr");
    Patch::new(
        "Castle",
        None,
        &info.fingerprint,
        pair,
        None,
        &spoken(world),
    )
    .unwrap()
}

fn json(patch: &Patch) -> serde_json::Value {
    let mut json = Vec::new();
    let bytes = patch.write().unwrap();
    std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&*bytes), &mut json).unwrap();
    serde_json::from_slice(&json).unwrap()
}

fn read(json: &serde_json::Value) -> Result<Patch, String> {
    Patch::read(&sample::gzip(json.to_string().as_bytes()))
}

#[test]
fn a_patch_brings_pictures_and_reads_as_before_without_them() {
    let (world, tiles, patch) = shared_picture();
    assert_eq!(patch.pictures.len(), 2);
    assert_eq!(read(&json(&patch)).unwrap(), patch);
    // Whoever doesn't know of pictures finds what a patch always had.
    let mut known = json(&patch);
    known.as_object_mut().unwrap().remove("pictures");
    assert_eq!(known.to_string(), json(&words(&world)).to_string());
    // It says nothing of the cells that stay: over others it is the same.
    let other = gallery(&[(1, painted(5))], &[frame(3, [0, 70, 0], 1, 0)]);
    let (picture, old) = only(&other);
    let new = with_box(&old, (64, 40), (128, 60), NEW);
    let tile = picture.tiles_of(&new, &old);
    let over = words(&other).with_pictures(&other.root, &tile).unwrap();
    assert_eq!(over.pictures[0].cells, patch.pictures[0].cells);
    assert_ne!(over.pictures[0].digest, patch.pictures[0].digest);

    let direct = translate(
        &world.root,
        &spoken(&world),
        &tiles,
        &world.out.join("direct"),
        "en_us",
        "ko_kr",
        &|_| (),
    )
    .unwrap();
    let counts = |applied: &Applied| {
        let Applied {
            pictures,
            pictures_unmatched,
            unmatched,
            missing,
            ..
        } = applied;
        (*pictures, *pictures_unmatched, *unmatched, *missing)
    };
    let applied = apply(&world.root, &patch, &world.out.join("applied")).unwrap();
    assert!(applied.same);
    assert_eq!(counts(&applied), (2, 0, 0, 0));
    assert_eq!(applied.written, patch.translated());
    assert_eq!(applied.copied.translated, direct.translated);
    assert!(files_below(&applied.copied.path) == files_below(&direct.path));
    assert_eq!(patch.tiles(&world.root).unwrap(), (tiles, 0));

    // In memory it is the same as on the disk.
    let zip = shared(&world, "Old Castle/", "map.zip");
    let on_disk = apply(&zip, &patch, &world.out.join("copy.zip")).unwrap();
    let bytes: Arc<[u8]> = std::fs::read(&zip).unwrap().into();
    let (in_memory, applied) = apply_zip(bytes, &patch, "copy").unwrap();
    assert_eq!(counts(&applied), (2, 0, 0, 0));
    assert!(std::fs::read(&on_disk.copied.path).unwrap() == in_memory);
}

#[test]
fn a_picture_goes_where_the_map_has_the_old_one() {
    let (_, tiles, patch) = shared_picture();
    // What a map with these map items gets, by number.
    let given = |items: &[(i32, Vec<u8>)]| {
        let world = gallery(items, &[]);
        let applied = apply(&world.root, &patch, &world.out.join("copy")).unwrap();
        let painted: Vec<i32> = items
            .iter()
            .filter(|(map, old)| {
                let new = cells(&std::fs::read(applied.copied.path.join(file(*map))).unwrap());
                let is_new = tiles.iter().any(|tile| tile.colors == new);
                assert!(is_new || new == *old, "{map}");
                is_new
            })
            .map(|(map, _)| *map)
            .collect();
        // The words in them count when all of them are there.
        let all = applied.pictures_unmatched == 0;
        assert_eq!(applied.written, patch.translated() - usize::from(!all));
        (painted, applied.pictures, applied.pictures_unmatched)
    };
    // By number, and a second one that looks the same is not the patch's.
    let same = [(1, painted(1)), (2, painted(2)), (9, painted(1))];
    assert_eq!(given(&same), (vec![1, 2], 2, 0));
    // Under other numbers, some of them of the other tile.
    let moved = [(2, painted(1)), (1, painted(2)), (7, painted(4))];
    assert_eq!(given(&moved), (vec![2, 1], 2, 0));
    // Redrawn, or there more often than the patch knows.
    let redrawn = [(1, painted(5)), (2, painted(2))];
    assert_eq!(given(&redrawn), (vec![2], 1, 1));
    let more = [(5, painted(1)), (6, painted(1)), (2, painted(2))];
    assert_eq!(given(&more), (vec![2], 1, 1));

    // The same looks that became different things have no place but their own.
    let mut json = json(&patch);
    let pictures = json["pictures"].as_array_mut().unwrap();
    pictures[1]["digest"] = pictures[0]["digest"].clone();
    let patch = read(&json).unwrap();
    let world = gallery(&[(8, painted(1)), (9, painted(1))], &[]);
    let applied = apply(&world.root, &patch, &world.out.join("copy")).unwrap();
    assert_eq!((applied.pictures, applied.pictures_unmatched), (0, 2));

    // Pictures alone are enough for it to be the right map.
    let mut json = json.clone();
    json["rows"] = serde_json::json!([]);
    let world = gallery(&[(1, painted(1))], &[]);
    let applied = apply(&world.root, &read(&json).unwrap(), &world.out.join("copy")).unwrap();
    assert_eq!((applied.pictures, applied.written), (1, 0));
    let world = gallery(&[(1, painted(6))], &[]);
    let error = apply(&world.root, &read(&json).unwrap(), &world.out.join("copy"));
    assert!(error.unwrap_err().starts_with("patch-mismatch:"));
}

#[test]
fn a_patch_with_wrong_cells_is_refused() {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use std::io::Write;

    let (_, _, patch) = shared_picture();
    let json = json(&patch);
    let with = |field: &str, value: serde_json::Value| {
        let mut json = json.clone();
        json["pictures"][1][field] = value;
        let error = read(&json).unwrap_err();
        error.split(':').next().unwrap().to_owned()
    };
    let packed = |bytes: &[u8]| {
        let mut out =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        out.write_all(bytes).unwrap();
        serde_json::Value::from(STANDARD.encode(out.finish().unwrap()))
    };
    // A mark for each of the first eight cells, and their colours.
    let marked = |colors: &[u8]| {
        let mut bytes = vec![0; CELLS / 8];
        bytes[0] = 0xff;
        [bytes.as_slice(), colors].concat()
    };
    let mut good = json.clone();
    good["pictures"][1]["cells"] = packed(&marked(&[34; 8]));
    assert!(read(&good).is_ok());
    let whole = packed(&marked(&[34; 8])).as_str().unwrap().to_owned();
    for (what, cells) in [
        ("no Base64", "@@@@".into()),
        ("half of it", whole[..whole.len() / 2].into()),
        ("nothing packed", STANDARD.encode(b"plain").into()),
        ("nothing", "".into()),
        ("too few cells", packed(&marked(&[34; 7]))),
        ("too many", packed(&marked(&[34; 9]))),
        ("none marked", packed(&[0; CELLS / 8])),
        ("not all marks", packed(&[0; CELLS / 8 - 1])),
        ("a colour there isn't", packed(&marked(&[248; 8]))),
        ("a bomb", packed(&vec![0; 1 << 20])),
        ("a long text", "A".repeat(1 << 20).into()),
        ("a number", 5.into()),
    ] {
        assert_eq!(with("cells", cells), "patch-invalid", "{what}");
    }
    assert_eq!(with("digest", "0123456789ABCDEF".into()), "patch-invalid");
    assert_eq!(with("map", (1i64 << 40).into()), "patch-invalid");
    assert_eq!(with("map", "1".into()), "patch-invalid");
    assert_eq!(
        with("map", json["pictures"][0]["map"].clone()),
        "patch-invalid"
    );

    let mut many = json.clone();
    many["pictures"] = vec![json["pictures"][0].clone(); 20_001].into();
    assert!(read(&many).unwrap_err().starts_with("patch-large:"));
}
