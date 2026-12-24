//! Case folding and WTF-8 helpers. Names are stored as WTF-8 (UTF-8 that may contain encoded
//! unpaired surrogates) so that every NTFS name round-trips.

/// Length preserving case fold: folding never changes the UTF-8 length of a character, so byte
/// offsets in the folded and the original name are identical. Characters whose lower case form has
/// another length are left alone.
pub fn fold_char(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    let mut it = c.to_lowercase();
    match (it.next(), it.next()) {
        (Some(l), None) if l.len_utf8() == c.len_utf8() => l,
        _ => c,
    }
}

pub fn fold(s: &str) -> String {
    s.chars().map(fold_char).collect()
}

/// Folds WTF-8 bytes in place of a new buffer; invalid (surrogate) sequences are copied verbatim.
pub fn fold_wtf8(src: &[u8], out: &mut Vec<u8>) {
    if src.is_ascii() {
        out.extend(src.iter().map(|b| b.to_ascii_lowercase()));
        return;
    }
    let mut buf = [0u8; 4];
    for chunk in src.utf8_chunks() {
        for c in chunk.valid().chars() {
            out.extend_from_slice(fold_char(c).encode_utf8(&mut buf).as_bytes());
        }
        out.extend_from_slice(chunk.invalid());
    }
}

/// UTF-16 (possibly ill-formed) to WTF-8.
pub fn wide_to_wtf8(src: &[u16], out: &mut Vec<u8>) {
    let mut buf = [0u8; 4];
    for r in char::decode_utf16(src.iter().copied()) {
        match r {
            Ok(c) => out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes()),
            Err(e) => {
                let u = e.unpaired_surrogate();
                out.extend_from_slice(&[
                    0xE0 | (u >> 12) as u8,
                    0x80 | ((u >> 6) & 0x3F) as u8,
                    0x80 | (u & 0x3F) as u8,
                ]);
            }
        }
    }
}

/// Inverse of [`wide_to_wtf8`].
pub fn wtf8_to_wide(src: &[u8], out: &mut Vec<u16>) {
    let mut rest = src;
    while !rest.is_empty() {
        let (valid, bad) = match std::str::from_utf8(rest) {
            Ok(s) => (s, None),
            Err(e) => {
                let (v, tail) = rest.split_at(e.valid_up_to());
                (std::str::from_utf8(v).unwrap_or(""), Some(tail))
            }
        };
        out.extend(valid.encode_utf16());
        match bad {
            Some([a, b, c, tail @ ..]) if *a == 0xED => {
                out.push((*a as u16 & 0xF) << 12 | (*b as u16 & 0x3F) << 6 | (*c as u16 & 0x3F));
                rest = tail;
            }
            // Not produced by us (corrupt data): show a replacement character and go on.
            Some([_, tail @ ..]) => {
                out.push(0xFFFD);
                rest = tail;
            }
            _ => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold_keeps_length() {
        for s in ["README.MD", "Ünïcode ÀÉ", "İstanbul", "ẞ", "Файл", "日本語", "K"] {
            assert_eq!(fold(s).len(), s.len(), "{s}");
        }
        assert_eq!(fold("ФАЙЛ.TXT"), "файл.txt");
        let mut v = Vec::new();
        fold_wtf8("ФАЙЛ.TXT".as_bytes(), &mut v);
        assert_eq!(v, "файл.txt".as_bytes());
    }

    #[test]
    fn wide_round_trip_including_lone_surrogates() {
        let cases: [&[u16]; 5] = [
            &[],
            &[0x41, 0x42],
            &[0xD800],
            &[0x41, 0xDC00, 0x42, 0xD83D, 0xDE00],
            &[0xD83D, 0xD83D, 0xDE00, 0xDFFF],
        ];
        for w in cases {
            let (mut b, mut back) = (Vec::new(), Vec::new());
            wide_to_wtf8(w, &mut b);
            wtf8_to_wide(&b, &mut back);
            assert_eq!(back, w);
        }
    }
}
