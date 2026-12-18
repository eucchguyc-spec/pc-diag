//! Bounded, offline projection of MemTest86 reports. Never resolve an entity,
//! open an external reference, or retain the whole source tree in a snapshot.
mod fields;
#[cfg(test)]
mod tests;

use diag_model::ImportedMemtest86Report;
use fields::{Element, Report};
use quick_xml::{
    Reader,
    escape::resolve_xml_entity,
    events::{BytesStart, Event},
};
use std::{
    borrow::Cow,
    fs::File,
    io::{self, Read},
    path::Path,
};

pub const XML_LIMIT: usize = 32 * 1024 * 1024;
const MAX_DEPTH: usize = 64;
const MAX_EVENTS: usize = 1_000_000;
const MAX_ATTRIBUTES: usize = 64;
const MAX_TEXT: usize = 64 * 1024;

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "MemTest86:InvalidXml")
}
fn limit() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "MemTest86:XmlLimit")
}
fn size_error() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "MemTest86:Maximum32MiB")
}

pub fn read_memtest86_report(path: &Path) -> io::Result<ImportedMemtest86Report> {
    let file = File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(invalid());
    }
    if meta.len() > XML_LIMIT as u64 {
        return Err(size_error());
    }
    let mut xml = Vec::with_capacity(meta.len() as usize);
    file.take(XML_LIMIT as u64 + 1).read_to_end(&mut xml)?;
    let name = path.file_name().ok_or_else(invalid)?.to_string_lossy();
    parse_memtest86_xml(&xml, &name)
}

// XML 1.0 Char. Apply again after decoding numeric references.
pub(crate) fn xml_char(c: char) -> bool {
    matches!(c,'\t'|'\r'|'\n'|'\u{20}'..='\u{d7ff}'|'\u{e000}'..='\u{fffd}'|'\u{10000}'..='\u{10ffff}')
}

fn input(bytes: &[u8]) -> io::Result<(Cow<'_, str>, &'static str)> {
    if bytes.len() > XML_LIMIT {
        return Err(size_error());
    }
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let little = bytes[0] == 0xff;
        let (pairs, tail) = bytes[2..].as_chunks::<2>();
        if !tail.is_empty() {
            return Err(invalid());
        }
        let units = pairs.iter().map(|&a| {
            if little {
                u16::from_le_bytes(a)
            } else {
                u16::from_be_bytes(a)
            }
        });
        let text = char::decode_utf16(units)
            .collect::<Result<String, _>>()
            .map_err(|_| invalid())?;
        return Ok((
            Cow::Owned(text),
            if little { "utf-16le" } else { "utf-16be" },
        ));
    }
    let text = std::str::from_utf8(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
        .map_err(|_| invalid())?;
    Ok((Cow::Borrowed(text), "utf-8"))
}

fn xml_name(bytes: &[u8]) -> io::Result<&str> {
    let raw = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    if raw.len() > 192
        || raw.matches(':').count() > 1
        || raw.split(':').any(|name| {
            let mut it = name.chars();
            !it.next().is_some_and(|c| c == '_' || c.is_alphabetic())
                || it.any(|c| !c.is_alphanumeric() && !matches!(c, '_' | '.' | '-'))
        })
    {
        return Err(invalid());
    }
    Ok(raw)
}

// quick-xml 0.38 accepts adjacent attributes like a='1'b='2'. XML requires
// a separator after each closing quote. Ignore opposite quotes inside values.
fn attribute_spacing(node: &BytesStart<'_>) -> io::Result<()> {
    let raw = node.attributes_raw();
    let mut active = None;
    for (i, &b) in raw.iter().enumerate() {
        if active == Some(b) {
            if raw
                .get(i + 1)
                .is_some_and(|c| !matches!(c, b' ' | b'\t' | b'\r' | b'\n'))
            {
                return Err(invalid());
            }
            active = None;
        } else if active.is_none() && matches!(b, b'\'' | b'"') {
            active = Some(b);
        }
    }
    if active.is_some() {
        return Err(invalid());
    }
    Ok(())
}

