//! A Java class file, as far as the text in its code needs it: its constants,
//! its fields and methods with their code, how calls that are linked at run
//! time are made, and the annotations that say what a class is for.
//!
//! Jars come from anywhere. A file that is not what the format says is no
//! class at all, and no number in one makes room for more than it brings.

use std::borrow::Cow;

use simd_cesu8::mutf8;

const MAGIC: [u8; 4] = [0xCA, 0xFE, 0xBA, 0xBE];
/// Annotations within annotations; real ones go two or three deep.
const MAX_NESTED: usize = 8;

pub const ACC_STATIC: u16 = 0x0008;

#[derive(Clone)]
struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Reader { data, at: 0 }
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let bytes = self.data.get(self.at..self.at.checked_add(len)?)?;
        self.at += len;
        Some(bytes)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|bytes| bytes[0])
    }

    fn u16(&mut self) -> Option<u16> {
        self.take(2)
            .map(|bytes| u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&mut self) -> Option<usize> {
        let bytes: [u8; 4] = self.take(4)?.try_into().ok()?;
        usize::try_from(u32::from_be_bytes(bytes)).ok()
    }
}

/// One constant, by where it is or by the places it points to.
#[derive(Clone, Copy)]
enum Constant {
    Other,
    Utf8 { start: u32, len: u16 },
    String(u16),
    Class(u16),
    Member(u16, u16),
    NameAndType(u16, u16),
    Handle(u8, u16),
    MethodType(u16),
    Dynamic(u16, u16),
}

/// The constants of a class.
pub struct Pool<'a> {
    data: &'a [u8],
    constants: Vec<Constant>,
}

/// A field or a method, as code names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Member<'a> {
    pub owner: &'a str,
    pub name: &'a str,
    pub desc: &'a str,
}

impl<'a> Pool<'a> {
    fn read(reader: &mut Reader<'a>) -> Option<Self> {
        let count = usize::from(reader.u16()?);
        let mut constants = vec![Constant::Other];
        while constants.len() < count {
            let constant = match reader.u8()? {
                1 => {
                    let len = reader.u16()?;
                    let start = u32::try_from(reader.at).ok()?;
                    reader.take(usize::from(len))?;
                    Constant::Utf8 { start, len }
                }
                3 | 4 => {
                    reader.take(4)?;
                    Constant::Other
                }
                5 | 6 => {
                    reader.take(8)?;
                    // A long or a double takes two places.
                    constants.push(Constant::Other);
                    Constant::Other
                }
                7 => Constant::Class(reader.u16()?),
                8 => Constant::String(reader.u16()?),
                9..=11 => Constant::Member(reader.u16()?, reader.u16()?),
                12 => Constant::NameAndType(reader.u16()?, reader.u16()?),
                15 => Constant::Handle(reader.u8()?, reader.u16()?),
                16 => Constant::MethodType(reader.u16()?),
                19 | 20 => {
                    reader.take(2)?;
                    Constant::Other
                }
                17 | 18 => Constant::Dynamic(reader.u16()?, reader.u16()?),
                _ => return None,
            };
            constants.push(constant);
        }
        Some(Pool {
            data: reader.data,
            constants,
        })
    }

    fn get(&self, at: u16) -> Constant {
        let constant = self.constants.get(usize::from(at)).copied();
        constant.unwrap_or(Constant::Other)
    }

