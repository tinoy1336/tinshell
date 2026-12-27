use super::*;

fn parse_project(line: &str, cursor: usize) -> (ParsedLine, DisplayLine) {
    let parsed = ParsedLine::parse(line, BlockContext::default());
    let reveal = parsed.reveal_for(0, cursor, None);
    let display = parsed.project(line, &reveal);
    (parsed, display)
}

#[test]
fn bold_delimiters_hide_outside_and_reveal_inside() {
    let (parsed, display) = parse_project("**foo**", 7);
    assert_eq!(display.text, "foo");
    assert_eq!(display.spans.len(), 1);
    assert!(display.spans[0].style.bold);
    assert_eq!(display.raw_to_display(0), 0);
    assert_eq!(display.raw_to_display(2), 0);
    assert_eq!(display.raw_to_display(7), 3);
    assert_eq!(display.display_to_raw(0), 2);
    assert_eq!(display.display_to_raw(3), 7);
    assert!(parsed.cells[0].hide.is_some());

    let (_, revealed) = parse_project("**foo**", 4);
    assert_eq!(revealed.text, "**foo**");
    assert!(revealed.spans.iter().any(|span| span.style.bold));
}

#[test]
fn partial_emphasis_resolves_inner_pair_and_keeps_unmatched_marker() {
    let (parsed, display) = parse_project("**foo*", 0);
    assert_eq!(display.text, "*foo");
    assert_eq!(parsed.tokens.len(), 1);
    assert_eq!(display.raw_to_display(0), 0);
    assert_eq!(display.raw_to_display(1), 1);
    assert_eq!(display.raw_to_display(6), 4);
    assert_eq!(display.display_to_raw(0), 0);
    assert_eq!(display.display_to_raw(1), 2);
    assert_eq!(display.display_to_raw(4), 6);
    assert!(
        display
            .spans
            .iter()
            .any(|span| span.style.italic && span.start == 1 && span.end == 4)
    );
    assert!(!display.spans.iter().any(|span| span.style.bold));

    let (_, revealed) = parse_project("**foo*", 3);
    assert_eq!(revealed.text, "**foo*");
    assert!(revealed.spans.iter().any(|span| span.style.italic));

    let (_, no_close) = parse_project("**foo", 0);
    assert_eq!(no_close.text, "**foo");
    assert!(no_close.spans.iter().any(|span| span.style.italic));

    let (_, nested_partial) = parse_project("***foo*", 0);
    assert_eq!(nested_partial.text, "**foo");
    assert!(
        nested_partial
            .spans
            .iter()
            .any(|span| span.style.italic && span.start == 2 && span.end == 5)
    );

    let (_, partial_strike) = parse_project("~~cut~", 0);
    assert_eq!(partial_strike.text, "~~cut~");
    assert!(
        partial_strike
            .spans
            .iter()
            .any(|span| span.style.strike && span.start == 2 && span.end == 5)
    );
}

#[test]
fn italic_bold_bolditalic_strike_and_code_spans_parse_and_hide() {
    let (_, display) = parse_project("*it* ***both*** ~~cut~~ `**raw**`", 0);
    assert_eq!(display.text, "it both cut **raw**");
    let styles: Vec<InlineStyle> = display
        .text
        .chars()
        .map(|_| InlineStyle::default())
        .collect();
    let _ = styles;
    let mut flags = Vec::new();
    for index in 0..display.text.chars().count() {
        flags.push(
            display
                .spans
                .iter()
                .find(|span| index >= span.start && index < span.end)
                .map(|span| span.style)
                .unwrap_or_default(),
        );
    }
    assert!(flags[0].italic && !flags[0].bold);
    assert!(flags[3].bold && flags[3].italic);
    assert!(flags[8].strike);
    assert!(flags[12].code);
    assert!(!flags[12].bold, "code span suppresses inner parsing");
}

#[test]
fn backslash_escapes_suppress_inner_parsing_and_reveal_adjacent() {
    let (_, display) = parse_project(r"\*not italic\*", 6);
    assert_eq!(display.text, "*not italic*");
    assert!(display.spans.iter().all(|span| !span.style.italic));
    let (_, adjacent) = parse_project(r"\*not italic\*", 0);
    assert_eq!(adjacent.text, "\\*not italic*");
}

#[test]
fn escaped_sequences_reveal_raw_syntax_and_map_every_raw_char() {
    for raw in [r"\*", r"\_", r"\\", r"\["] {
        let parsed = ParsedLine::parse(raw, BlockContext::default());
        assert_eq!(parsed.escapes, vec![(0, 2)]);
        for cursor in 0..=2 {
            let display = parsed.project(raw, &parsed.reveal_for(0, cursor, None));
            assert_eq!(display.text, raw, "cursor {cursor} reveals {raw:?}");
            assert_eq!(display.raw_to_display(0), 0);
            assert_eq!(display.raw_to_display(1), 1);
            assert_eq!(display.raw_to_display(2), 2);
            assert_eq!(display.display_to_raw(0), 0);
            assert_eq!(display.display_to_raw(1), 1);
            assert_eq!(display.display_to_raw(2), 2);
        }
        let hidden = parsed.project(raw, &parsed.reveal_for(0, 3, None));
        let literal: String = raw.chars().skip(1).collect();
        assert_eq!(hidden.text, literal, "away renders literal {raw:?}");
        assert_eq!(hidden.raw_to_display(0), 0);
        assert_eq!(hidden.raw_to_display(1), 0);
        assert_eq!(hidden.raw_to_display(2), 1);
        assert_eq!(hidden.display_to_raw(0), 1);
        assert_eq!(hidden.display_to_raw(1), 2);
        let selected = parsed.project(raw, &parsed.reveal_for(0, 3, Some((0, 1))));
        assert_eq!(selected.text, raw);
        let adjacent = parsed.project(raw, &parsed.reveal_for(0, 3, Some((2, 2))));
        assert_eq!(adjacent.text, raw);
    }
}

