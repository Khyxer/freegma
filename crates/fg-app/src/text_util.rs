//! UTF-8 / UTF-16 offset conversions (platform input APIs speak UTF-16).

use std::ops::Range;

pub fn offset_from_utf16(text: &str, offset: usize) -> usize {
    let mut utf8 = 0;
    let mut utf16 = 0;
    for ch in text.chars() {
        if utf16 >= offset {
            break;
        }
        utf16 += ch.len_utf16();
        utf8 += ch.len_utf8();
    }
    utf8
}

pub fn offset_to_utf16(text: &str, offset: usize) -> usize {
    let mut utf16 = 0;
    let mut utf8 = 0;
    for ch in text.chars() {
        if utf8 >= offset {
            break;
        }
        utf8 += ch.len_utf8();
        utf16 += ch.len_utf16();
    }
    utf16
}

pub fn range_from_utf16(text: &str, r: &Range<usize>) -> Range<usize> {
    offset_from_utf16(text, r.start)..offset_from_utf16(text, r.end)
}

pub fn range_to_utf16(text: &str, r: &Range<usize>) -> Range<usize> {
    offset_to_utf16(text, r.start)..offset_to_utf16(text, r.end)
}
