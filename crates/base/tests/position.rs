//! `taso_lsp_base::position` の結合試験。

use lsp_types::{Position, PositionEncodingKind, Range, TextDocumentContentChangeEvent};
use serde_json::{Value, json};
use taso_lsp_base::position::{Encoding, Positions};

const ENCODINGS: [Encoding; 2] = [Encoding::Utf8, Encoding::Utf16];

// 「あ」は UTF-8 で 3・UTF-16 で 1、「😀」は UTF-8 で 4・UTF-16 で 2。
const TEXT: &str = "query\r\n$aあ😀 = 1;\n\n終";

fn change(range: Option<[u32; 4]>, text: &str) -> TextDocumentContentChangeEvent {
    TextDocumentContentChangeEvent {
        range: range.map(|[line, column, end_line, end_column]| {
            Range::new(
                Position::new(line, column),
                Position::new(end_line, end_column),
            )
        }),
        range_length: None,
        text: text.into(),
    }
}

#[test]
fn every_character_round_trips() {
    for encoding in ENCODINGS {
        for (at, character) in TEXT.char_indices() {
            // 改行の `\r` の後ろには、カーソルを置けない。
            if character == '\n' && TEXT[..at].ends_with('\r') {
                continue;
            }
            let position = encoding.position(TEXT.as_bytes(), at);
            assert_eq!(encoding.offset(TEXT, position), at, "{encoding:?} {at}");
        }
        let end = encoding.position(TEXT.as_bytes(), TEXT.len());
        assert_eq!(encoding.offset(TEXT, end), TEXT.len(), "{encoding:?}");
    }
}

#[test]
fn many_positions_are_the_same_as_one_by_one() {
    let source = [TEXT.as_bytes(), b"\xe9 \n\xff"].concat();
    let ends = TEXT.char_indices().map(|(at, _)| at);
    let ends: Vec<usize> = ends.chain(TEXT.len()..=source.len() + 1).collect();
    for encoding in ENCODINGS {
        let positions = Positions::new(encoding, &source, ends.iter().rev().copied());
        for &at in &ends {
            assert_eq!(
                positions.position(at),
                encoding.position(&source, at),
                "{at}"
            );
        }
        for pair in ends.windows(2) {
            let range = pair[0]..pair[1];
            assert_eq!(
                positions.range(range.clone()),
                encoding.range(&source, range.clone()),
                "{encoding:?} {range:?}"
            );
        }
    }
}

#[test]
fn a_position_that_was_not_asked_for_is_the_next_one_that_was() {
    for encoding in ENCODINGS {
        let asked = [TEXT.len(), 2, TEXT.find(';').unwrap(), 2];
        let positions = Positions::new(encoding, TEXT.as_bytes(), asked);
        let one = |at| encoding.position(TEXT.as_bytes(), at);
        assert_eq!(positions.position(0), one(2));
        assert_eq!(positions.position(3), one(asked[2]));
        assert_eq!(positions.position(asked[2] + 1), one(TEXT.len()));
    }
}

#[test]
fn positions_of_no_offsets_are_the_default() {
    let positions = Positions::new(Encoding::Utf16, TEXT.as_bytes(), []);
    assert_eq!(positions.position(5), Position::default());
    assert_eq!(positions.range(1..9), Range::default());
}

#[test]
fn a_range_is_the_positions_of_its_ends() {
    for encoding in ENCODINGS {
        let start = TEXT.find('あ').unwrap();
        let end = TEXT.find('終').unwrap();
        let expected = Range::new(
            encoding.position(TEXT.as_bytes(), start),
            encoding.position(TEXT.as_bytes(), end),
        );
        assert_eq!(encoding.range(TEXT.as_bytes(), start..end), expected);
    }
}

#[test]
fn columns_are_counted_in_the_chosen_unit() {
    let at = TEXT.find(" = 1").unwrap();
    let position = |encoding: Encoding| encoding.position(TEXT.as_bytes(), at);
    assert_eq!(position(Encoding::Utf8), Position::new(1, 9));
    assert_eq!(position(Encoding::Utf16), Position::new(1, 5));
}

#[test]
fn positions_outside_the_text_are_clamped() {
    let offset = |line, column| Encoding::Utf16.offset(TEXT, Position::new(line, column));
    // `\r` の手前。
    assert_eq!(offset(0, 99), "query".len());
    // サロゲートペアの途中は、その文字の先頭。
    assert_eq!(offset(1, 4), TEXT.find('😀').unwrap());
    assert_eq!(offset(2, 5), TEXT.find('終').unwrap() - 1);
    assert_eq!(offset(3, 99), TEXT.len());
    assert_eq!(offset(99, 0), TEXT.len());
    assert_eq!(offset(u32::MAX, u32::MAX), TEXT.len());
    // UTF-8 の文字の途中。
    let middle = Encoding::Utf8.offset(TEXT, Position::new(1, 3));
    assert_eq!(middle, TEXT.find('あ').unwrap());
}

/// 改行の一部でない `\r` は、行の中の文字。後ろにも置ける。
#[test]
fn carriage_returns_without_a_newline_are_characters() {
    for (text, end) in [("a\r", 2), ("a\r\rb", 4), ("a\r\r\nb", 2)] {
        for encoding in ENCODINGS {
            assert_eq!(encoding.offset(text, Position::new(0, 99)), end, "{text:?}");
            for at in 0..=end {
                let position = encoding.position(text.as_bytes(), at);
                assert_eq!(position, Position::new(0, u32::try_from(at).unwrap()));
                assert_eq!(encoding.offset(text, position), at, "{text:?} {at}");
            }
        }
    }
}

