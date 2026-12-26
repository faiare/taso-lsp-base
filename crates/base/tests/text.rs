//! `taso_lsp_base::text` の結合試験。

use lsp_types::{
    DidChangeTextDocumentParams, DidOpenTextDocumentParams, Position, Range,
    TextDocumentContentChangeEvent,
};
use serde_json::Value;
use taso_lsp_base::position::Encoding;
use taso_lsp_base::text::Text;
use taso_lsp_base::transport::{Marked, read};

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

/// 片側を含まない変更を 1 つ当てる。
fn apply(text: &mut Text, encoding: Encoding, change: &TextDocumentContentChangeEvent) {
    text.apply(encoding, std::slice::from_ref(change), &Marked::default());
}

#[test]
fn changes_are_applied_in_the_chosen_unit() {
    let mut text = Text::from(TEXT.to_owned());
    apply(&mut text, Encoding::Utf16, &change(Some([1, 3, 1, 5]), "b"));
    assert_eq!(text.as_str(), "query\r\n$aあb = 1;\n\n終");
    apply(&mut text, Encoding::Utf8, &change(Some([1, 2, 1, 5]), ""));
    assert_eq!(text.as_str(), "query\r\n$ab = 1;\n\n終");
    apply(&mut text, Encoding::Utf16, &change(Some([0, 5, 2, 0]), " "));
    assert_eq!(text.as_str(), "query \n終");
    // 終わりが始まりより前にある、壊れた範囲。
    apply(&mut text, Encoding::Utf16, &change(Some([0, 5, 0, 1]), "!"));
    assert_eq!(text.as_str(), "query! \n終");
    apply(&mut text, Encoding::Utf16, &change(None, "全体"));
    assert_eq!(text.as_str(), "全体");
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
        let mut text = Text::from("a😀b😁c".to_owned());
        apply(&mut text, Encoding::Utf16, &change(Some(range), inserted));
        assert_eq!(text.as_str(), expected, "{range:?} {inserted:?}");
    }
}

#[test]
fn halves_that_meet_become_one_character() {
    // 「😀」の上位と「😁」の下位が隣り合うと、「😁」になる。
    let mut text = Text::from("a😀😁b".to_owned());
    apply(&mut text, Encoding::Utf16, &change(Some([0, 2, 0, 4]), ""));
    assert_eq!(text.as_str(), "a😁b");
}

#[test]
fn both_ends_inside_surrogate_pairs_on_different_lines_are_kept() {
    let mut text = Text::from("a😀b\nc😁d".to_owned());
    apply(&mut text, Encoding::Utf16, &change(Some([0, 2, 1, 2]), "x"));
    assert_eq!(text.as_str(), "a\u{FFFD}x\u{FFFD}d");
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
                let mut text = Text::from(original.to_owned());
                apply(&mut text, Encoding::Utf16, &change);
                assert_eq!(
                    text.as_str(),
                    String::from_utf16_lossy(&expected),
                    "{start}..{end} {inserted:?}"
                );
            }
        }
    }
}

/// UTF-16 の列を、JSON の文字列の中身にする。対のないサロゲートは `\uXXXX` で書く。
/// `escape` なら、ASCII でない文字も `\uXXXX` で書く。
fn json_string(units: &[u16], escape: bool) -> String {
    let hex = |unit: u16| format!("\\u{unit:04x}");
    char::decode_utf16(units.iter().copied())
        .map(|decoded| match decoded {
            Ok(character @ ('"' | '\\')) => format!("\\{character}"),
            Ok(character) if character < ' ' || (escape && !character.is_ascii()) => {
                let mut pair = [0; 2];
                let units = character.encode_utf16(&mut pair);
                units.iter().map(|&unit| hex(unit)).collect()
            }
            Ok(character) => character.to_string(),
            Err(lone) => hex(lone.unpaired_surrogate()),
        })
        .collect()
}

