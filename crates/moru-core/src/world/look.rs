//! How a map's texts look where a player meets them: a sign with its four
//! lines, a page of a book, a message. The translations are written into the
//! same document a copy has them in, and what is there then is laid out as the
//! game does it, so a look is what the copy shows.
//!
//! All lengths are pixels of the game's interface, and a place on a line is
//! counted from the left end of its room.

mod draw;
mod fonts;
mod layout;
pub(super) mod runs;
pub(super) mod sketch;

use std::collections::{HashSet, VecDeque};
#[cfg(feature = "native")]
use std::path::Path;
use std::sync::Arc;

use serde::Serialize;

pub use runs::{Value, ValueKind};

use super::copy;
use super::graph::line;
use super::place::Step;
use super::plan::RowId;
use super::region::{self, Unread};
use super::resources::Resources;
use super::save::{Resting, Save, Storage};
use super::scan::{self, Asked, Kind, Piece, Scanned, Touched, is_nbt};
use super::text::Answers;
use super::visit::{Found, Role, Site, SiteId};
use crate::progress::Inventory;
use crate::scene::RowRef;

/// Words of one look on a line.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Span {
    pub text: String,
    /// As it is drawn there, `#rrggbb`.
    pub color: String,
    #[serde(skip_serializing_if = "is_false")]
    pub bold: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub italic: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub underlined: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub strikethrough: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub obfuscated: bool,
    /// The font its component asks for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    /// Where it begins, and how far the line moves on with it. `None` from
    /// letters on whose font can't be measured.
    pub x: Option<f32>,
    pub width: Option<f32>,
    /// The row it is from, among [`PlaceLook::rows`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row: Option<usize>,
    /// The game puts something else there while the map is played; the text
    /// only stands for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Line {
    pub spans: Vec<Span>,
    pub width: Option<f32>,
    /// What the game leaves out for want of room, going on after the spans.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cut: Vec<Span>,
}

/// What a text is on, and what it looks like there.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Look {
    /// One side of a sign.
    Sign {
        /// `oak`, `pale_oak`; `None` when only the played map has it.
        wood: Option<String>,
        /// It hangs from a chain.
        hanging: bool,
        /// It is on the side of a block.
        wall: bool,
        back: bool,
        /// `black` until someone dyes the text.
        dye: String,
        glowing: bool,
        /// Around the letters of a text that glows.
        #[serde(skip_serializing_if = "Option::is_none")]
        outline: Option<String>,
        /// What a line has room for, and from one line to the next.
        width: u32,
        line_height: u32,
        /// Always four, in the middle of their room.
        lines: Vec<Line>,
    },
    /// A page of a book, or its cover.
    Book {
        /// Written and signed, not a book and quill.
        signed: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<Line>,
        #[serde(skip_serializing_if = "Option::is_none")]
        author: Option<Line>,
        /// 0 the original, 1 a copy, 2 a copy of a copy, 3 tattered.
        generation: u8,
        /// From 1; `None` for the title and the author, which are on none.
        page: Option<usize>,
        pages: usize,
        width: u32,
        line_height: u32,
        /// 14 at most.
        lines: Vec<Line>,
        /// The lines below them that no one can read.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        over: Vec<Line>,
    },
    /// What shows when the pointer is on an item.
    Item {
        /// Without `minecraft:`; `None` for whatever a command is given.
        id: Option<String>,
        /// `None` when only the game's own name is there.
        name: Option<Line>,
        lore: Vec<Line>,
        line_height: u32,
    },
    /// Text in the air.
    Display {
        /// What a line has room for.
        width: u32,
        line_height: u32,
        align: Align,
        /// `#rrggbbaa`; `None` for none.
        background: Option<String>,
        /// How much of the letters is there, up to 255.
        opacity: u8,
        shadow: bool,
        /// It shows through blocks.
        see_through: bool,
        lines: Vec<Line>,
    },
    /// The name above an entity, or in the window of a container.
    Name {
        of: Named,
        /// Without `minecraft:`; the selector that finds it, or `None`.
        id: Option<String>,
        line: Line,
    },
    Chat {
        /// What a line has room for with the game's own settings.
        width: u32,
        line_height: u32,
        lines: Vec<Line>,
    },
    /// The large words in the middle of the screen, which are drawn four times
    /// as large as their pixels say, and twice those below them.
    Title {
        title: Option<Line>,
        subtitle: Option<Line>,
    },
    /// The line above the hotbar.
    ActionBar { line: Line },
    BossBar {
        line: Line,
        /// `white` until a command says another.
        color: String,
        /// `progress`, or `notched_6` and so on.
        overlay: String,
    },
    /// The scoreboard at the right.
    Sidebar {
        title: Option<Line>,
        entries: Vec<Entry>,
        line_height: u32,
    },
    Dialog {
        title: Option<Line>,
        body: Vec<Body>,
        inputs: Vec<Input>,
        buttons: Vec<Button>,
        /// How many buttons are beside each other.
        columns: u32,
        /// The one below them all.
        #[serde(skip_serializing_if = "Option::is_none")]
        exit: Option<Button>,
    },
    /// The note at the top right when someone makes an advancement, and what
    /// its screen says.
    Advancement {
        /// `task`, `goal` or `challenge`.
        frame: String,
        icon: Option<String>,
        /// Broken where the note breaks it.
        title: Vec<Line>,
        description: Vec<Line>,
        /// What a line of the title has room for.
        width: u32,
    },
    /// What shows when the pointer is on words.
    Tooltip { line_height: u32, lines: Vec<Line> },
    /// A text whose place says nothing of its looks.
    Text { lines: Vec<Line> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Named {
    Entity,
    Container,
}

/// One line of the scoreboard.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Entry {
    pub name: Line,
    /// At the right end; `None` when it is hidden.
    pub score: Option<Line>,
}