#[test]
fn sources_that_are_not_utf8_have_positions() {
    assert_eq!(
        Encoding::Utf16.position(b"a\n\xe9b", 3),
        Position::new(1, 1)
    );
    assert_eq!(Encoding::Utf16.position(b"a", 9), Position::new(0, 1));
}

#[test]
fn changes_are_applied_in_the_chosen_unit() {
    let mut text = TEXT.to_owned();
    Encoding::Utf16.apply(&mut text, &change(Some([1, 3, 1, 5]), "b"));
    assert_eq!(text, "query\r\n$aあb = 1;\n\n終");
    Encoding::Utf8.apply(&mut text, &change(Some([1, 2, 1, 5]), ""));
    assert_eq!(text, "query\r\n$ab = 1;\n\n終");
    Encoding::Utf16.apply(&mut text, &change(Some([0, 5, 2, 0]), " "));
    assert_eq!(text, "query \n終");
    // 終わりが始まりより前にある、壊れた範囲。
    Encoding::Utf16.apply(&mut text, &change(Some([0, 5, 0, 1]), "!"));
    assert_eq!(text, "query! \n終");
    Encoding::Utf16.apply(&mut text, &change(None, "全体"));
    assert_eq!(text, "全体");
}

#[test]
fn a_half_left_of_a_surrogate_pair_becomes_a_replacement_character() {
    // 「😀」と「😁」は UTF-16 で 2。列 1〜3 と 4〜6 にある。
    for (range, inserted, expected) in [
        ([0, 1, 0, 2], "", "a\u{FFFD}b😁c"),
        ([0, 2, 0, 3], "", "a\u{FFFD}b😁c"),
        ([0, 2, 0, 2], "x", "a\u{FFFD}x\u{FFFD}b😁c"),
        ([0, 2, 0, 5], "x", "a\u{FFFD}x\u{FFFD}c"),
        // 終わりが始まりより前にある、壊れた範囲。
        ([0, 2, 0, 0], "x", "a\u{FFFD}x\u{FFFD}b😁c"),
        ([0, 5, 0, 2], "x", "a😀b\u{FFFD}x\u{FFFD}c"),
    ] {
        let mut text = "a😀b😁c".to_owned();
        Encoding::Utf16.apply(&mut text, &change(Some(range), inserted));
        assert_eq!(text, expected, "{range:?} {inserted:?}");
    }
}

#[test]
fn halves_that_meet_become_one_character() {
    // 「😀」の上位と「😁」の下位が隣り合うと、「😁」になる。
    let mut text = "a😀😁b".to_owned();
    Encoding::Utf16.apply(&mut text, &change(Some([0, 2, 0, 4]), ""));
    assert_eq!(text, "a😁b");
}

#[test]
fn both_ends_inside_surrogate_pairs_on_different_lines_are_kept() {
    let mut text = "a😀b\nc😁d".to_owned();
    Encoding::Utf16.apply(&mut text, &change(Some([0, 2, 1, 2]), "x"));
    assert_eq!(text, "a\u{FFFD}x\u{FFFD}d");
}

/// UTF-16 の相手は、絵文字の途中も範囲の端にできる。UTF-16 の並びで同じ編集をした結果と比べる。
#[test]
fn every_utf16_change_matches_the_editor() {
    let original = "a😀😁\nあ😀b\n\n😁";
    let units: Vec<u16> = original.encode_utf16().collect();
    let position = |at: usize| {
        let before = &units[..at];
        let newline = |unit: &u16| *unit == u16::from(b'\n');
        let line = before.iter().filter(|unit| newline(unit)).count();
        let start = before
            .iter()
            .rposition(newline)
            .map_or(0, |found| found + 1);
        Position::new(
            u32::try_from(line).unwrap(),
            u32::try_from(at - start).unwrap(),
        )
    };
    for start in 0..=units.len() {
        for end in 0..=units.len() {
            for inserted in ["", "x", "😀", "😂\n"] {
                // エディターの持つ UTF-16 の列を、そのまま切り貼りする。
                let mut expected = units.clone();
                expected.splice(start..end.max(start), inserted.encode_utf16());
                let mut change = change(None, inserted);
                change.range = Some(Range::new(position(start), position(end)));
                let mut text = original.to_owned();
                Encoding::Utf16.apply(&mut text, &change);
                assert_eq!(
                    text,
                    String::from_utf16_lossy(&expected),
                    "{start}..{end} {inserted:?}"
                );
            }
        }
    }
}

#[test]
fn utf8_is_chosen_only_when_accepted() {
    let choose = |accepted| Encoding::choose(&accepted);
    assert_eq!(choose(Value::Null), Encoding::Utf16);
    assert_eq!(choose(json!([])), Encoding::Utf16);
    assert_eq!(choose(json!("utf-8")), Encoding::Utf16);
    assert_eq!(choose(json!(["utf-32", "utf-16"])), Encoding::Utf16);
    assert_eq!(choose(json!(["utf-16", "utf-8"])), Encoding::Utf8);
}

#[test]
fn the_kind_names_the_encoding() {
    assert_eq!(Encoding::Utf8.kind(), PositionEncodingKind::UTF8);
    assert_eq!(Encoding::Utf16.kind(), PositionEncodingKind::UTF16);
}