    fn utf8(&self, at: u16) -> Option<&'a [u8]> {
        match self.get(at) {
            Constant::Utf8 { start, len } => {
                let start = start as usize;
                self.data.get(start..start + usize::from(len))
            }
            _ => None,
        }
    }

    /// A name or a descriptor; empty for what can't be one.
    pub fn name(&self, at: u16) -> &'a str {
        let bytes = self.utf8(at).unwrap_or_default();
        std::str::from_utf8(bytes).unwrap_or_default()
    }

    pub fn class(&self, at: u16) -> &'a str {
        match self.get(at) {
            Constant::Class(name) => self.name(name),
            _ => "",
        }
    }

    /// Every class it names; an array by its descriptor.
    pub fn classes(&self) -> impl Iterator<Item = &'a str> {
        self.constants
            .iter()
            .filter_map(|constant| match *constant {
                Constant::Class(name) => Some(self.name(name)),
                _ => None,
            })
    }

    /// A text written in the source. One that is no text, but bytes somebody
    /// keeps in a string, is none.
    pub fn text(&self, at: u16) -> Option<Cow<'a, str>> {
        match self.get(at) {
            Constant::String(text) => mutf8::decode(self.utf8(text)?).ok(),
            _ => None,
        }
    }

    pub fn member(&self, at: u16) -> Option<Member<'a>> {
        let Constant::Member(owner, member) = self.get(at) else {
            return None;
        };
        let (name, desc) = self.name_and_type(member)?;
        let owner = self.class(owner);
        Some(Member { owner, name, desc })
    }

    fn name_and_type(&self, at: u16) -> Option<(&'a str, &'a str)> {
        match self.get(at) {
            Constant::NameAndType(name, desc) => Some((self.name(name), self.name(desc))),
            _ => None,
        }
    }

    /// A method somebody holds on to, with whether a call needs an object.
    pub fn handle(&self, at: u16) -> Option<(Member<'a>, bool)> {
        const INVOKE_STATIC: u8 = 6;
        const NEW_INVOKE_SPECIAL: u8 = 8;
        match self.get(at) {
            Constant::Handle(kind, member) => {
                let of_object = !matches!(kind, INVOKE_STATIC | NEW_INVOKE_SPECIAL);
                Some((self.member(member)?, of_object))
            }
            _ => None,
        }
    }

    /// The descriptor a function is called with.
    pub fn method_type(&self, at: u16) -> &'a str {
        match self.get(at) {
            Constant::MethodType(desc) => self.name(desc),
            _ => "",
        }
    }

    /// A call linked at run time: which of [`ClassFile::links`] makes it, its
    /// name and its descriptor.
    pub fn dynamic(&self, at: u16) -> Option<(u16, &'a str, &'a str)> {
        match self.get(at) {
            Constant::Dynamic(link, member) => {
                let (name, desc) = self.name_and_type(member)?;
                Some((link, name, desc))
            }
            _ => None,
        }
    }
}

pub struct Method<'a> {
    pub access: u16,
    pub name: &'a str,
    pub desc: &'a str,
    pub code: Option<Code<'a>>,
}

pub struct Code<'a> {
    pub stack: u16,
    pub locals: u16,
    pub bytes: &'a [u8],
    pub handlers: Vec<Handler>,
}

/// Where the code goes on when something between two places fails.
#[derive(Debug, Clone, Copy)]
pub struct Handler {
    pub start: u16,
    pub end: u16,
    pub target: u16,
}

/// How a call is linked: the method that does it and what it is told.
pub struct Link<'a> {
    pub method: u16,
    args: &'a [u8],
}

impl Link<'_> {
    pub fn arg(&self, index: usize) -> Option<u16> {
        let bytes = self.args.get(index * 2..index * 2 + 2)?;
        Some(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    pub fn args(&self) -> impl Iterator<Item = u16> {
        self.args
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&bytes| u16::from_be_bytes(bytes))
    }
}

/// A value of an annotation.
#[derive(Debug, Clone, PartialEq)]
pub enum Value<'a> {
    Text(Cow<'a, str>),
    /// The descriptor of a class.
    Class(&'a str),
    List(Vec<Value<'a>>),
    Other,
}

impl<'a> Value<'a> {
    /// The value itself, or each of a list.
    pub fn each(&self) -> impl Iterator<Item = &Value<'a>> {
        match self {
            Value::List(values) => values.as_slice(),
            value => std::slice::from_ref(value),
        }
        .iter()
    }
}

pub struct Annotation<'a> {
    pub desc: &'a str,
    pub values: Vec<(&'a str, Value<'a>)>,
}

pub struct ClassFile<'a> {
    pub pool: Pool<'a>,
    pub name: &'a str,
    /// Empty for `java/lang/Object`.
    pub superclass: &'a str,
    pub interfaces: Vec<&'a str>,
    /// Their names.
    pub fields: Vec<&'a str>,
    pub methods: Vec<Method<'a>>,
    pub links: Vec<Link<'a>>,
    /// Those of the class that `wanted` asked for.
    pub annotations: Vec<Annotation<'a>>,
}

