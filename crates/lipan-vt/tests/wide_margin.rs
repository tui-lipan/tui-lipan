use lipan_vt::{CellAttrs, Terminal};

#[test]
fn wrapping_a_wide_glyph_keeps_the_occupied_margin() {
    // xterm 411 keeps a printable cell or complete pair at the margin.
    // Only an empty column becomes padding that disappears on reflow.
    for (before, first) in [("abcX", "abcX"), ("ab木", "ab木"), ("abc", "abc")] {
        let input = format!("{before}\x1b[4G文!");
        for rows in [1, 4] {
            for size in [1, input.len()] {
                let mut terminal = Terminal::new(rows, 4, 8);
                for part in input.as_bytes().chunks(size) {
                    terminal.feed(part);
                }
                let line = terminal.row(0).unwrap();
                assert!(line.wrapped());
                let attrs = line.cells()[3].attributes();
                assert_eq!(
                    attrs.contains(CellAttrs::LEADING_WIDE_CHAR_SPACER),
                    before == "abc",
                    "{before:?}"
                );
                assert_eq!(
                    attrs.contains(CellAttrs::WIDE_CHAR_SPACER),
                    before == "ab木"
                );
                assert_eq!(terminal.text().lines().next().unwrap(), first);
                terminal.resize(rows, 3);
                terminal.resize(rows, 10);
                assert_eq!(
                    terminal.text().lines().next().unwrap(),
                    format!("{first}文!")
                );
            }
        }
    }
}
