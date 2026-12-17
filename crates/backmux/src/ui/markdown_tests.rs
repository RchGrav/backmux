//! Unit tests for streaming Markdown rendering, inline spans, links, and tables.

use super::*;

#[test]
fn renders_headings_inline_styles_and_links() {
    let mut md = MarkdownStream::default();
    let h = md.push_line("## Build Summary");
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].to_string(), "Build Summary");
    assert!(h[0].spans[0].style.add_modifier.contains(Modifier::BOLD));

    let p = md.push_line("The **build** has *it* and _em_ with `foo_bar()` in [docs](https://a.test).");
    let text = p[0].to_string();
    assert_eq!(text, "The build has it and em with foo_bar() in docs (https://a.test).");
    assert!(!text.contains("**") && !text.contains('`'));
}

#[test]
fn file_links_render_label_only_without_url() {
    let mut md = MarkdownStream::default();
    let p = md.push_line("See [inventory.py](file:///tmp/work/inventory.py) now.");
    assert_eq!(p[0].to_string(), "See inventory.py now.");
    assert!(!p[0].to_string().contains("file://"));
}

#[test]
fn backslash_escapes_and_double_backtick_code_spans_work() {
    let mut md = MarkdownStream::default();
    let esc = md.push_line(r"Literal \*not italic\* and \`code\`");
    assert_eq!(esc[0].to_string(), "Literal *not italic* and `code`");

    let dbl = md.push_line("Use ``a`b`` here.");
    assert_eq!(dbl[0].to_string(), "Use a`b here.");
    assert_eq!(dbl[0].spans[1].style.fg, Some(CODE_COLOR));
}

#[test]
fn preserves_identifiers_star_args_and_code_indexing() {
    for raw in [
        "src/file_01_test.c",
        "__init__.py and __main__",
        "use *args and **kwargs here",
        "see arr[0](x) now",
    ] {
        let spans = render_inline(raw, Style::default());
        let joined: String = spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(joined, raw, "mangled input: {raw}");
    }
}

#[test]
fn fenced_code_streams_immediately_without_fence_lines() {
    let mut md = MarkdownStream::default();
    assert!(md.push_line("```rust").is_empty());
    assert!(md.in_code_block());
    let l1 = md.push_line("fn main() {}");
    assert_eq!(l1.len(), 1);
    assert_eq!(l1[0].to_string(), "  fn main() {}");
    assert_eq!(l1[0].style.bg, Some(CODE_BLOCK_BG));
    assert_eq!(md.render_live("let x = 1;").to_string(), "  let x = 1;");
    assert_eq!(md.render_live("```").to_string(), "");
    assert!(md.push_line("```").is_empty());
    assert!(!md.in_code_block());
    let after = md.push_line("After");
    assert_eq!(after[0].to_string(), "After");
}

#[test]
fn supports_bold_italic_strike_tasks_ordered_lists_and_nested_quotes() {
    let mut md = MarkdownStream::default();
    let p = md.push_line("Mix ***both*** and ~~old~~ plus https://backmux.dev/docs.");
    assert_eq!(p[0].to_string(), "Mix both and old plus https://backmux.dev/docs.");
    let wiki = md.push_line("Read [Rust](https://en.wikipedia.org/wiki/Rust_(programming_language)).");
    assert!(wiki[0].to_string().contains("Rust_(programming_language)"));
    assert_eq!(md.push_line("- [x] Done")[0].to_string(), "☑ Done");
    assert_eq!(md.push_line("- [ ] Todo")[0].to_string(), "☐ Todo");
    assert_eq!(md.push_line("1. First step")[0].to_string(), "1. First step");
    assert_eq!(md.push_line("> > Nested quote")[0].to_string(), "│ │ Nested quote");
}

#[test]
fn box_drawn_table_streams_rows_incrementally() {
    let mut md = MarkdownStream::default();
    assert!(md.push_line("| File | Delta |").is_empty());
    assert!(md.push_line("|------|-------|").is_empty());
    // First body row immediately emits top border, header, mid border, and row 1.
    let head_and_r1: Vec<String> = md.push_line("| a.c | +1 -0 |").iter().map(ToString::to_string).collect();
    assert_eq!(head_and_r1.len(), 4);
    assert!(head_and_r1[0].starts_with('┌') && head_and_r1[0].ends_with('┐'));
    assert!(head_and_r1[1].contains("File") && head_and_r1[1].contains("Delta"));
    assert!(head_and_r1[2].starts_with('├') && head_and_r1[2].ends_with('┤'));
    assert!(head_and_r1[3].contains("a.c") && head_and_r1[3].contains("+1 -0"));
    // Second body row streams immediately without waiting for table end.
    let r2: Vec<String> = md.push_line("| b.c | +2 -1 |").iter().map(ToString::to_string).collect();
    assert_eq!(r2.len(), 1);
    assert!(r2[0].contains("b.c") && r2[0].contains("+2 -1"));
    // Finish emits only the closing bottom border.
    let end: Vec<String> = md.finish().iter().map(ToString::to_string).collect();
    assert_eq!(end.len(), 1);
    assert!(end[0].starts_with('└') && end[0].contains('┴') && end[0].ends_with('┘'));
}

#[test]
fn headings_lists_and_quotes_preserve_code_and_literal_hashes() {
    let mut md = MarkdownStream::default();
    assert_eq!(md.push_line("## C#")[0].to_string(), "C#");
    assert_eq!(md.push_line("### Notes ###")[0].to_string(), "Notes");
    assert_eq!(md.push_line("  - **Run** `tests`")[0].to_string(), "  • Run tests");
    assert_eq!(md.push_line("> Read *this*")[0].to_string(), "│ Read this");
    md.push_line("```");
    assert_eq!(md.push_line("- literal")[0].to_string(), "  - literal");
}