#[test]
fn headings_lists_quotes_fences_and_checkboxes_project_blocks() {
    let mut ctx = BlockContext::default();
    let heading = ParsedLine::parse("## Title", ctx);
    assert_eq!(heading.block, BlockKind::Heading(2));
    let display = heading.project("## Title", &heading.reveal_for(0, 8, None));
    assert_eq!(display.text, "Title");
    assert!(display.marker_hidden);
    let revealed = heading.project("## Title", &heading.reveal_for(0, 1, None));
    assert_eq!(revealed.text, "## Title");

    let item = ParsedLine::parse("- item", ctx);
    assert!(matches!(item.block, BlockKind::List { ordered: false, .. }));
    assert_eq!(
        item.project("- item", &item.reveal_for(0, 6, None)).text,
        "item"
    );
    let ordered = ParsedLine::parse("3. third", ctx);
    assert!(matches!(
        ordered.block,
        BlockKind::List {
            ordered: true,
            number: 3,
            ..
        }
    ));
    assert_eq!(
        ordered
            .project("3. third", &ordered.reveal_for(0, 8, None))
            .text,
        "third"
    );
    let quote = ParsedLine::parse("> quoted", ctx);
    assert_eq!(quote.block, BlockKind::Quote { level: 1 });
    assert_eq!(
        quote
            .project("> quoted", &quote.reveal_for(0, 8, None))
            .text,
        "quoted"
    );

    let checkbox = ParsedLine::parse("- [ ] task", ctx);
    assert!(matches!(
        checkbox.block,
        BlockKind::Checkbox { checked: false, .. }
    ));
    let box_display = checkbox.project("- [ ] task", &checkbox.reveal_for(0, 10, None));
    assert_eq!(box_display.text, "task");
    let info = box_display.checkbox.expect("checkbox hit info");
    assert!(!info.checked);
    assert_eq!(info.toggle_char, 3);

    let fence = ParsedLine::parse("```rust", ctx);
    assert!(matches!(fence.block, BlockKind::CodeFence(FenceKind::Open)));
    assert_eq!(
        fence
            .project("```rust", &fence.reveal_for(0, 99, None))
            .text,
        ""
    );
    assert_eq!(
        fence.project("```rust", &fence.reveal_for(0, 7, None)).text,
        "```rust"
    );
    ctx = fence.context_after;
    assert!(ctx.in_code);
    let inside = ParsedLine::parse("- **not bold** ![a](b.png)", ctx);
    assert_eq!(inside.block, BlockKind::CodeBlockLine);
    assert_eq!(
        inside
            .project("- **not bold** ![a](b.png)", &inside.reveal_for(0, 0, None))
            .text,
        "- **not bold** ![a](b.png)"
    );
    assert!(inside.tokens.is_empty());
    let close = ParsedLine::parse("```", ctx);
    assert!(matches!(
        close.block,
        BlockKind::CodeFence(FenceKind::Close)
    ));
    assert!(!close.context_after.in_code);
}

#[test]
fn link_projects_label_and_bounds_and_safe_targets_are_allowlisted() {
    let (parsed, display) = parse_project("see [docs](https://example.com/a) now", 0);
    assert_eq!(display.text, "see docs now");
    assert_eq!(display.links.len(), 1);
    assert_eq!(display.links[0].disp_start, 4);
    assert_eq!(display.links[0].disp_end, 8);
    assert_eq!(display.links[0].destination, "https://example.com/a");
    assert!(parsed.tokens[0].link.is_some());
    assert!(safe_link_target("https://example.com").is_some());
    assert!(safe_link_target("mailto:a@b.c").is_some());
    assert!(safe_link_target("javascript:alert(1)").is_none());
    assert!(safe_link_target("data:text/html,x").is_none());
    assert!(safe_link_target("file:///etc/passwd").is_none());
}

#[test]
fn selection_overlap_reveals_token_and_title_strips_markdown() {
    let parsed = ParsedLine::parse("hello **world**", BlockContext::default());
    let reveal = parsed.reveal_for(0, 0, Some((7, 9)));
    assert!(reveal.tokens[0]);
    let reveal = parsed.reveal_for(0, 0, None);
    assert!(!reveal.tokens[0]);
    assert_eq!(display_title("## **Hello** `world`"), "Hello world");
    assert_eq!(display_title("# Plain #"), "Plain #");
    assert_eq!(display_title("no heading"), "no heading");
}

#[test]
fn image_syntax_is_a_block_only_outside_code() {
    let parsed = ParsedLine::parse("![pic](pic.png)", BlockContext::default());
    assert_eq!(parsed.block, BlockKind::Image);
    let code = ParsedLine::parse("![pic](pic.png)", BlockContext { in_code: true });
    assert_eq!(code.block, BlockKind::CodeBlockLine);
}

#[test]
fn plain_line_fast_path_omits_cells_spans_and_mapping_vectors() {
    let line = "plain words 123 and more";
    let parsed = ParsedLine::parse(line, BlockContext::default());
    assert!(parsed.cells.is_empty());
    assert!(parsed.tokens.is_empty());
    let display = parsed.project(line, &LineReveal::default());
    assert_eq!(display.text, line);
    assert!(display.spans.is_empty());
    assert!(display.raw_to_disp.is_none());
    assert!(display.disp_to_raw.is_none());
    assert_eq!(display.raw_to_display(5), 5);
    assert_eq!(display.display_to_raw(5), 5);
    assert_eq!(display.byte_spans(), Vec::new());
}
