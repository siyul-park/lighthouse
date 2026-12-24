use lighthouse_model::{ColumnUnit, Position, byte_position, eol_of, squash, utf16_position};

fn at(line: u32, col: u32) -> Position {
    Position { line, col }
}

#[test]
fn byte_columns_invert_utf16_columns_and_count_code_points_on_request() {
    // `é` is 2 bytes and 1 unit; the emoji is 4 bytes, 2 units, 1 code point.
    let text = "ok\né😀x\n";
    for (bytes, units, points) in [(1, 1, 1), (3, 2, 2), (7, 4, 3)] {
        let by = |col, unit| byte_position(text, at(2, col), unit);
        assert_eq!(by(units, ColumnUnit::Utf16), at(2, bytes));
        assert_eq!(by(points, ColumnUnit::CodePoints), at(2, bytes));
        assert_eq!(by(bytes, ColumnUnit::Bytes), at(2, bytes));
        assert_eq!(utf16_position(text, at(2, bytes)), at(2, units));
    }
}

#[test]
fn a_column_past_the_line_is_clamped_and_a_missing_line_is_left_alone() {
    let text = "ab\n";
    assert_eq!(byte_position(text, at(1, 99), ColumnUnit::Utf16), at(1, 3));
    assert_eq!(byte_position(text, at(9, 4), ColumnUnit::Utf16), at(9, 4));
}

#[test]
fn squash_turns_runs_of_whitespace_into_one_space() {
    assert_eq!(squash("  a \n\t b  c "), "a b c");
    assert_eq!(squash(" \n"), "");
}

#[test]
fn the_line_ending_of_a_text_is_the_one_most_of_its_lines_end_in() {
    assert_eq!(eol_of("a\r\nb\r\nc\n"), "\r\n");
    assert_eq!(eol_of("a\nb\r\nc\n"), "\n");
    assert_eq!(eol_of("no break"), "\n");
    assert_eq!(eol_of(""), "\n");
}

#[test]
fn a_column_of_the_first_line_does_not_count_the_byte_order_mark() {
    let text = "\u{feff}é x\n";
    let (bytes, units) = (at(1, 4), at(1, 3));

    assert_eq!(utf16_position(text, bytes), units);
    assert_eq!(byte_position(text, units, ColumnUnit::Utf16), bytes);
}
