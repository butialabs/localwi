//! Release notes: the markdown GitHub releases

use eframe::egui::{self, FontId, RichText};

use crate::{services, ui};

#[derive(Clone, Debug, Default, PartialEq)]
struct Span {
    text: String,
    bold: bool,
    italic: bool,
    code: bool,
    url: Option<String>,
}

#[derive(Debug, PartialEq)]
enum Block {
    Heading(usize, Vec<Span>),
    Item {
        depth: usize,
        marker: String,
        text: Vec<Span>,
    },
    Paragraph(Vec<Vec<Span>>),
    Code(String),
}

fn is_web(url: &str) -> bool {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"));
    rest.is_some_and(|r| !r.is_empty()) && !url.contains(|c: char| c.is_whitespace() || c.is_control() || c == '"')
}

fn enclosed<'a>(s: &'a str, mark: &str) -> Option<(&'a str, &'a str)> {
    let (inner, after) = s.strip_prefix(mark)?.split_once(mark)?;
    (!inner.is_empty() && inner.trim() == inner).then_some((inner, after))
}

fn link(s: &str) -> Option<(&str, &str, &str)> {
    let (label, rest) = s.strip_prefix('[')?.split_once(']')?;
    let (url, after) = rest.strip_prefix('(')?.split_once(')')?;
    (!label.is_empty()).then_some((label, url.trim(), after))
}

fn bare_url(s: &str) -> Option<usize> {
    let end = s.find(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | '"' | '`')).unwrap_or(s.len());
    let url = s[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', '\'', ')', ']', '*']);
    is_web(url).then_some(url.len())
}

fn spans(text: &str) -> Vec<Span> {
    let mut out = Vec::new();
    inline(text, &Span::default(), &mut out);
    out
}

fn inline(text: &str, style: &Span, out: &mut Vec<Span>) {
    fn flush(plain: &mut String, style: &Span, out: &mut Vec<Span>) {
        if !plain.is_empty() {
            out.push(Span { text: std::mem::take(plain), ..style.clone() });
        }
    }
    let mut plain = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let in_word = plain.chars().next_back().is_some_and(char::is_alphanumeric);
        match c {
            '\\' if rest[1..].starts_with(|n: char| n.is_ascii_punctuation()) => {
                plain.push_str(&rest[1..2]);
                rest = &rest[2..];
                continue;
            }
            '`' => {
                if let Some((inner, after)) = enclosed(rest, "`") {
                    flush(&mut plain, style, out);
                    out.push(Span { text: inner.into(), code: true, ..style.clone() });
                    rest = after;
                    continue;
                }
            }
            '*' if rest.starts_with("**") => {
                if let Some((inner, after)) = enclosed(rest, "**") {
                    flush(&mut plain, style, out);
                    inline(inner, &Span { bold: true, ..style.clone() }, out);
                    rest = after;
                } else {
                    plain.push_str("**");
                    rest = &rest[2..];
                }
                continue;
            }
            '*' => {
                if let Some((inner, after)) = enclosed(rest, "*") {
                    flush(&mut plain, style, out);
                    inline(inner, &Span { italic: true, ..style.clone() }, out);
                    rest = after;
                    continue;
                }
            }
            '[' => {
                if let Some((label, url, after)) = link(rest) {
                    flush(&mut plain, style, out);
                    out.push(Span { text: label.into(), url: is_web(url).then(|| url.to_string()), ..style.clone() });
                    rest = after;
                    continue;
                }
            }
            'h' if !in_word => {
                if let Some(n) = bare_url(rest) {
                    flush(&mut plain, style, out);
                    out.push(Span { text: rest[..n].into(), url: Some(rest[..n].into()), ..style.clone() });
                    rest = &rest[n..];
                    continue;
                }
            }
            _ => {}
        }
        plain.push(c);
        rest = &rest[c.len_utf8()..];
    }
    flush(&mut plain, style, out);
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line.bytes().take_while(|b| *b == b'#').count();
    let text = line[level..].strip_prefix(' ')?.trim();
    ((1..=6).contains(&level) && !text.is_empty()).then_some((level, text))
}

fn item(line: &str) -> Option<(String, &str)> {
    if let Some(text) = ["- ", "* ", "+ "].iter().find_map(|m| line.strip_prefix(m)) {
        return Some(("\u{2022}".into(), text.trim()));
    }
    let (n, text) = line.split_once(". ")?;
    (!n.is_empty() && n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit())).then(|| (format!("{n}."), text.trim()))
}

fn parse(text: &str) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut open = false;
    let mut lines = text.lines();
    while let Some(raw) = lines.next() {
        let line = raw.trim();
        let rule = line.len() >= 3 && line.bytes().all(|b| b == b'-');
        let comment = line.starts_with("<!--") && line.ends_with("-->");
        if line.is_empty() || rule || comment {
            open = false;
        } else if line.starts_with("```") {
            let code: Vec<&str> = lines.by_ref().take_while(|l| !l.trim().starts_with("```")).collect();
            out.push(Block::Code(code.join("\n")));
            open = false;
        } else if let Some((level, text)) = heading(line) {
            out.push(Block::Heading(level, spans(text)));
            open = false;
        } else if let Some((marker, text)) = item(line) {
            let indent = raw.chars().take_while(|c| c.is_whitespace()).map(|c| if c == '\t' { 4 } else { 1 }).sum::<usize>();
            out.push(Block::Item { depth: (indent / 2).min(4), marker, text: spans(text) });
            open = true;
        } else {
            match out.last_mut().filter(|_| open) {
                Some(Block::Paragraph(l)) => l.push(spans(line)),
                Some(Block::Item { text, .. }) => {
                    text.push(Span { text: " ".into(), ..Default::default() });
                    text.extend(spans(line));
                }
                _ => out.push(Block::Paragraph(vec![spans(line)])),
            }
            open = true;
        }
    }
    out
}

