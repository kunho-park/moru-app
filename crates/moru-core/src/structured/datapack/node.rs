//! What reading a text component, an item or an entity takes, whether its
//! data is JSON or SNBT text or binary NBT.

use std::borrow::Cow;

use super::value::{Kind, Parse, Value};
use crate::world::nbt::{COMPOUND, LIST, STRING, Tag};

pub(crate) trait Node: Copy {
    fn kind(self) -> Kind;
    /// Where it starts in its document; siblings compare by it.
    fn start(self) -> usize;
    /// The text of a string this reader can decode.
    fn string(&self) -> Parse<Option<Cow<'_, str>>>;
    /// Whether a boolean, in any of its spellings, is set.
    fn is_true(self) -> bool;
    /// What a text document has for a number, a boolean or a macro's argument.
    fn literal(&self) -> &str {
        ""
    }
    /// A whole number, in any of its spellings.
    fn number(self) -> Option<i64>;
    /// Every member of an object, in document order.
    fn members(self, visit: &mut dyn FnMut(&str, Self) -> Parse<()>) -> Parse<()>;
    fn items(self, visit: &mut dyn FnMut(Self) -> Parse<()>) -> Parse<()>;
    /// [`Self::items`], each after what stands in the list for it.
    fn elements(self, visit: &mut dyn FnMut(Self, Self) -> Parse<()>) -> Parse<()> {
        self.items(&mut |item| visit(item, item))
    }
    fn fields<const N: usize>(self, names: [&str; N]) -> Parse<[Option<Self>; N]>;
}

impl<'a> Node for Value<'a> {
    fn kind(self) -> Kind {
        self.kind
    }

    fn start(self) -> usize {
        self.start
    }

    fn string(&self) -> Parse<Option<Cow<'_, str>>> {
        self.text()
    }

    fn is_true(self) -> bool {
        matches!(self.raw(), "true" | "1b" | "1B")
    }

    fn literal(&self) -> &str {
        self.raw()
    }

    fn number(self) -> Option<i64> {
        let raw = self.raw();
        let (sign, digits) = match raw.strip_prefix('-') {
            Some(digits) => (-1, digits),
            None => (1, raw),
        };
        let number = match digits.strip_prefix("0x") {
            Some(hex) => i64::from_str_radix(hex, 16).ok()?,
            None => {
                let digits = digits.trim_end_matches(|c: char| "bslBSL".contains(c));
                digits.parse::<f64>().ok()? as i64
            }
        };
        Some(sign * number)
    }

    fn members(self, visit: &mut dyn FnMut(&str, Self) -> Parse<()>) -> Parse<()> {
        Value::members(self, |key, value| visit(&key, value))
    }

    fn items(self, visit: &mut dyn FnMut(Self) -> Parse<()>) -> Parse<()> {
        Value::items(self, visit)
    }

    fn fields<const N: usize>(self, names: [&str; N]) -> Parse<[Option<Self>; N]> {
        Value::fields(self, names)
    }
}

impl Node for Tag<'_> {
    fn kind(self) -> Kind {
        match self.ty {
            STRING => Kind::String,
            LIST => Kind::List,
            COMPOUND => Kind::Object,
            _ => Kind::Other,
        }
    }

    fn start(self) -> usize {
        self.start
    }

    fn string(&self) -> Parse<Option<Cow<'_, str>>> {
        Ok(Tag::string(*self))
    }

    fn is_true(self) -> bool {
        Tag::is_true(self)
    }

    fn number(self) -> Option<i64> {
        Tag::number(self)
    }

    fn members(self, visit: &mut dyn FnMut(&str, Self) -> Parse<()>) -> Parse<()> {
        for (key, value) in self.compound() {
            // A name outside ASCII is never one the game knows.
            if let Ok(key) = std::str::from_utf8(key) {
                visit(key, value)?;
            }
        }
        Ok(())
    }

    fn items(self, visit: &mut dyn FnMut(Self) -> Parse<()>) -> Parse<()> {
        self.elements(&mut |_, item| visit(item))
    }

    fn elements(self, visit: &mut dyn FnMut(Self, Self) -> Parse<()>) -> Parse<()> {
        for item in self.list() {
            visit(item, item.unwrapped())?;
        }
        Ok(())
    }

    fn fields<const N: usize>(self, names: [&str; N]) -> Parse<[Option<Self>; N]> {
        let mut found = [None; N];
        for (key, value) in self.compound() {
            if let Some(index) = names.iter().position(|name| name.as_bytes() == key) {
                found[index] = Some(value);
            }
        }
        Ok(found)
    }
}
