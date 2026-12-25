//! The documents a save nests in each other — NBT, the commands and JSON its
//! strings hold, the SNBT inside those — and replacing one string in any of
//! them without touching a byte around it.

use std::collections::BTreeMap;
use std::ops::Range;

use super::nbt::{self, Tag};
use crate::structured::datapack::command::SourceMap;
use crate::structured::datapack::node::Node;
use crate::structured::datapack::value::{Kind, Parse, Value};

/// A piece of text: where it starts in its own document, and where that
/// document lies in the one around it.
#[derive(Clone, Copy)]
pub(super) struct Text<'a> {
    pub text: &'a str,
    pub at: usize,
    pub map: SourceMap<'a>,
}

impl<'a> Text<'a> {
    pub fn whole(text: &'a str) -> Self {
        Text {
            text,
            at: 0,
            map: SourceMap::Direct(0),
        }
    }

    pub fn slice(self, range: Range<usize>) -> Self {
        Text {
            text: &self.text[range.clone()],
            at: self.at + range.start,
            map: self.map,
        }
    }

    pub fn trim(self) -> Self {
        let text = self.text.trim_ascii_end();
        let start = text.len() - text.trim_ascii_start().len();
        self.slice(start..text.len())
    }

    pub fn value(self, value: Value<'a>) -> At<'a> {
        At {
            value,
            map: self.map,
        }
    }
}

/// A JSON or SNBT value of a text document.
#[derive(Clone, Copy)]
pub(super) struct At<'a> {
    pub value: Value<'a>,
    pub map: SourceMap<'a>,
}

impl At<'_> {
    /// Where it lies in the outermost document; `None` when a line of it goes
    /// on in the next.
    fn span(self) -> Option<Range<usize>> {
        let (mut range, mut map) = (self.value.range(), self.map);
        loop {
            match map {
                SourceMap::Direct(base) => return Some(base + range.start..base + range.end),
                SourceMap::Nested(layer) => (range, _, map) = layer.up(range, ""),
                SourceMap::Continued(_) => return None,
            }
        }
    }
}

impl Node for At<'_> {
    fn kind(self) -> Kind {
        self.value.kind
    }

    fn start(self) -> usize {
        self.value.start
    }

    fn string(&self) -> Parse<Option<std::borrow::Cow<'_, str>>> {
        self.value.string()
    }

    fn is_true(self) -> bool {
        self.value.is_true()
    }

    fn literal(&self) -> &str {
        self.value.raw()
    }

    fn number(self) -> Option<i64> {
        Node::number(self.value)
    }

    fn members(self, visit: &mut dyn FnMut(&str, Self) -> Parse<()>) -> Parse<()> {
        let map = self.map;
        Node::members(self.value, &mut |key, value| visit(key, At { value, map }))
    }

    fn items(self, visit: &mut dyn FnMut(Self) -> Parse<()>) -> Parse<()> {
        let map = self.map;
        Node::items(self.value, &mut |value| visit(At { value, map }))
    }

    fn fields<const N: usize>(self, names: [&str; N]) -> Parse<[Option<Self>; N]> {
        let map = self.map;
        Ok(self
            .value
            .fields(names)?
            .map(|field| field.map(|value| At { value, map })))
    }
}

/// What changes in one document, gathered in any order.
#[derive(Default)]
struct Changes {
    /// New bytes for a range. An empty range is a place between two bytes.
    edits: Vec<(Range<usize>, Vec<u8>)>,
    /// Ranges that get what another one has, with whatever changes in that.
    moves: Vec<(Range<usize>, Range<usize>)>,
}

/// A string of the outermost NBT whose text holds edits.
struct Opened {
    range: Range<usize>,
    text: String,
    changes: Changes,
}

