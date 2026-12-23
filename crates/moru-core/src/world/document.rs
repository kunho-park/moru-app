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

/// A string of the outermost NBT whose text holds edits.
struct Opened {
    range: Range<usize>,
    text: String,
    edits: Vec<(Range<usize>, String)>,
}

/// Replacements gathered while a document is read, in any order.
#[derive(Default)]
pub(super) struct Edits {
    /// In the text document being read.
    text: Vec<(Range<usize>, String)>,
    /// Whole strings of the NBT document.
    nbt: Vec<(Range<usize>, Vec<u8>)>,
    /// Strings of the NBT document that hold a text document, by offset: a
    /// component's text and the command it runs are read in turn.
    opened: BTreeMap<usize, Opened>,
    /// A replacement had no valid spelling where it had to go.
    pub refused: bool,
}

/// How much was gathered, to drop what a broken document added.
pub(super) struct Mark(usize, usize);

impl Edits {
    pub fn mark(&self) -> Mark {
        Mark(self.text.len(), self.nbt.len())
    }

    pub fn back_to(&mut self, mark: Mark) {
        self.text.truncate(mark.0);
        self.nbt.truncate(mark.1);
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
                    self.text.push((base + range.start..base + range.end, text));
                    return;
                }
                SourceMap::Nested(layer) => (range, text, map) = layer.up(range, &text),
                SourceMap::Continued(pieces) => {
                    // The first line it touches gets the text, the rest of
                    // them lose their part of what was there.
                    for piece in pieces {
                        let start = range.start.max(piece.logical.start);
                        let end = range.end.min(piece.logical.end);
                        if start < end {
                            let at = piece.original;
                            let start = at + start - piece.logical.start;
                            let end = at + end - piece.logical.start;
                            self.text.push((start..end, std::mem::take(&mut text)));
                        }
                    }
                    return;
                }
            }
        }
    }

    /// The text document `source` with what was gathered for it.
    pub fn write_text(self, source: &str) -> Option<String> {
        (!self.text.is_empty()).then(|| spliced(source, self.text))
    }

    /// The NBT document `source` with what was gathered for it; an error when
    /// a string outgrew what NBT can hold.
    pub fn write_nbt(mut self, source: &[u8]) -> Result<Option<Vec<u8>>, &'static str> {
        for opened in std::mem::take(&mut self.opened).into_values() {
            let text = spliced(&opened.text, opened.edits);
            self.nbt.push((opened.range, nbt::encoded_string(&text)?));
        }
        if self.nbt.is_empty() {
            return Ok(None);
        }
        self.nbt.sort_by_key(|(range, _)| range.start);
        let mut output = Vec::with_capacity(source.len() + 64 * self.nbt.len());
        let mut at = 0;
        for (range, bytes) in self.nbt {
            if range.start < at {
                return Err("two replacements overlap");
            }
            output.extend_from_slice(&source[at..range.start]);
            output.extend_from_slice(&bytes);
            at = range.end;
        }
        output.extend_from_slice(&source[at..]);
        Tag::root(&output)?;
        Ok(Some(output))
    }
}

fn spliced(source: &str, mut edits: Vec<(Range<usize>, String)>) -> String {
    edits.sort_by_key(|(range, _)| range.start);
    let mut output = String::with_capacity(source.len() + 32 * edits.len());
    let mut at = 0;
    for (range, text) in edits {
        debug_assert!(range.start >= at, "two replacements overlap");
        output.push_str(&source[at..range.start]);
        output.push_str(&text);
        at = range.end;
    }
    output.push_str(&source[at..]);
    output
}

/// A node of a save: its string can be replaced where it lies, or read as a
/// document of its own.
pub(super) trait Located: Node {
    /// `escapes`: whether the reader of this string knows `\n`, as JSON's and
    /// SNBT's since Java 1.21.5 do.
    fn replace(self, edits: &mut Edits, text: &str, escapes: bool);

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
            Ok(bytes) => edits.nbt.push((self.range(), bytes)),
            Err(_) => edits.refused = true,
        }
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
        let before = edits.opened.remove(&self.start).map(|opened| opened.edits);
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
                    edits: inner,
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