/// 知らせを JSON のバイト列にして [`read`] に通し、`params` と片側のもとの値を返す。
fn notified(method: &str, params: &str) -> (Value, Marked) {
    let body = format!(r#"{{"jsonrpc":"2.0","method":"{method}","params":{params}}}"#);
    let bytes = format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes();
    let incoming = read(&mut bytes.as_slice()).unwrap().unwrap();
    match incoming.message {
        lsp_server::Message::Notification(sent) => (sent.params, incoming.marked),
        other => panic!("{body}: {other:?}"),
    }
}

/// `escaped`（JSON の文字列の中身）を内容にした `didOpen`。
fn opened(escaped: &str) -> Text {
    let params = format!(
        r#"{{"textDocument":{{"uri":"file:///a.php","languageId":"php","version":1,"text":"{escaped}"}}}}"#
    );
    let (params, marked) = notified("textDocument/didOpen", &params);
    let params: DidOpenTextDocumentParams = serde_json::from_value(params).unwrap();
    Text::open(params.text_document.text, &marked)
}

/// JSON の `contentChanges` の 1 つ。`escaped` は JSON の文字列の中身。
fn content_change(range: Option<[u32; 4]>, escaped: &str) -> String {
    let range = range.map_or_else(String::new, |[line, column, end_line, end_column]| {
        format!(
            r#""range":{{"start":{{"line":{line},"character":{column}}},"end":{{"line":{end_line},"character":{end_column}}}}},"#
        )
    });
    format!(r#"{{{range}"text":"{escaped}"}}"#)
}

/// 1 つの `didChange` で、`changes` を当てる。
fn changed(text: &mut Text, encoding: Encoding, changes: &[String]) {
    let params = format!(
        r#"{{"textDocument":{{"uri":"file:///a.php","version":2}},"contentChanges":[{}]}}"#,
        changes.join(",")
    );
    let (params, marked) = notified("textDocument/didChange", &params);
    let params: DidChangeTextDocumentParams = serde_json::from_value(params).unwrap();
    text.apply(encoding, &params.content_changes, &marked);
}

/// UTF-16 の相手の `didChange`。変更は、範囲と JSON の文字列の中身。
fn edit(text: &mut Text, changes: &[(Option<[u32; 4]>, &str)]) {
    let changes: Vec<String> = changes
        .iter()
        .map(|&(range, escaped)| content_change(range, escaped))
        .collect();
    changed(text, Encoding::Utf16, &changes);
}

/// `text` が、相手の持つ `units` と同じに見えること。
#[track_caller]
fn assert_same(text: &Text, units: &[u16], context: &str) {
    assert_eq!(text.as_str(), String::from_utf16_lossy(units), "{context}");
    let lone = char::decode_utf16(units.iter().copied()).any(|decoded| decoded.is_err());
    assert_eq!(text.has_halves(), lone, "{context}");
}

#[track_caller]
fn assert_text(text: &Text, shown: &str, halves: bool) {
    assert_eq!(text.as_str(), shown);
    assert_eq!(text.has_halves(), halves, "{shown:?}");
}

#[test]
fn a_text_without_marks_has_no_halves() {
    assert_text(&Text::default(), "", false);
    assert_text(&Text::from("\u{FFFD}😀".to_owned()), "\u{FFFD}😀", false);
    let text = Text::open("a\u{FFFD}".to_owned(), &Marked::default());
    assert_text(&text, "a\u{FFFD}", false);
    assert_eq!(text, Text::from("a\u{FFFD}".to_owned()));
}

#[test]
fn a_document_opened_with_a_half_is_completed_by_an_edit() {
    let mut text = opened(r"a\ud83db");
    assert_text(&text, "a\u{FFFD}b", true);
    edit(&mut text, &[(Some([0, 2, 0, 2]), r"\ude01")]);
    assert_text(&text, "a😁b", false);
}

/// issue の再現。
#[test]
fn replacing_the_low_half_changes_the_character() {
    let mut text = opened(r"<?php\nfunction 😀() {}\n");
    edit(&mut text, &[(Some([1, 10, 1, 11]), r"\ude01")]);
    assert_text(&text, "<?php\nfunction 😁() {}\n", false);
}

#[test]
fn deleting_the_low_half_and_inserting_another_later_changes_the_character() {
    let mut text = opened(r"<?php\nfunction 😀() {}\n");
    edit(&mut text, &[(Some([1, 10, 1, 11]), "")]);
    assert_text(&text, "<?php\nfunction \u{FFFD}() {}\n", true);
    edit(&mut text, &[(Some([1, 10, 1, 10]), r"\ude01")]);
    assert_text(&text, "<?php\nfunction 😁() {}\n", false);
}

#[test]
fn a_high_half_that_arrives_before_a_low_half_completes_it() {
    let mut text = opened("a😀b");
    edit(&mut text, &[(Some([0, 1, 0, 2]), "")]);
    assert_text(&text, "a\u{FFFD}b", true);
    edit(&mut text, &[(Some([0, 1, 0, 1]), r"\ud83d")]);
    assert_text(&text, "a😀b", false);
}

#[test]
fn halves_from_separate_notifications_meet_when_the_text_between_is_deleted() {
    let mut text = opened("ab\\nc");
    edit(&mut text, &[(Some([0, 1, 0, 1]), r"\ud83d")]);
    edit(&mut text, &[(Some([1, 1, 1, 1]), r"\ude01")]);
    assert_text(&text, "a\u{FFFD}b\nc\u{FFFD}", true);
    edit(&mut text, &[(Some([0, 2, 1, 1]), "")]);
    assert_text(&text, "a😁", false);
}

#[test]
fn halves_in_the_wrong_order_stay_apart() {
    let mut text = opened(r"\ude01");
    edit(&mut text, &[(Some([0, 1, 0, 1]), r"\ud83d")]);
    assert_text(&text, "\u{FFFD}\u{FFFD}", true);
}

/// 片側のもとの値の見分けに使いそうな、私用領域の文字と本物の `U+FFFD`。
/// `U+E03D` と `U+E601` は、`U+D83D` と `U+DE01` に対応する場所にある。
#[test]
fn real_replacement_and_private_use_characters_are_not_halves() {
    let real = "\u{FFFD}\u{E000}\u{E03D}\u{E601}\u{E7FF}";
    let units: Vec<u16> = real.encode_utf16().collect();
    for escape in [false, true] {
        let real_json = json_string(&units, escape);
        // 片側のないメッセージ。
        let mut text = opened(&real_json);
        assert_text(&text, real, false);
        edit(&mut text, &[(Some([0, 0, 0, 0]), &real_json)]);
        assert_text(&text, &real.repeat(2), false);

        // 片側と同じメッセージの中。
        let mut text = opened(&format!(r"{real_json}\ud83d|{real_json}"));
        assert_text(&text, &format!("{real}\u{FFFD}|{real}"), true);
        // 本物の文字の後ろや前に片側を足しても、本物は組にならない。
        edit(&mut text, &[(Some([0, 1, 0, 1]), r"\ude01")]);
        edit(&mut text, &[(Some([0, 0, 0, 0]), r"\ud83d")]);
        let mut expected: Vec<u16> = vec![0xD83D, units[0], 0xDE01];
        expected.extend(&units[1..]);
        expected.extend([0xD83D, u16::from(b'|')]);
        expected.extend(&units);
        assert_same(&text, &expected, "before and after");

        // 片側を足す変更の中の本物の文字。
        let mut text = opened("");
        edit(
            &mut text,
            &[(None, &format!(r"\ud83d{real_json}\ude01{real_json}"))],
        );
        assert_text(&text, &format!("\u{FFFD}{real}\u{FFFD}{real}"), true);
    }
}

#[test]
fn each_change_of_a_notification_keeps_its_own_halves() {
    let mut text = opened(r"|\n|\n|");
    edit(
        &mut text,
        &[
            (Some([0, 0, 0, 0]), r"\ud83d"),
            (Some([1, 0, 1, 0]), "x\u{FFFD}"),
            (Some([2, 0, 2, 0]), r"\ud800"),
        ],
    );
    assert_text(&text, "\u{FFFD}|\nx\u{FFFD}|\n\u{FFFD}|", true);
    // それぞれの片側の値は、相方を足すと分かる。
    edit(&mut text, &[(Some([0, 1, 0, 1]), r"\ude00")]);
    edit(&mut text, &[(Some([2, 1, 2, 1]), r"\udc00")]);
    assert_text(&text, "😀|\nx\u{FFFD}|\n\u{10000}|", false);
}

#[test]
fn later_changes_of_a_notification_are_ranges_of_the_changed_document() {
    let mut text = opened("abc");
    edit(
        &mut text,
        &[
            (Some([0, 0, 0, 0]), r"1\n2\n\ud83d"),
            // 前の変更で 3 行になった後の位置。
            (Some([2, 1, 2, 2]), r"\ude01"),
            (Some([0, 0, 1, 0]), ""),
        ],
    );
    assert_text(&text, "2\n😁bc", false);
}

#[test]
fn a_change_without_a_range_forgets_the_halves() {
    let mut text = opened(r"a\ud83d");
    edit(&mut text, &[(None, "\u{FFFD}\u{FFFD}")]);
    assert_text(&text, "\u{FFFD}\u{FFFD}", false);
    edit(&mut text, &[(Some([0, 1, 0, 1]), r"\ude01")]);
    assert_text(&text, "\u{FFFD}\u{FFFD}\u{FFFD}", true);
    edit(&mut text, &[(None, "")]);
    assert_text(&text, "", false);

    // 同じ通知の中で、置き換えの前後に片側がある。
    edit(
        &mut text,
        &[
            (None, r"\ud800"),
            (None, r"\ud83d"),
            (Some([0, 1, 0, 1]), r"\ude01"),
        ],
    );
    assert_text(&text, "😁", false);
}

#[test]
fn a_reversed_range_with_halves_is_an_insertion_at_its_start() {
    let mut text = opened("a😀b");
    edit(&mut text, &[(Some([0, 2, 0, 0]), r"\ude01")]);
    assert_same(
        &text,
        &[0x61, 0xD83D, 0xDE01, 0xDE00, 0x62],
        "reversed range",
    );
}

#[test]
fn ordinary_changes_in_utf8_are_applied() {
    let mut text = opened(r"aあ😀b\n\u7d42");
    changed(
        &mut text,
        Encoding::Utf8,
        &[
            content_change(Some([0, 4, 0, 8]), "😁"),
            content_change(Some([0, 1, 0, 4]), ""),
            content_change(Some([1, 3, 1, 3]), "!"),
        ],
    );
    assert_text(&text, "a😁b\n終!", false);
}

/// 種を固定した乱数（xorshift）。失敗は、いつも同じ所で起きる。
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % u64::try_from(limit).unwrap()).unwrap()
    }

    /// `most` 個までの断片をつないだ UTF-16 の列。
    fn units(&mut self, most: usize) -> Vec<u16> {
        const PIECES: [&[u16]; 18] = [
            &[0x61],
            &[0x62],
            &[0x22],
            &[0x5C],
            &[0x0A],
            &[0x3042],
            &[0xD83D, 0xDE00],
            &[0xD83D],
            &[0xD800],
            &[0xDBFF],
            &[0xDE01],
            &[0xDC00],
            &[0xDFFF],
            &[0xFFFD],
            &[0xE000],
            &[0xE03D],
            &[0xE601],
            &[0xE7FF],
        ];
        let count = self.below(most + 1);
        (0..count)
            .flat_map(|_| PIECES[self.below(PIECES.len())])
            .copied()
            .collect()
    }
}