/// Replacements gathered while a document is read, in any order.
#[derive(Default)]
pub(super) struct Edits {
    /// In the text document being read.
    text: Changes,
    /// In the NBT document: whole strings and elements of lists.
    nbt: Changes,
    /// Strings of the NBT document that hold a text document, by offset: a
    /// component's text and the command it runs are read in turn.
    opened: BTreeMap<usize, Opened>,
    /// Lists of the NBT document that grow: how long each was, by offset, and
    /// how many elements it gets.
    grown: BTreeMap<usize, (usize, usize)>,
    /// A replacement had no valid spelling where it had to go.
    pub refused: bool,
}

/// How much was gathered, to drop what a broken document added.
pub(super) struct Mark([usize; 4]);

impl Edits {
    pub fn mark(&self) -> Mark {
        Mark([
            self.text.edits.len(),
            self.text.moves.len(),
            self.nbt.edits.len(),
            self.nbt.moves.len(),
        ])
    }

    pub fn back_to(&mut self, Mark([edits, moves, nbt_edits, nbt_moves]): Mark) {
        self.text.edits.truncate(edits);
        self.text.moves.truncate(moves);
        self.nbt.edits.truncate(nbt_edits);
        self.nbt.moves.truncate(nbt_moves);
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.nbt.is_empty() && self.opened.is_empty()
    }

    /// Put `text` in `range` of a text document, escaped for every string
    /// around it.
    pub fn put(&mut self, mut range: Range<usize>, mut text: String, mut map: SourceMap<'_>) {
        loop {
            match map {
                SourceMap::Direct(base) => {
                    let range = base + range.start..base + range.end;
                    self.text.edits.push((range, text.into_bytes()));
                    return;
                }
                SourceMap::Nested(layer) => (range, text, map) = layer.up(range, &text),
                SourceMap::Continued(pieces) => {
                    // The first line it touches gets the text, the rest of
                    // them lose their part of what was there. The last line
                    // keeps a character when that was all of it: at the end
                    // of a file the game takes an empty one for none.
                    let last = pieces.last().map(|piece| piece.logical.clone());
                    let last = last.filter(|last| {
                        range.start < last.start && last.start < last.end && last.end == range.end
                    });
                    let end = last.as_ref().and_then(|_| text.char_indices().next_back());
                    let mut end = end.map(|(at, _)| text.split_off(at));
                    for piece in pieces {
                        let from = range.start.max(piece.logical.start);
                        let to = range.end.min(piece.logical.end);
                        if from < to {
                            let mut text = std::mem::take(&mut text);
                            if last.as_ref() == Some(&piece.logical) {
                                text.extend(end.take());
                            }
                            let at = piece.original;
                            let place =
                                at + from - piece.logical.start..at + to - piece.logical.start;
                            self.text.edits.push((place, text.into_bytes()));
                        }
                    }
                    return;
                }
            }
        }
    }

    /// The text document `source` with what was gathered for it.
    pub fn write_text(self, source: &str) -> Option<String> {
        (!self.text.is_empty()).then(|| self.text.write_text(source))
    }

    /// The NBT document `source` with what was gathered for it; an error when
    /// a string outgrew what NBT can hold.
    pub fn write_nbt(mut self, source: &[u8]) -> Result<Option<Vec<u8>>, &'static str> {
        for opened in std::mem::take(&mut self.opened).into_values() {
            let text = opened.changes.write_text(&opened.text);
            let string = nbt::encoded_string(&text)?;
            self.nbt.edits.push((opened.range, string));
        }
        for (start, (length, more)) in std::mem::take(&mut self.grown) {
            let length = i32::try_from(length + more).map_err(|_| "a list grew too long")?;
            // After the type of its elements.
            let range = start + 1..start + 5;
            let length = length.to_be_bytes().to_vec();
            self.nbt.edits.push((range, length));
        }
        if self.nbt.is_empty() {
            return Ok(None);
        }
        let output = self.nbt.write(source)?;
        Tag::root(&output)?;
        Ok(Some(output))
    }
}

impl Changes {
    fn is_empty(&self) -> bool {
        self.edits.is_empty() && self.moves.is_empty()
    }