fn declaration(event: &[u8], encoding: &str) -> io::Result<()> {
    let text = std::str::from_utf8(event).map_err(|_| invalid())?;
    if !text.starts_with("xml") || text.len() > 512 {
        return Err(invalid());
    }
    let decl = BytesStart::from_content(text, 3);
    attribute_spacing(&decl)?;
    let mut phase = 0;
    for item in decl.attributes() {
        let attr = item.map_err(|_| invalid())?;
        let value = std::str::from_utf8(&attr.value).map_err(|_| invalid())?;
        phase = match (phase, attr.key.as_ref()) {
            (0, b"version") if value == "1.0" => 1,
            (1, b"encoding")
                if value.eq_ignore_ascii_case(encoding)
                    || (encoding.starts_with("utf-16") && value.eq_ignore_ascii_case("utf-16"))
                    || (encoding == "utf-8" && value.eq_ignore_ascii_case("utf8")) =>
            {
                2
            }
            (1 | 2, b"standalone") if matches!(value, "yes" | "no") => 3,
            _ => return Err(invalid()),
        };
    }
    if phase == 0 {
        return Err(invalid());
    }
    Ok(())
}

fn element(node: &BytesStart<'_>, reader: &Reader<&[u8]>) -> io::Result<Element> {
    attribute_spacing(node)?;
    let mut item = Element::new(xml_name(node.name().as_ref())?);
    for (i, attr) in node.attributes().enumerate() {
        if i >= MAX_ATTRIBUTES {
            return Err(limit());
        }
        let attr = attr.map_err(|_| invalid())?;
        let name = xml_name(attr.key.as_ref())?;
        if attr.value.contains(&b'<') || attr.value.len() > MAX_TEXT {
            return Err(invalid());
        }
        let text = attr
            .decode_and_unescape_value(reader.decoder())
            .map_err(|_| invalid())?;
        if !text.chars().all(xml_char) {
            return Err(invalid());
        }
        if name != "xmlns" && !name.starts_with("xmlns:") {
            item.add(name, &text);
        }
    }
    Ok(item)
}

fn append(stack: &mut [Element], text: &str) -> io::Result<()> {
    let Some(item) = stack.last_mut() else {
        return if text
            .bytes()
            .all(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r'))
        {
            Ok(())
        } else {
            Err(invalid())
        };
    };
    if item.text.len() + text.len() > MAX_TEXT {
        if text.trim().is_empty() {
            return Ok(());
        }
        return Err(limit());
    }
    item.text.push_str(text);
    Ok(())
}

pub fn parse_memtest86_xml(
    bytes: &[u8],
    source_filename: &str,
) -> io::Result<ImportedMemtest86Report> {
    let (text, encoding) = input(bytes)?;
    if !text.chars().all(xml_char) {
        return Err(invalid());
    }
    let mut reader = Reader::from_str(&text);
    reader.config_mut().enable_all_checks(true);
    let mut stack = Vec::<Element>::new();
    let mut result = Report::default();
    let mut seen = false;
    for i in 0..MAX_EVENTS {
        let event = reader.read_event().map_err(|_| invalid())?;
        match event {
            Event::Start(ref item) | Event::Empty(ref item) => {
                if stack.len() >= MAX_DEPTH {
                    return Err(limit());
                }
                if stack.is_empty() && seen {
                    return Err(invalid());
                }
                seen = true;
                let entry = element(item, &reader)?;
                if matches!(event, Event::Empty(_)) {
                    result.consume(entry, &mut stack)
                } else {
                    stack.push(entry)
                }
            }
            Event::End(_) => {
                let item = stack.pop().ok_or_else(invalid)?;
                result.consume(item, &mut stack)
            }
            Event::Text(t) => {
                let raw = t.xml10_content().map_err(|_| invalid())?;
                if raw.contains("]]>") {
                    return Err(invalid());
                }
                append(&mut stack, &raw)?;
            }
            Event::CData(t) if !stack.is_empty() => {
                append(&mut stack, &t.xml10_content().map_err(|_| invalid())?)?
            }
            Event::GeneralRef(r) if !stack.is_empty() => {
                if let Some(c) = r.resolve_char_ref().map_err(|_| invalid())? {
                    if !xml_char(c) {
                        return Err(invalid());
                    }
                    append(&mut stack, c.encode_utf8(&mut [0; 4]))?;
                } else {
                    let name = r.decode().map_err(|_| invalid())?;
                    append(&mut stack, resolve_xml_entity(&name).ok_or_else(invalid)?)?;
                }
            }
            Event::Comment(_) => {}
            Event::Decl(d) if i == 0 => declaration(&d, encoding)?,
            Event::Eof if seen && stack.is_empty() => return result.finish(source_filename),
            // Reject DTD and processing instructions outright. No DTD-backed
            // references, external entities, or stylesheet instructions.
            _ => return Err(invalid()),
        }
    }
    Err(limit())
}
