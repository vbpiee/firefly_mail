//! Render Markdown without active HTML, links, or external images.
use pulldown_cmark::{html, Event, Options, Parser, Tag, TagEnd};

pub fn render_safe_markdown(input: &str) -> String {
    let mut image_depth = 0;
    let events = Parser::new_ext(input, Options::empty()).filter_map(|event| {
        match event {
            Event::Start(Tag::Image { .. }) => {
                image_depth += 1;
                None
            }
            Event::End(TagEnd::Image) => {
                image_depth -= 1;
                None
            }
            _ if image_depth > 0 => None,
            Event::Start(Tag::Link { .. }) | Event::End(TagEnd::Link) => None,
            Event::Html(text) | Event::InlineHtml(text) => Some(Event::Text(text)),
            other => Some(other),
        }
    });
    let mut output = String::new();
    html::push_html(&mut output, events);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_html_links_and_images() {
        let result = render_safe_markdown(
            "**hello** <script>alert(1)</script> [link](https://example.org) ![img](https://example.org/a.png)"
        );
        assert!(result.contains("<strong>hello</strong>"));
        assert!(result.contains("&lt;script&gt;"));
        assert!(!result.contains("<script>"));
        assert!(!result.contains("<a "));
        assert!(!result.contains("<img"));
        assert!(!result.contains("https://example.org"));
    }
}
