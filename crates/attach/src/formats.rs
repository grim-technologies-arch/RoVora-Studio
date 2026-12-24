//! Text, documents, Roblox files, and whatever is left.

use std::{fs, io::Read, panic, path::Path};

use rbx_dom_weak::{WeakDom, types::{Ref, Variant}};

use crate::{Found, KEPT, Kind, Room, media};

/// The file as text, if that is what it is.
pub fn text(path: &Path) -> Option<String> {
    let mut bytes = vec![];
    fs::File::open(path).ok()?.take(KEPT as u64 * 2).read_to_end(&mut bytes).ok()?;
    decode(&bytes)
}

fn decode(bytes: &[u8]) -> Option<String> {
    let wide = |b: &[u8], big: bool| char::decode_utf16(b.chunks_exact(2).map(|c| if big { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) })).map(|c| c.unwrap_or('\u{fffd}')).collect::<String>();
    match bytes {
        [0xff, 0xfe, rest @ ..] => return Some(wide(rest, false)),
        [0xfe, 0xff, rest @ ..] => return Some(wide(rest, true)),
        _ => {}
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let odd = |b: &&u8| **b < 32 && !matches!(**b, b'\t' | b'\n' | b'\r' | 12 | 27);
    if bytes.iter().filter(odd).count() * 200 > bytes.len() || bytes.contains(&0) {
        return None;
    }
    match std::str::from_utf8(bytes) {
        Ok(t) => Some(t.to_string()),
        // Cut in the middle of a character at the size limit.
        Err(e) if e.error_len().is_none() => Some(String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned()),
        // An older one-byte encoding: mostly plain letters with a few accents.
        Err(_) if bytes.iter().filter(|b| **b >= 128).count() * 4 < bytes.len() => Some(bytes.iter().map(|b| *b as char).collect()),
        Err(_) => None,
    }
}

pub fn pdf(path: &Path, room: &mut Room) -> Found {
    let mut found = Found { kind: Some(Kind::Document), ..Default::default() };
    // The parser gives up on some damaged files by panicking.
    let pages = panic::catch_unwind(|| pdf_extract::extract_text_by_pages(path)).ok().and_then(Result::ok).unwrap_or_default();
    for (i, page) in pages.iter().enumerate() {
        found.text += &format!("[Page {}]\n{}\n", i + 1, page.trim());
    }
    let words = pages.iter().map(|p| p.trim().len()).sum::<usize>();
    if words == 0 {
        found.text.clear();
    }
    let left = room.views_left(&found);
    let count = match media::pdf_pages(path, left, room) {
        Ok((count, views)) => {
            found.views = views;
            count
        }
        Err(e) => {
            if words == 0 {
                found.notes.push(format!("Its pages could not be read: {e}. Tell the user."));
            }
            pages.len()
        }
    };
    if words == 0 && !found.views.is_empty() {
        found.notes.push(format!("It has no selectable text, so read the page pictures. It has {count} pages; {} are shown.", found.views.len()));
    }
    found
}

/// Text between tags. `breaks` are closing tags that end a line.
fn untag(xml: &str, breaks: &[&str]) -> String {
    let (mut out, mut rest) = (String::new(), xml);
    while let Some(at) = rest.find('<') {
        out += &rest[..at];
        let Some(end) = rest[at..].find('>') else { break };
        let tag = &rest[at..at + end + 1];
        if breaks.iter().any(|b| tag == *b) {
            out.push('\n');
        } else if tag.starts_with("<w:tab/") || tag == "</w:tc>" || tag == "</table:table-cell>" {
            out.push('\t');
        }
        rest = &rest[at + end + 1..];
    }
    unescape(&out)
}

fn unescape(t: &str) -> String {
    t.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// `<name …>inside</name>` for every such element, with the opening tag.
fn elements<'a>(xml: &'a str, name: &str) -> Vec<(&'a str, &'a str)> {
    let (open, close) = (format!("<{name}"), format!("</{name}>"));
    let (mut out, mut rest) = (vec![], xml);
    while let Some(at) = rest.find(&open) {
        rest = &rest[at..];
        let Some(end) = rest.find('>') else { break };
        let exact = rest.as_bytes().get(open.len()).is_some_and(|b| matches!(b, b' ' | b'>' | b'/'));
        if !exact || rest[..end].ends_with('/') {
            rest = &rest[end + 1..];
            continue;
        }
        let Some(stop) = rest.find(&close).filter(|s| *s > end) else { break };
        out.push((&rest[..=end], &rest[end + 1..stop]));
        rest = &rest[stop + close.len()..];
    }
    out
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    tag.split_once(&format!(" {name}=\""))?.1.split('"').next()
}

