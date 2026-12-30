//! Convert CommonMark to inert text runs. No HTML renderer, URL dispatch or remote images.
use super::view::{clip, Frame};
use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag, TagEnd};

#[derive(Default)]
struct Paragraph {
    runs: Vec<(char, String)>,
    gap: bool,
    heading: bool,
    bold: usize,
    italic: usize,
    quote: usize,
    link: Option<String>,
}
impl Paragraph {
    fn push(&mut self, text: &str, style: char) {
        if text.is_empty() {
            return;
        }
        let text = text.replace('\x1f', "�");
        if let Some((last, run)) = self.runs.last_mut() {
            if *last == style {
                run.push_str(&text);
                return;
            }
        }
        self.runs.push((style, text));
    }
    fn flush(&mut self, frame: &mut Frame) {
        if self.runs.is_empty() {
            return;
        }
        let mut words = Vec::new();
        let mut plain = String::new();
        let mut styled = false;
        for (style, run) in self.runs.drain(..) {
            styled |= style != 't';
            plain.push_str(&run);
            // Keep short code phrases together, including literal internal spaces.
            if style == 'c' && run.len() <= 40 && !run.trim().is_empty() {
                words.push(format!("c{}{run}", u8::from(self.gap)));
                self.gap = false;
                continue;
            }
            for word in run.split_inclusive(char::is_whitespace) {
                let value = word.trim_end();
                if !value.is_empty() {
                    words.push(format!("{style}{}{value}", u8::from(self.gap)));
                }
                self.gap = value.len() != word.len();
            }
        }
        self.gap = false;
        if plain.trim().is_empty() {
            return;
        }
        // Keep huge paragraphs on the native text wrapping path.
        if styled && words.len() <= 240 {
            frame.text("rich", words.join("\x1f"));
        } else {
            frame.text("prose", plain);
        }
    }
    fn face(&self) -> char {
        if self.heading {
            'h'
        } else if self.bold > 0 && self.italic > 0 {
            'd'
        } else if self.bold > 0 {
            'b'
        } else if self.italic > 0 {
            'i'
        } else if self.link.is_some() {
            'l'
        } else if self.quote > 0 {
            'q'
        } else {
            't'
        }
    }
}
pub(super) fn render(f: &mut Frame, source: &str) {
    if source.len() > 32768 {
        f.text("prose", source);
        return;
    }
    let start = f.data.len();
    let mut p = Paragraph::default();
    let mut lists = Vec::new();
    let mut block = None;
    let mut code = String::new();
    let mut rows = 0;
    for event in Parser::new(source) {
        let before = f.data.len();
        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { .. } => {
                    p.flush(f);
                    p.heading = true;
                }
                Tag::Strong => p.bold += 1,
                Tag::Emphasis => p.italic += 1,
                Tag::BlockQuote(_) => {
                    p.flush(f);
                    p.quote += 1;
                }
                Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                    p.link = Some(dest_url.into_string())
                }
                Tag::List(n) => {
                    p.flush(f);
                    lists.push(n);
                }
                Tag::Item => {
                    p.flush(f);
                    if let Some(Some(n)) = lists.last_mut() {
                        p.push(&format!("{n}. "), 'b');
                        *n = n.saturating_add(1);
                    } else {
                        p.push("• ", 'b');
                    }
                }
                Tag::CodeBlock(kind) => {
                    p.flush(f);
                    block = Some(match kind {
                        CodeBlockKind::Fenced(lang) => {
                            clip(lang.split_whitespace().next().unwrap_or(""), 24)
                        }
                        _ => String::new(),
                    });
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Strong => p.bold -= 1,
                TagEnd::Emphasis => p.italic -= 1,
                TagEnd::BlockQuote(_) => {
                    p.flush(f);
                    p.quote -= 1;
                }
                TagEnd::Heading(_) => {
                    p.flush(f);
                    p.heading = false;
                }
                TagEnd::List(_) => {
                    p.flush(f);
                    lists.pop();
                }
                TagEnd::Item | TagEnd::Paragraph | TagEnd::HtmlBlock => p.flush(f),
                TagEnd::Link | TagEnd::Image => {
                    if let Some(url) = p.link.take() {
                        if !p.runs.last().is_some_and(|(_, run)| run == &url) {
                            p.push(&format!(" ({url})"), 'q');
                        }
                    }
                }
                TagEnd::CodeBlock => {
                    f.emit(
                        "code",
                        &block.take().unwrap_or_default(),
                        code.strip_suffix('\n').unwrap_or(&code),
                    );
                    code.clear();
                }
                _ => {}
            },
            Event::Text(t) if block.is_some() => code.push_str(&t),
            Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) => p.push(&t, p.face()),
            Event::SoftBreak => p.push(" ", 't'),
            Event::HardBreak => p.flush(f),
            Event::Code(t) => p.push(&t, 'c'),
            Event::Rule => {
                p.flush(f);
                f.line();
            }
            _ => {}
        }
        if f.data.len() != before {
            rows += 1;
        }
        if rows > 64 || f.data.len() - start > 65536 {
            f.data.truncate(start);
            f.text("prose", source);
            return;
        }
    }
    p.flush(f);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn view(s: &str) -> String {
        let mut f = Frame::default();
        render(&mut f, s);
        f.data
    }
    #[test]
    fn markup_and_literals() {
        let wire = view("# Status\n\n**Built** *with* `cargo test`. \\*literal\\*");
        for item in [
            "h0Status",
            "b0Built",
            "i1with",
            "c1cargo test",
            "t0.",
            "t1*literal*",
        ] {
            assert!(wire.contains(item), "{wire:?}");
        }
        assert!(view("```rs\nlet x = **a;\n```").contains("\0code\0rs\0let x = **a;\0"));
        assert!(view("partial `unfinished").contains("partial `unfinished"));
    }
    #[test]
    fn treats_content_as_text_and_bounds_row_count() {
        let wire = view("**hello\x1fc0oops** [ref](https://example.com)\n\n<img src='local'>");
        assert!(!wire.contains("\x1fc0oops"));
        assert!(wire.contains("https://example.com") && wire.contains("<img src='local'>"));
        assert_eq!(view(&"**a**\n\n".repeat(80)).matches('\0').count(), 4);
    }
}