impl<'a> ClassFile<'a> {
    /// The class in `data`, or `None` for anything that is not one from its
    /// first byte to its last.
    pub fn read(data: &'a [u8], wanted: impl Fn(&str) -> bool) -> Option<Self> {
        let mut reader = Reader::new(data);
        if reader.take(4)? != MAGIC {
            return None;
        }
        reader.take(4)?; // the version
        let pool = Pool::read(&mut reader)?;
        reader.take(2)?; // what it is: public, an interface, an enum
        let name = pool.class(reader.u16()?);
        if name.is_empty() {
            return None;
        }
        let superclass = pool.class(reader.u16()?);
        let mut interfaces = Vec::new();
        for _ in 0..reader.u16()? {
            interfaces.push(pool.class(reader.u16()?));
        }
        let mut fields = Vec::new();
        for _ in 0..reader.u16()? {
            reader.take(2)?;
            fields.push(pool.name(reader.u16()?));
            reader.take(2)?;
            attributes(&mut reader, &pool, |_, _| Some(()))?;
        }
        let mut methods = Vec::new();
        for _ in 0..reader.u16()? {
            let access = reader.u16()?;
            let (name, desc) = (pool.name(reader.u16()?), pool.name(reader.u16()?));
            let mut code = None;
            attributes(&mut reader, &pool, |kind, value| {
                if kind == "Code" {
                    code = Some(Code::read(value)?);
                }
                Some(())
            })?;
            methods.push(Method {
                access,
                name,
                desc,
                code,
            });
        }
        let mut links = Vec::new();
        let mut annotations = Vec::new();
        attributes(&mut reader, &pool, |kind, mut value| {
            match kind {
                "BootstrapMethods" => {
                    for _ in 0..value.u16()? {
                        let method = value.u16()?;
                        let count = usize::from(value.u16()?);
                        let args = value.take(count * 2)?;
                        links.push(Link { method, args });
                    }
                }
                "RuntimeVisibleAnnotations" | "RuntimeInvisibleAnnotations" => {
                    for _ in 0..value.u16()? {
                        let found = annotation(&mut value, &pool, &wanted, MAX_NESTED)?;
                        annotations.extend(found);
                    }
                }
                _ => {}
            }
            Some(())
        })?;
        Some(ClassFile {
            pool,
            name,
            superclass,
            interfaces,
            fields,
            methods,
            links,
            annotations,
        })
    }
}

/// Shows `each` attribute, by its name, and passes them.
fn attributes<'a>(
    reader: &mut Reader<'a>,
    pool: &Pool<'a>,
    mut each: impl FnMut(&'a str, Reader<'a>) -> Option<()>,
) -> Option<()> {
    for _ in 0..reader.u16()? {
        let name = pool.name(reader.u16()?);
        let len = reader.u32()?;
        each(name, Reader::new(reader.take(len)?))?;
    }
    Some(())
}

impl<'a> Code<'a> {
    fn read(mut reader: Reader<'a>) -> Option<Self> {
        let (stack, locals) = (reader.u16()?, reader.u16()?);
        let len = reader.u32()?;
        if len > usize::from(u16::MAX) {
            return None;
        }
        let bytes = reader.take(len)?;
        let mut handlers = Vec::new();
        for _ in 0..reader.u16()? {
            let (start, end, target) = (reader.u16()?, reader.u16()?, reader.u16()?);
            reader.take(2)?;
            handlers.push(Handler { start, end, target });
        }
        Some(Code {
            stack,
            locals,
            bytes,
            handlers,
        })
    }
}

/// The next annotation, passed whether `wanted` or not.
fn annotation<'a>(
    reader: &mut Reader<'a>,
    pool: &Pool<'a>,
    wanted: &dyn Fn(&str) -> bool,
    nested: usize,
) -> Option<Option<Annotation<'a>>> {
    let desc = pool.name(reader.u16()?);
    let keep = wanted(desc);
    let mut values = Vec::new();
    for _ in 0..reader.u16()? {
        let name = pool.name(reader.u16()?);
        let value = element(reader, pool, keep, nested)?;
        if keep {
            values.push((name, value));
        }
    }
    Some(keep.then_some(Annotation { desc, values }))
}

fn element<'a>(
    reader: &mut Reader<'a>,
    pool: &Pool<'a>,
    keep: bool,
    nested: usize,
) -> Option<Value<'a>> {
    let nested = nested.checked_sub(1)?;
    Some(match reader.u8()? {
        b's' => {
            let at = reader.u16()?;
            let text = || mutf8::decode(pool.utf8(at)?).ok();
            match keep.then(text).flatten() {
                Some(text) => Value::Text(text),
                None => Value::Other,
            }
        }
        b'c' => Value::Class(pool.name(reader.u16()?)),
        b'e' => {
            reader.take(4)?;
            Value::Other
        }
        b'@' => {
            annotation(reader, pool, &|_| false, nested)?;
            Value::Other
        }
        b'[' => {
            let mut values = Vec::new();
            for _ in 0..reader.u16()? {
                let value = element(reader, pool, keep, nested)?;
                if keep {
                    values.push(value);
                }
            }
            Value::List(values)
        }
        _ => {
            reader.take(2)?;
            Value::Other
        }
    })
}

#[cfg(test)]
mod tests;