    fn write(mut self, source: &[u8]) -> Result<Vec<u8>, &'static str> {
        // What goes between two bytes goes before what replaces the next.
        self.edits
            .sort_by_key(|(range, _)| (range.start, range.end));
        self.moves.sort_by_key(|(slot, _)| slot.start);
        let mut output = Vec::with_capacity(source.len() + 64 * self.edits.len());
        self.copy(source, 0..source.len(), &mut output, 0)?;
        Ok(output)
    }

    fn write_text(self, source: &str) -> String {
        // Only whole characters are replaced and moved.
        self.write(source.as_bytes())
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .unwrap_or_else(|| source.to_owned())
    }

    /// `range` of `source` with everything that changes in it. A range that
    /// is moved is copied where it goes, so its own move is not looked at.
    fn copy(
        &self,
        source: &[u8],
        range: Range<usize>,
        output: &mut Vec<u8>,
        depth: usize,
    ) -> Result<(), &'static str> {
        if depth > MAX_MOVES {
            return Err("moves inside of moves");
        }
        let moved = depth > 0;
        let first = self
            .edits
            .partition_point(|(edit, _)| edit.start < range.start);
        let mut edits = self.edits[first..]
            .iter()
            .take_while(|(edit, _)| edit.start < range.end)
            // What goes in front of it belongs to the place, not to it.
            .skip_while(|(edit, _)| moved && edit.is_empty() && edit.start == range.start)
            .peekable();
        let first = self
            .moves
            .partition_point(|(slot, _)| slot.start < range.start);
        let mut moves = self.moves[first..]
            .iter()
            .take_while(|(slot, _)| slot.end <= range.end)
            .filter(|(slot, _)| !(moved && *slot == range))
            .peekable();
        let mut at = range.start;
        loop {
            let edit = edits.peek().map(|(edit, _)| edit.clone());
            let slot = moves.peek().map(|(slot, _)| slot.start);
            let before_slot = |edit: &Range<usize>| {
                slot.is_none_or(|slot| edit.start < slot || (edit.start == slot && edit.is_empty()))
            };
            if edit.as_ref().is_some_and(before_slot) {
                let (edit, new) = edits.next().expect("one was there");
                if edit.start < at {
                    return Err("two replacements overlap");
                }
                output.extend_from_slice(&source[at..edit.start]);
                output.extend_from_slice(new);
                at = edit.end;
            } else if let Some((slot, from)) = moves.next() {
                if slot.start < at {
                    continue;
                }
                output.extend_from_slice(&source[at..slot.start]);
                self.copy(source, from.clone(), output, depth + 1)?;
                at = slot.end;
                // What changes in what was here is written where that went.
                while edits.next_if(|(edit, _)| edit.start < at).is_some() {}
            } else {
                break;
            }
        }
        output.extend_from_slice(&source[at..range.end]);
        Ok(())
    }
}

/// Components in the hover text of components, and so on.
const MAX_MOVES: usize = 64;

/// A node of a save: its string can be replaced where it lies, or read as a
/// document of its own.
pub(super) trait Located: Node {
    /// `escapes`: whether the reader of this string knows `\n`, as JSON's and
    /// SNBT's since Java 1.21.5 do.
    fn replace(self, edits: &mut Edits, text: &str, escapes: bool);

    /// Put what stands at `from` here, both elements of one list.
    fn take_place(self, edits: &mut Edits, from: Self);

    /// Put a string of its own after this element of `list`.
    fn add_after(self, edits: &mut Edits, list: Self, text: &str, escapes: bool);

    /// Have a dialog show `text` for this option, which a command goes on
    /// getting. `alone`: it is all there is of the option.
    fn show_as(self, edits: &mut Edits, text: &str, alone: bool);

    /// Read the string's text; `false` when it isn't one that can be mapped.
    fn open<V: HasEdits>(
        self,
        visitor: &mut V,
        read: &mut dyn FnMut(&mut V, Text<'_>) -> Parse<()>,
    ) -> Parse<bool>;
}

pub(super) trait HasEdits {
    fn edits(&mut self) -> &mut Edits;
}

impl Located for Tag<'_> {
    fn replace(self, edits: &mut Edits, text: &str, _: bool) {
        match nbt::encoded_string(text) {
            Ok(bytes) => edits.nbt.edits.push((self.range(), bytes)),
            Err(_) => edits.refused = true,
        }
    }

