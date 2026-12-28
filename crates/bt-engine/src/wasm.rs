//! Just enough of the WASM format to find a custom section.

const HEADER: usize = 8;
const CUSTOM: u8 = 0;

/// Reads a LEB128 number and returns it with the bytes after it.
fn number(bytes: &[u8]) -> Option<(usize, &[u8])> {
    let mut value = 0u64;
    for (i, byte) in bytes.iter().enumerate().take(5) {
        value |= u64::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            return Some((usize::try_from(value).ok()?, &bytes[i + 1..]));
        }
    }
    None
}

/// Contents of the first custom section called `name`.
pub fn custom_section<'a>(wasm: &'a [u8], name: &str) -> Option<&'a [u8]> {
    let mut rest = wasm.get(HEADER..)?;
    while let Some((kind, after)) = rest.split_first() {
        let (length, after) = number(after)?;
        let section = after.get(..length)?;
        rest = &after[length..];
        if *kind == CUSTOM {
            let (length, after) = number(section)?;
            if after.get(..length)? == name.as_bytes() {
                return after.get(length..);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::custom_section;

    #[test]
    fn finds_a_section_by_name() {
        let wasm = b"\0asm\x01\0\0\0\x01\x01\0\0\x03\x01ax\0\x04\x01byz";
        assert_eq!(custom_section(wasm, "a"), Some(&b"x"[..]));
        assert_eq!(custom_section(wasm, "b"), Some(&b"yz"[..]));
        assert_eq!(custom_section(wasm, "c"), None);
    }

    #[test]
    fn damaged_files_have_no_sections() {
        for wasm in [
            &b""[..],
            b"\0asm\x01\0\0\0\0\xff",
            b"\0asm\x01\0\0\0\0\x09\x01a",
        ] {
            assert_eq!(custom_section(wasm, "a"), None);
        }
    }
}