/// `at` の行と列。
fn line_and_column(units: &[u16], at: usize) -> [u32; 2] {
    let before = &units[..at];
    let newline = |unit: &u16| *unit == u16::from(b'\n');
    let line = before.iter().filter(|unit| newline(unit)).count();
    let start = before
        .iter()
        .rposition(newline)
        .map_or(0, |found| found + 1);
    [line, at - start].map(|number| u32::try_from(number).unwrap())
}

/// 行と列の指す場所。足りなければ、行末か末尾。
fn offset_of(units: &[u16], [line, column]: [u32; 2]) -> usize {
    let mut lines = units.split(|&unit| unit == u16::from(b'\n'));
    let mut start = 0;
    for _ in 0..line {
        start += lines.next().map_or(0, |found| found.len() + 1);
    }
    lines.next().map_or(units.len(), |found| {
        start + found.len().min(usize::try_from(column).unwrap())
    })
}

/// 範囲の端。ときどき、行や列が足りない。
fn random_end(random: &mut Random, units: &[u16]) -> [u32; 2] {
    let at = random.below(units.len() + 1);
    let [line, column] = line_and_column(units, at);
    match random.below(20) {
        0 => [line, column + 50],
        1 => [line + 50, column],
        _ => [line, column],
    }
}

fn is_split_pair(units: &[u16], at: usize) -> bool {
    at > 0
        && at < units.len()
        && (0xD800..0xDC00).contains(&units[at - 1])
        && (0xDC00..0xE000).contains(&units[at])
}

