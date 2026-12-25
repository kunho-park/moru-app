//! The JVM's instructions, as far as following a text through them goes: how
//! long each is, what it does to the stack when it moves no reference, and
//! where the code goes on after it.

pub const ACONST_NULL: u8 = 1;
pub const BIPUSH: u8 = 16;
pub const SIPUSH: u8 = 17;
pub const LDC: u8 = 18;
pub const LDC_W: u8 = 19;
pub const ILOAD: u8 = 21;
pub const LLOAD: u8 = 22;
pub const DLOAD: u8 = 24;
pub const ALOAD: u8 = 25;
pub const ALOAD_0: u8 = 42;
pub const ALOAD_3: u8 = 45;
pub const AALOAD: u8 = 50;
pub const ISTORE: u8 = 54;
pub const ASTORE: u8 = 58;
pub const ISTORE_0: u8 = 59;
pub const ASTORE_3: u8 = 78;
pub const AASTORE: u8 = 83;
pub const DUP: u8 = 89;
pub const DUP_X1: u8 = 90;
pub const DUP_X2: u8 = 91;
pub const DUP2: u8 = 92;
pub const DUP2_X1: u8 = 93;
pub const DUP2_X2: u8 = 94;
pub const SWAP: u8 = 95;
pub const IINC: u8 = 132;
pub const IFEQ: u8 = 153;
pub const IF_ACMPNE: u8 = 166;
pub const GOTO: u8 = 167;
pub const JSR: u8 = 168;
pub const RET: u8 = 169;
pub const TABLESWITCH: u8 = 170;
pub const LOOKUPSWITCH: u8 = 171;
pub const IRETURN: u8 = 172;
pub const ARETURN: u8 = 176;
pub const RETURN: u8 = 177;
pub const GETSTATIC: u8 = 178;
pub const PUTSTATIC: u8 = 179;
pub const GETFIELD: u8 = 180;
pub const PUTFIELD: u8 = 181;
pub const INVOKEVIRTUAL: u8 = 182;
pub const INVOKESTATIC: u8 = 184;
pub const INVOKEINTERFACE: u8 = 185;
pub const INVOKEDYNAMIC: u8 = 186;
pub const NEW: u8 = 187;
pub const ANEWARRAY: u8 = 189;
pub const ATHROW: u8 = 191;
pub const CHECKCAST: u8 = 192;
pub const WIDE: u8 = 196;
pub const MULTIANEWARRAY: u8 = 197;
pub const IFNULL: u8 = 198;
pub const IFNONNULL: u8 = 199;
pub const GOTO_W: u8 = 200;
pub const JSR_W: u8 = 201;

pub fn u16_at(code: &[u8], at: usize) -> Option<usize> {
    let bytes = code.get(at..at + 2)?;
    Some(usize::from(u16::from_be_bytes([bytes[0], bytes[1]])))
}

fn i32_at(code: &[u8], at: usize) -> Option<i32> {
    let bytes = code.get(at..at + 4)?;
    Some(i32::from_be_bytes(bytes.try_into().ok()?))
}

/// The place a jump at `at` goes to.
fn jump(at: usize, offset: i32) -> Option<usize> {
    usize::try_from(i64::try_from(at).ok()? + i64::from(offset)).ok()
}

/// How many bytes the instruction at `at` takes, `None` for what is none or
/// one that Java stopped writing long ago (`jsr`, `ret`).
pub fn length(code: &[u8], at: usize) -> Option<usize> {
    let length = match *code.get(at)? {
        BIPUSH | LDC | ILOAD..=ALOAD | ISTORE..=ASTORE | 188 => 2,
        SIPUSH
        | LDC_W
        | 20
        | IINC
        | IFEQ..=GOTO
        | GETSTATIC..=INVOKESTATIC
        | NEW
        | ANEWARRAY
        | CHECKCAST
        | 193
        | IFNULL
        | IFNONNULL => 3,
        MULTIANEWARRAY => 4,
        INVOKEINTERFACE | INVOKEDYNAMIC | GOTO_W => 5,
        WIDE if *code.get(at + 1)? == IINC => 6,
        WIDE => 4,
        TABLESWITCH => {
            let table = at / 4 * 4 + 4;
            let (low, high) = (i32_at(code, table + 4)?, i32_at(code, table + 8)?);
            let count = usize::try_from(i64::from(high) - i64::from(low) + 1).ok()?;
            table + 12 + count.checked_mul(4)? - at
        }
        LOOKUPSWITCH => {
            let table = at / 4 * 4 + 4;
            let count = usize::try_from(i32_at(code, table + 4)?).ok()?;
            table + 8 + count.checked_mul(8)? - at
        }
        JSR | RET | JSR_W | 202.. => return None,
        _ => 1,
    };
    (at + length <= code.len()).then_some(length)
}