pub fn office(path: &Path, ext: &str, room: &mut Room) -> Found {
    let mut found = Found { kind: Some(Kind::Document), ..Default::default() };
    let Some(mut zip) = fs::File::open(path).ok().and_then(|f| zip::ZipArchive::new(f).ok()) else {
        found.notes.push("This document is damaged and could not be opened. Tell the user.".into());
        return found;
    };
    let mut names: Vec<String> = zip.file_names().flatten().map(|n| n.into_owned()).collect();
    // slide2 before slide10
    names.sort_by_key(|n| (n.len(), n.clone()));
    let mut part = |name: &str| -> Vec<u8> {
        let mut out = vec![];
        if let Ok(f) = zip.by_name(name) {
            let _ = f.take(64 << 20).read_to_end(&mut out);
        }
        out
    };
    let mut xml = |name: &str| String::from_utf8_lossy(&part(name)).into_owned();
    match ext {
        "docx" | "docm" => {
            for name in names.iter().filter(|n| *n == "word/document.xml" || n.starts_with("word/header") || n.starts_with("word/footer") || *n == "word/footnotes.xml" || *n == "word/comments.xml") {
                found.text += &untag(&xml(name), &["</w:p>", "<w:br/>", "</w:tr>"]);
            }
        }
        "pptx" | "pptm" => {
            for (i, name) in names.iter().filter(|n| n.starts_with("ppt/slides/slide")).enumerate() {
                found.text += &format!("[Slide {}]\n{}\n", i + 1, untag(&xml(name), &["</a:p>"]).trim());
            }
            for name in names.iter().filter(|n| n.starts_with("ppt/notesSlides/notesSlide")) {
                found.text += &format!("[Notes]\n{}\n", untag(&xml(name), &["</a:p>"]).trim());
            }
        }
        "xlsx" | "xlsm" => {
            let shared: Vec<String> = elements(&xml("xl/sharedStrings.xml"), "si").iter().map(|(_, t)| untag(t, &[])).collect();
            let book = xml("xl/workbook.xml");
            let titles: Vec<&str> = book.split("<sheet ").skip(1).filter_map(|s| s.split_once("name=\"").and_then(|(_, r)| r.split('"').next())).collect();
            for (i, name) in names.iter().filter(|n| n.starts_with("xl/worksheets/sheet")).enumerate() {
                found.text += &format!("[Sheet: {}]\n", titles.get(i).map_or_else(|| (i + 1).to_string(), |t| unescape(t)));
                for (_, row) in elements(&xml(name), "row") {
                    let cells = elements(row, "c").into_iter().map(|(tag, inside)| {
                        let value = elements(inside, "v").first().map(|(_, v)| unescape(v)).unwrap_or_default();
                        let shown = match attribute(tag, "t") {
                            Some("s") => value.parse::<usize>().ok().and_then(|n| shared.get(n).cloned()).unwrap_or(value),
                            Some("inlineStr") => untag(inside, &[]),
                            _ => value,
                        };
                        let formula = elements(inside, "f").first().map(|(_, f)| format!(" (={})", unescape(f))).unwrap_or_default();
                        format!("{}: {shown}{formula}", attribute(tag, "r").unwrap_or("?"))
                    });
                    found.text += &(cells.collect::<Vec<_>>().join(" | ") + "\n");
                }
            }
        }
        _ => found.text = untag(&xml("content.xml"), &["</text:p>", "</text:h>", "</table:table-row>"]),
    }
    for name in names.iter().filter(|n| n.contains("/media/") || n.starts_with("Pictures/")) {
        if room.views_left(&found) == 0 {
            break;
        }
        let end = format!(".{}", name.rsplit('.').next().unwrap_or("bin"));
        let file = room.path(&end);
        if fs::write(&file, part(name)).is_ok() && let Some(one) = media::image(&file, &crate::head(&file, 600), &end[1..], room) {
            found.views.extend(one.views);
        }
    }
    if found.text.trim().is_empty() && found.views.is_empty() {
        found.notes.push("This document has no text or pictures in it.".into());
    }
    found
}

/// A binary place or model, as a tree with its scripts and texts.
pub fn roblox(path: &Path) -> Found {
    let mut found = Found { kind: Some(Kind::Roblox), ..Default::default() };
    let read = fs::File::open(path).map_err(|e| e.to_string()).and_then(|f| panic::catch_unwind(|| rbx_binary::from_reader(std::io::BufReader::new(f))).map_err(|_| "it is damaged".to_string())?.map_err(|e| e.to_string()));
    match read {
        Ok(dom) => found.text = tree(&dom),
        Err(e) => found = Found { kind: found.kind, notes: vec![format!("Its objects could not be read: {e}.")], ..binary(path) },
    }
    found
}