/// 変更を 1 つ作り、相手の列 `units` にも当てる。
fn random_change(random: &mut Random, units: &mut Vec<u16>, joined: &mut usize) -> String {
    let inserted = random.units(4);
    let escaped = json_string(&inserted, random.below(2) == 0);
    // 長くなりすぎたら、全体を置き換える。
    if units.len() > 60 || random.below(25) == 0 {
        *units = inserted;
        return content_change(None, &escaped);
    }
    let start = random_end(random, units);
    let end = match random.below(4) {
        // どこでもよい。壊れた範囲にもなる。
        0 => random_end(random, units),
        // 近く。
        _ => {
            let near = (offset_of(units, start) + random.below(4)).min(units.len());
            line_and_column(units, near)
        }
    };
    let from = offset_of(units, start);
    let to = offset_of(units, end).max(from);
    let after = from + inserted.len();
    units.splice(from..to, inserted);
    if from != to || from != after {
        *joined += usize::from(is_split_pair(units, from));
        if after != from {
            *joined += usize::from(is_split_pair(units, after));
        }
    }
    content_change(Some([start[0], start[1], end[0], end[1]]), &escaped)
}

#[test]
fn random_edits_match_the_editor() {
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let (mut joined, mut with_halves, mut without_halves) = (0, 0, 0);
    for document in 0..200 {
        let mut units = random.units(12);
        let mut text = opened(&json_string(&units, random.below(2) == 0));
        assert_same(&text, &units, &format!("document {document}"));
        for notification in 0..30 {
            let count = 1 + random.below(4);
            let changes: Vec<String> = (0..count)
                .map(|_| random_change(&mut random, &mut units, &mut joined))
                .collect();
            changed(&mut text, Encoding::Utf16, &changes);
            let context = format!("document {document} notification {notification}: {changes:?}");
            assert_same(&text, &units, &context);
            if text.has_halves() {
                with_halves += 1;
            } else {
                without_halves += 1;
            }
        }
    }
    // 乱数が、確かめたい場面を作れていること。
    assert!(joined > 100, "{joined}");
    assert!(with_halves > 500, "{with_halves}");
    assert!(without_halves > 500, "{without_halves}");
}