/// Shows `each` place the instruction at `at` may jump to. Whether the code
/// can also go on right after it.
pub fn jumps(code: &[u8], at: usize, mut each: impl FnMut(usize)) -> Option<bool> {
    let opcode = *code.get(at)?;
    match opcode {
        IFEQ..=GOTO | IFNULL | IFNONNULL => {
            let offset = u16_at(code, at + 1)? as u16 as i16;
            each(jump(at, i32::from(offset))?);
            Some(opcode != GOTO)
        }
        GOTO_W => {
            each(jump(at, i32_at(code, at + 1)?)?);
            Some(false)
        }
        TABLESWITCH | LOOKUPSWITCH => {
            let table = at / 4 * 4 + 4;
            let end = at + length(code, at)?;
            each(jump(at, i32_at(code, table)?)?);
            // Offsets one after another, or each behind the value it is for.
            let (first, step) = match opcode {
                TABLESWITCH => (table + 12, 4),
                _ => (table + 12, 8),
            };
            for place in (first..end).step_by(step) {
                each(jump(at, i32_at(code, place)?)?);
            }
            Some(false)
        }
        IRETURN..=RETURN | ATHROW => Some(false),
        _ => Some(true),
    }
}

/// How many places an instruction takes from the stack and leaves there, for
/// all that don't move a reference from one place to another.
pub fn effect(opcode: u8) -> (usize, usize) {
    match opcode {
        ACONST_NULL..=8 | 11..=13 | BIPUSH | SIPUSH => (0, 1),
        9 | 10 | 14 | 15 | 20 => (0, 2),
        ILOAD | 23 | 26..=29 | 34..=37 => (0, 1),
        LLOAD | DLOAD | 30..=33 | 38..=41 => (0, 2),
        // Out of an array: the array and the place in it.
        46 | 48 | 51..=53 => (2, 1),
        47 | 49 => (2, 2),
        ISTORE | 56 | 59..=62 | 67..=70 => (1, 0),
        55 | 57 | 63..=66 | 71..=74 => (2, 0),
        79 | 81 | 84..=86 => (3, 0),
        80 | 82 => (4, 0),
        87 => (1, 0),
        88 => (2, 0),
        // Sums and the like: int, long, float, double in turn.
        96..=115 if opcode.is_multiple_of(2) => (2, 1),
        96..=115 => (4, 2),
        116 | 118 => (1, 1),
        117 | 119 => (2, 2),
        120 | 122 | 124 | 126 | 128 | 130 => (2, 1),
        121 | 123 | 125 => (3, 2),
        127 | 129 | 131 => (4, 2),
        133 | 135 | 140 | 141 => (1, 2),
        134 | 139 | 145..=147 => (1, 1),
        136 | 137 | 142 | 144 | 149 | 150 => (2, 1),
        138 | 143 => (2, 2),
        148 | 151 | 152 => (4, 1),
        IFEQ..=158 | IFNULL | IFNONNULL | TABLESWITCH | LOOKUPSWITCH => (1, 0),
        159..=IF_ACMPNE => (2, 0),
        IRETURN | 174 | ATHROW | 194 | 195 => (1, 0),
        173 | 175 => (2, 0),
        188 | 190 | 193 => (1, 1),
        _ => (0, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_are_measured_with_their_padding() {
        // At 1: three bytes of padding, then default, low, high and two jumps.
        let mut code = vec![0, TABLESWITCH, 0, 0];
        for value in [20_i32, 5, 6, 10, 12] {
            code.extend(value.to_be_bytes());
        }
        assert_eq!(length(&code, 1), Some(code.len() - 1));
        let mut to = Vec::new();
        assert_eq!(jumps(&code, 1, |at| to.push(at)), Some(false));
        assert_eq!(to, [21, 11, 13]);

        let mut code = vec![LOOKUPSWITCH, 0, 0, 0];
        for value in [20_i32, 1, 77, 8] {
            code.extend(value.to_be_bytes());
        }
        assert_eq!(length(&code, 0), Some(code.len()));
        let mut to = Vec::new();
        jumps(&code, 0, |at| to.push(at));
        assert_eq!(to, [20, 8]);
    }

    /// Numbers in a file from anywhere: none may make a length that does not
    /// fit, or a jump before the first byte.
    #[test]
    fn nonsense_is_no_instruction() {
        let mut code = vec![TABLESWITCH, 0, 0, 0];
        for value in [0, i32::MIN, i32::MAX] {
            code.extend(value.to_be_bytes());
        }
        assert_eq!(length(&code, 0), None);
        let mut code = vec![LOOKUPSWITCH, 0, 0, 0];
        code.extend([0_i32, -1].iter().flat_map(|value| value.to_be_bytes()));
        assert_eq!(length(&code, 0), None);
        assert_eq!(length(&[LDC], 0), None);
        assert_eq!(length(&[250], 0), None);
        assert_eq!(jumps(&[GOTO, 0xFF, 0xF0], 0, |_| {}), None);
    }
}