fn tree(dom: &WeakDom) -> String {
    let (mut out, mut scripts) = (String::from("Objects:\n"), String::new());
    let mut stack: Vec<(Ref, usize, String)> = dom.root().children().iter().rev().map(|r| (*r, 0, String::new())).collect();
    while let Some((at, depth, above)) = stack.pop() {
        let Some(node) = dom.get_by_ref(at) else { continue };
        let path = if above.is_empty() { node.name.clone() } else { format!("{above}.{}", node.name) };
        let mut props: Vec<String> = vec![];
        for (name, value) in &node.properties {
            let shown = match value {
                Variant::String(s) if name.as_str() == "Source" => {
                    scripts += &format!("\n--- {path} ({}) ---\n{s}\n", node.class);
                    continue;
                }
                Variant::String(s) if !s.is_empty() => format!("{:?}", s.chars().take(300).collect::<String>()),
                Variant::ContentId(c) if !c.as_str().is_empty() => c.as_str().to_string(),
                Variant::Bool(b) => b.to_string(),
                Variant::Float32(n) => n.to_string(),
                Variant::Float64(n) => n.to_string(),
                Variant::Int32(n) => n.to_string(),
                Variant::Int64(n) => n.to_string(),
                Variant::Vector3(v) => format!("{}, {}, {}", v.x, v.y, v.z),
                Variant::Color3(c) => format!("rgb {:.0}, {:.0}, {:.0}", c.r * 255.0, c.g * 255.0, c.b * 255.0),
                Variant::Color3uint8(c) => format!("rgb {}, {}, {}", c.r, c.g, c.b),
                Variant::UDim2(u) => format!("{{{}, {}}}, {{{}, {}}}", u.x.scale, u.x.offset, u.y.scale, u.y.offset),
                Variant::CFrame(c) => format!("at {:.2}, {:.2}, {:.2}", c.position.x, c.position.y, c.position.z),
                _ => continue,
            };
            props.push(format!("{name}={shown}"));
        }
        props.sort();
        out += &format!("{}{} ({}){}{}\n", "  ".repeat(depth), node.name, node.class, if props.is_empty() { "" } else { ": " }, props.join("; "));
        if out.len() > KEPT / 2 {
            out += "The tree is longer than this.\n";
            break;
        }
        stack.extend(node.children().iter().rev().map(|r| (*r, depth + 1, path.clone())));
    }
    // Scripts matter most, and a place's tree can be very long.
    if scripts.is_empty() { out } else { format!("Scripts:\n{scripts}\n{out}") }
}

/// Nothing knows this format, so show its size, its first bytes and every readable word in it.
pub fn binary(path: &Path) -> Found {
    let mut bytes = vec![];
    if let Ok(f) = fs::File::open(path) {
        let _ = f.take(32 << 20).read_to_end(&mut bytes);
    }
    if bytes.is_empty() {
        return Found { kind: Some(Kind::Other), notes: vec!["This file is empty.".into()], ..Default::default() };
    }
    let mut text = String::from("First bytes:\n");
    for (i, row) in bytes[..bytes.len().min(256)].chunks(16).enumerate() {
        let hex: Vec<String> = row.iter().map(|b| format!("{b:02x}")).collect();
        let shown: String = row.iter().map(|b| if (32..127).contains(b) { *b as char } else { '.' }).collect();
        text += &format!("{:04x}  {:<47}  {shown}\n", i * 16, hex.join(" "));
    }
    text += "\nReadable text inside:\n";
    let printable = |b: &u8| (32..127).contains(b) || *b == b'\t';
    // Windows programs keep much of their text two bytes wide.
    let narrow: Vec<u8> = bytes.chunks_exact(2).map(|c| if c[1] == 0 { c[0] } else { 0 }).collect();
    let runs = bytes.split(|b| !printable(b)).filter(|r| r.len() >= 5).chain(narrow.split(|b| !printable(b)).filter(|r| r.len() >= 6));
    for run in runs {
        text += &String::from_utf8_lossy(run);
        text.push('\n');
        if text.len() > 400_000 {
            break;
        }
    }
    Found { kind: Some(Kind::Other), text, notes: vec!["This is a binary format RoVora cannot fully decode, so only its readable text and first bytes are given.".into()], ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_told_apart_from_binary() {
        assert_eq!(decode(b"local a = 1\n").as_deref(), Some("local a = 1\n"));
        assert_eq!(decode(b"\xff\xfeh\0i\0").as_deref(), Some("hi"));
        assert_eq!(decode(b"caf\xe9 au lait").as_deref(), Some("café au lait"));
        assert_eq!(decode("héé 日本".as_bytes()).as_deref(), Some("héé 日本"));
        assert!(decode(b"\x7fELF\x01\0\0\0").is_none());
    }

    #[test]
    fn sheet_cells_and_paragraphs_are_separated() {
        assert_eq!(untag("<w:p><w:t>a &amp; b</w:t></w:p><w:p>c</w:p>", &["</w:p>"]), "a & b\nc\n");
        assert_eq!(elements(r#"<c r="A1" t="s"><v>0</v></c><c r="B1"/><cols>x</cols><c r="C1"><v>5</v></c>"#, "c").len(), 2);
    }
}