fn draw_line(ui: &mut egui::Ui, spans: &[Span], size: f32, strong: bool) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        for s in spans {
            let mut t = RichText::new(&s.text).size(size);
            if s.code {
                t = t.font(FontId::monospace(size - 1.0)).background_color(ui::pal().active);
            } else if strong || s.bold {
                t = t.family(ui::semibold());
            }
            if s.italic {
                t = t.italics();
            }
            match &s.url {
                Some(url) => {
                    if ui.link(t).on_hover_text(url).clicked() {
                        services::open_url(url);
                    }
                }
                None => {
                    ui.label(t);
                }
            }
        }
    });
}

pub fn show(ui: &mut egui::Ui, text: &str, size: f32) {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = ui.fonts(|f| f.row_height(&FontId::proportional(size)));
        ui.spacing_mut().item_spacing.y = ui::S1;
        let mut after_item = false;
        for (i, block) in parse(text).iter().enumerate() {
            let is_item = matches!(block, Block::Item { .. });
            match block {
                _ if i == 0 => {}
                Block::Heading(..) => ui.add_space(ui::S3),
                Block::Item { .. } => {}
                Block::Paragraph(_) if !after_item => ui.add_space(ui::S1),
                _ => ui.add_space(ui::S2),
            }
            after_item = is_item;
            match block {
                Block::Heading(level, text) => {
                    let full = if *level <= 2 { ui::T_SECTION } else { ui::T_LABEL };
                    draw_line(ui, text, full * size / ui::T_BODY, true);
                }
                Block::Item { depth, marker, text } => {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.add_space(ui::S1 + *depth as f32 * ui::S4);
                        ui.label(RichText::new(marker).size(size).color(ui::pal().text_muted));
                        ui.add_space(ui::S2);
                        ui.vertical(|ui| draw_line(ui, text, size, false));
                    });
                }
                Block::Paragraph(lines) => {
                    for l in lines {
                        draw_line(ui, l, size, false);
                    }
                }
                Block::Code(code) => {
                    ui::code_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(code).font(FontId::monospace(size - 1.0)));
                    });
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{parse, spans, Block, Span};

    fn plain(t: &str) -> Span {
        Span { text: t.into(), ..Default::default() }
    }

    fn bold(t: &str) -> Span {
        Span { bold: true, ..plain(t) }
    }

    fn linked(t: &str, url: &str) -> Span {
        Span { url: Some(url.into()), ..plain(t) }
    }

    fn bullet(depth: usize, t: &str) -> Block {
        Block::Item { depth, marker: "\u{2022}".into(), text: vec![plain(t)] }
    }

    #[test]
    fn release_notes() {
        let url = "https://github.com/butialabs/localwi/compare/0.13.0...0.14.0";
        let body = format!("### Bug Fixes\r\n- block multiple instances\r\n- fix macOS build\r\n\r\n**macOS (Apple silicon):** right click it > Open\r\n\r\n**Full Changelog**: {url}\r\n");
        assert_eq!(
            parse(&body),
            [
                Block::Heading(3, vec![plain("Bug Fixes")]),
                bullet(0, "block multiple instances"),
                bullet(0, "fix macOS build"),
                Block::Paragraph(vec![vec![bold("macOS (Apple silicon):"), plain(" right click it > Open")]]),
                Block::Paragraph(vec![vec![bold("Full Changelog"), plain(": "), linked(url, url)]]),
            ]
        );
    }

    #[test]
    fn blocks() {
        assert_eq!(
            parse("um\ndois\n\n1. a\n  - b\n    c\n---\n```sh\n# x\n```\n#tag"),
            [
                Block::Paragraph(vec![vec![plain("um")], vec![plain("dois")]]),
                Block::Item { depth: 0, marker: "1.".into(), text: vec![plain("a")] },
                Block::Item { depth: 1, marker: "\u{2022}".into(), text: vec![plain("b"), plain(" "), plain("c")] },
                Block::Code("# x".into()),
                Block::Paragraph(vec![vec![plain("#tag")]]),
            ]
        );
        assert_eq!(parse("```\nnever closed"), [Block::Code("never closed".into())]);
    }

    #[test]
    fn inline_styles() {
        assert_eq!(
            spans("é *itálico* e `a*b*`"),
            [plain("é "), Span { italic: true, ..plain("itálico") }, plain(" e "), Span { code: true, ..plain("a*b*") },]
        );
        assert_eq!(spans("(see https://a.b/c)."), [plain("(see "), linked("https://a.b/c", "https://a.b/c"), plain(").")]);
        assert_eq!(spans("**[notes](https://a.b)**"), [Span { bold: true, ..linked("notes", "https://a.b") }]);
    }

    #[test]
    fn unmatched_marks_stay() {
        for t in ["**aberto", "2 * 3 * 4", "`x", "[x] feito", "a [b](c", r"C:\www\é", "\\", "****"] {
            assert_eq!(spans(t), [plain(t)], "{t}");
        }
        assert_eq!(spans(r"\*a\*"), [plain("*a*")]);
    }

    #[test]
    fn only_web_links() {
        for url in ["file:///C:/Windows/notepad.exe", "javascript:alert", "https://", "https://a.b/ c", "C:/x.exe"] {
            assert_eq!(spans(&format!("[x]({url})")), [plain("x")], "{url}");
        }
    }
}