/// A paragraph of a dialog, or an item with one.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Body {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    pub width: u32,
    pub lines: Vec<Line>,
}

/// Something a player types or chooses in a dialog.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Input {
    /// `text`, `boolean`, `single_option` or `number_range`.
    pub of: String,
    pub width: u32,
    pub label: Option<Line>,
    /// What there is to choose from.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<Line>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Button {
    /// A label that is wider moves to and fro.
    pub width: u32,
    pub label: Line,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tooltip: Vec<Line>,
}

/// One place of a row, as it is and with the translations.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PlaceLook {
    /// `overworld`, for what is in the world.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dimension: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<[i32; 3]>,
    /// The function or data file, and the line in it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// The rows with words in it, first the one that was asked for.
    pub rows: Vec<RowRef>,
    pub before: Look,
    /// `None` when none of its rows has a translation.
    pub after: Option<Look>,
    /// Rows the copy keeps the source of. One that is only too long is in
    /// `after` all the same, to show what is wrong with it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<Refused>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Refused {
    /// Among [`PlaceLook::rows`].
    pub row: usize,
    pub why: String,
}

/// How a row looks where it stands.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RowLook {
    /// The first few places.
    pub places: Vec<PlaceLook>,
    /// How many there are.
    pub count: usize,
}

fn is_false(it: &bool) -> bool {
    !it
}

/// As many documents stay in memory for the next question.
const OPEN: usize = 8;

/// A map that is open to be looked at.
pub struct Looks {
    save: Resting,
    /// Of the game the map is played in.
    version: i32,
    scanned: Scanned,
    fonts: fonts::Fonts,
    /// The last first.
    open: VecDeque<Arc<Document>>,
}

/// A document of the map, or a chunk of one, with its places.
struct Document {
    id: SiteId,
    /// Among the scan's touched ones.
    touched: usize,
    /// The file of the save it is in.
    path: String,
    /// Text, or NBT without its compression.
    bytes: Vec<u8>,
    found: Found,
}

impl Document {
    /// Whether `id` is in it.
    fn is(&self, id: SiteId) -> bool {
        self.id == SiteId { number: 0, ..id }
    }

    /// The text met by `number`.
    fn site(&self, number: usize) -> Option<&Site> {
        let sites = &self.found.sites;
        let at = sites.binary_search_by_key(&number, |site| site.id.number);
        at.ok().map(|at| &sites[at])
    }
}

impl Looks {
    /// Read the map at `path`, a world folder or a zip.
    #[cfg(feature = "native")]
    pub fn open(path: &Path) -> Result<Self, String> {
        Self::of_save(Save::open(path)?)
    }

    /// [`Self::open`] for a zip, wherever that is.
    pub fn open_zip(map: Arc<dyn Storage>) -> Result<Self, String> {
        Self::of_save(Save::from_zip(map)?)
    }

    fn of_save(save: Save) -> Result<Self, String> {
        let resources = Resources::of(&save).map_err(|error| error.0)?;
        let scanned = scan::scan(&save, resources, Asked::Places, &Inventory)
            .map_err(|error| error.to_string())?;
        Ok(Looks {
            version: save.version,
            save: Resting::new(save),
            scanned,
            fonts: fonts::Fonts,
            open: VecDeque::new(),
        })
    }