    fn take_place(self, edits: &mut Edits, from: Self) {
        edits.nbt.moves.push((self.range(), from.range()));
    }

    fn add_after(self, edits: &mut Edits, list: Self, text: &str, _: bool) {
        let element = nbt::encoded_string(text).ok().and_then(|text| {
            Some(match self.ty {
                nbt::STRING => text,
                // Among compounds a string is one with no name.
                nbt::COMPOUND => [&[nbt::STRING, 0, 0], text.as_slice(), &[0]].concat(),
                _ => return None,
            })
        });
        match element {
            Some(element) => {
                let end = self.range().end;
                edits.nbt.edits.push((end..end, element));
                let length = list.list().count();
                edits.grown.entry(list.start).or_insert((length, 0)).1 += 1;
            }
            None => edits.refused = true,
        }
    }

    fn show_as(self, edits: &mut Edits, _: &str, _: bool) {
        edits.refused = true;
    }

    fn open<V: HasEdits>(
        self,
        visitor: &mut V,
        read: &mut dyn FnMut(&mut V, Text<'_>) -> Parse<()>,
    ) -> Parse<bool> {
        let Some(text) = Tag::string(self) else {
            return Ok(false);
        };
        let edits = visitor.edits();
        let before = edits.opened.remove(&self.start);
        let before = before.map(|opened| opened.changes);
        let outer = std::mem::replace(&mut edits.text, before.unwrap_or_default());
        let result = read(visitor, Text::whole(&text));
        let edits = visitor.edits();
        let inner = std::mem::replace(&mut edits.text, outer);
        if !inner.is_empty() {
            edits.opened.insert(
                self.start,
                Opened {
                    range: self.range(),
                    text: text.into_owned(),
                    changes: inner,
                },
            );
        }
        result.map(|()| true)
    }
}

impl Located for At<'_> {
    fn replace(self, edits: &mut Edits, text: &str, escapes: bool) {
        let mut token = String::with_capacity(text.len() + 2);
        if escapes {
            let last = self.value.write_head(&mut token, text);
            token.push(last);
        } else if self.value.is_snbt() && text.contains(char::is_control) {
            edits.refused = true;
            return;
        } else {
            self.value.write_token(&mut token, text);
        }
        edits.put(self.value.range(), token, self.map);
    }

    fn take_place(self, edits: &mut Edits, from: Self) {
        match (self.span(), from.span()) {
            (Some(slot), Some(from)) => edits.text.moves.push((slot, from)),
            _ => edits.refused = true,
        }
    }

    fn add_after(self, edits: &mut Edits, _: Self, text: &str, escapes: bool) {
        let unspelled = !escapes && self.value.is_snbt() && text.contains(char::is_control);
        if unspelled || self.span().is_none() {
            edits.refused = true;
            return;
        }
        let mut element = String::from(",");
        self.value.write_beside(&mut element, text);
        let end = self.value.range().end;
        edits.put(end..end, element, self.map);
    }

    fn show_as(self, edits: &mut Edits, text: &str, alone: bool) {
        let range = self.value.range();
        let mut shown = String::from(r#","display":"#);
        self.value.write_beside(&mut shown, text);
        if alone {
            edits.put(range.start..range.start, r#"{"id":"#.to_owned(), self.map);
            shown.push('}');
        }
        edits.put(range.end..range.end, shown, self.map);
    }

    fn open<V: HasEdits>(
        self,
        visitor: &mut V,
        read: &mut dyn FnMut(&mut V, Text<'_>) -> Parse<()>,
    ) -> Parse<bool> {
        let Some(layer) = self.value.layer(self.map) else {
            return Ok(false);
        };
        let document = Text {
            text: &layer.text,
            at: 0,
            map: SourceMap::Nested(&layer),
        };
        read(visitor, document).map(|()| true)
    }
}