    /// How the row `key` of `file` looks in its first places, as the map has
    /// it and with what `translated` gives for it and the rows beside it.
    /// `None` when the map has no such row.
    pub fn of<'t>(
        &mut self,
        file: &str,
        key: &str,
        translated: &dyn Fn(&str, &str) -> Option<&'t str>,
    ) -> Result<Option<RowLook>, String> {
        let Some(row) = self.scanned.plan.row_of(file, key) else {
            return Ok(None);
        };
        let plan = &self.scanned.plan;
        let (answers, refused) = plan.answers(translated, &HashSet::new(), true);
        let mut looks = RowLook {
            places: Vec::new(),
            count: plan.places[row].len(),
        };
        let places = self.scanned.places[row].clone();
        self.read(&places)?;
        for id in places {
            let open = self.open.iter().find(|open| open.is(id));
            let document = open.expect("it was read just now").clone();
            let place = self.place(&document, id.number, row, translated, &answers)?;
            let Some((mut place, unspelled)) = place else {
                continue;
            };
            for (at, row) in place.rows.iter().enumerate() {
                let same = |refused: &&crate::translated::RefusedRow| {
                    refused.source_path == row.file && refused.key == row.key
                };
                let why = refused.iter().find(same).map(|row| row.reasons.join("; "));
                let unspelled = unspelled.then(|| super::Refusal::Unwritable.to_string());
                let why = why.or(unspelled.filter(|_| at == 0));
                place
                    .refused
                    .extend(why.map(|why| Refused { row: at, why }));
            }
            looks.places.push(place);
        }
        Ok(Some(looks))
    }

    /// The rows of the map, by list and key.
    pub fn rows(&self) -> impl Iterator<Item = (&str, &str, &str)> {
        let plan = &self.scanned.plan;
        (0..plan.places.len()).map(|row| plan.source(row))
    }

    /// The place of the text met by `number`, and whether a translation has no
    /// valid spelling there.
    fn place<'t>(
        &self,
        document: &Document,
        number: usize,
        row: RowId,
        translated: &dyn Fn(&str, &str) -> Option<&'t str>,
        answers: &Answers,
    ) -> Result<Option<(PlaceLook, bool)>, String> {
        let sketches = document.found.sketches.as_ref();
        let Some((place, _)) = sketches.and_then(|sketches| sketches.find(number)) else {
            return Ok(None);
        };
        let Some(site) = document.site(number) else {
            return Ok(None);
        };
        let touched = &self.scanned.touched[document.touched];
        let mut drawing = draw::Drawing {
            plan: &self.scanned.plan,
            fonts: &self.fonts,
            document,
            version: self.version,
            region: matches!(touched.document.kind, Kind::Region { .. }),
            in_macro: self.in_macro(document, touched, site),
            number,
            rows: vec![row],
        };
        let before = drawing.look(&document.found, &document.bytes, place, None);
        let plan = &self.scanned.plan;
        let given = |row: &RowId| {
            let (path, key, _) = plan.source(*row);
            translated(path, key).is_some()
        };
        let mut unspelled = false;
        let after = if drawing.rows.iter().any(given) {
            let mut refuse = |found: Found| unspelled |= !found.refused.is_empty();
            let piece = self.piece(document.id, touched, &document.path);
            let new = copy::visit(&piece, &document.bytes, answers, &mut refuse)?;
            Some(match new {
                Some(new) => {
                    let (found, _) = piece.visit(&new, None)?;
                    drawing.look(&found, &new, place, Some(answers))
                }
                None => before.clone(),
            })
        } else {
            None
        };
        let refs = drawing.rows.iter().map(|row| {
            let (file, key, _) = plan.source(*row);
            RowRef {
                file: file.to_owned(),
                key: key.to_owned(),
            }
        });
        let look = PlaceLook {
            rows: refs.collect(),
            before,
            after,
            refused: Vec::new(),
            ..self.whereabouts(touched, site, &document.path)
        };
        Ok(Some((look, unspelled)))
    }

    fn whereabouts(&self, touched: &Touched, site: &Site, path: &str) -> PlaceLook {
        let document = &touched.document;
        let region = matches!(document.kind, Kind::Region { .. });
        let made = site.trail.iter().rev().find_map(|step| match step {
            Step::Thing(thing) => Some(thing),
            _ => None,
        });
        PlaceLook {
            dimension: region.then(|| document.area.clone()),
            at: made.and_then(|thing| thing.at).or(site.at),
            file: (!region).then(|| match &document.member {
                Some((_, member)) => crate::archive::member_path(path, member),
                None => path.to_owned(),
            }),
            line: line(&site.trail),
            rows: Vec::new(),
            before: Look::Text { lines: Vec::new() },
            after: None,
            refused: Vec::new(),
        }
    }

    /// Whether someone calls the line of a function `site` is on with words to
    /// put in it.
    fn in_macro(&self, document: &Document, touched: &Touched, site: &Site) -> bool {
        touched.document.kind == Kind::Function
            && line(&site.trail).is_some_and(|number| {
                let source = String::from_utf8_lossy(&document.bytes);
                let line = source.lines().nth(number as usize - 1);
                line.is_some_and(|line| line.trim_start().starts_with('$'))
            })
    }

    fn piece<'s>(&'s self, id: SiteId, touched: &'s Touched, path: &'s str) -> Piece<'s> {
        let member = touched.document.member.as_ref();
        Piece {
            kind: touched.document.kind,
            path: member.map_or(path, |(_, member)| member),
            version: self.version,
            id: SiteId { number: 0, ..id },
            looks: true,
        }
    }

    /// Open the documents these are in, unless they are, and close those
    /// nobody asked for in a while.
    fn read(&mut self, places: &[SiteId]) -> Result<(), String> {
        let asked = |open: &Arc<Document>| places.iter().any(|id| open.is(*id));
        self.open.make_contiguous().sort_by_key(|open| !asked(open));
        let mut new: Vec<SiteId> = places
            .iter()
            .map(|id| SiteId { number: 0, ..*id })
            .collect();
        new.retain(|id| !self.open.iter().any(|open| open.id == *id));
        new.sort_unstable();
        new.dedup();
        if new.is_empty() {
            return Ok(());
        }
        let save = self.save.open()?;
        for id in new {
            let document = self.document(&save, id)?;
            self.open.push_front(Arc::new(document));
        }
        self.open.truncate(OPEN);
        Ok(())
    }

    fn document(&self, save: &Save, id: SiteId) -> Result<Document, String> {
        let path = &save.files[id.file].path;
        let gone = || format!("world-changed: {path}");
        let own = |touched: &Touched| SiteId {
            chunk: id.chunk,
            ..touched.document.id()
        };
        let mut touched = self.scanned.touched.iter();
        let at = touched
            .position(|touched| own(touched) == id)
            .ok_or_else(gone)?;
        let touched = &self.scanned.touched[at];
        let bytes = self.bytes(save, id, touched)?.ok_or_else(gone)?;
        let (found, _) = self.piece(id, touched, path).visit(&bytes, None)?;
        Ok(Document {
            id,
            touched: at,
            path: path.clone(),
            bytes,
            found,
        })
    }

    fn bytes(&self, save: &Save, id: SiteId, touched: &Touched) -> Result<Option<Vec<u8>>, String> {
        let document = &touched.document;
        let path = &save.files[id.file].path;
        let unreadable = |error: std::io::Error| format!("world-changed: {path}: {error}");
        if let Some((index, _)) = &document.member
            && scan::resources(save) == Some(id.file)
        {
            let mut texts = self.scanned.resources.texts.iter();
            let text = texts.find(|text| text.index == *index);
            return Ok(text.map(|text| text.bytes.clone()));
        }
        let mut reader = save.reader();
        let mut bytes = reader.read(id.file).map_err(unreadable)?;
        if let Kind::Region { at } = document.kind {
            let slots = region::slots(&bytes).into_iter();
            let slots: Vec<_> = slots.filter(|slot| slot.index == id.chunk).collect();
            let chunks = scan::chunks(&mut reader, path, at, &bytes, &slots, |_, nbt| {
                nbt.map(<[u8]>::to_vec)
            });
            return match chunks {
                Ok(mut chunks) => Ok(chunks.pop()),
                Err(Unread::Damaged | Unread::Compression(_)) => Ok(None),
            };
        }
        if let Some((index, _)) = &document.member {
            let mut pack = scan::open_pack(bytes).map_err(unreadable)?;
            bytes = scan::read_member(&mut pack, *index).map_err(unreadable)?;
        }
        if is_nbt(document.kind) {
            bytes = scan::unpack(&bytes)?.1.into_owned();
        }
        Ok(Some(bytes))
    }
}

/// Whether a text's words may be anything's name, as a copy asks it.
fn is_loose(site: &Site) -> bool {
    matches!(site.role, Role::Loose | Role::Kept)
}
