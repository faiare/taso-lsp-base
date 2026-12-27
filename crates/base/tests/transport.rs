//! `taso_lsp_base::transport` の結合試験。

use std::io::{self, BufReader, Read};

use lsp_server::{Message, Notification, Request, RequestId, Response};
use serde_json::{Value, json};
use taso_lsp_base::transport::{Incoming, Outgoing, read};

const NEXT: &str = r#"{"jsonrpc":"2.0","method":"next"}"#;

fn framed(body: &str) -> Vec<u8> {
    format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
}

fn json_of(message: &Message) -> Value {
    serde_json::to_value(message).unwrap()
}

/// 次に読めるのが `next` の知らせだけで、その後は終わりであること。
fn assert_only_next_is_left(input: &mut &[u8], context: &str) {
    match read(input) {
        Ok(Some(Incoming {
            message: Message::Notification(sent),
            ..
        })) => assert_eq!(sent.method, "next", "{context}"),
        other => panic!("{context}: {other:?}"),
    }
    let end = read(input);
    assert!(matches!(end, Ok(None)), "{context}: {end:?}");
}

/// `escaped`（JSON の文字列の中身）を持つ知らせを読み、その文字列を返す。
fn decoded(escaped: &str) -> String {
    let body = format!(r#"{{"jsonrpc":"2.0","method":"m","params":["{escaped}"]}}"#);
    match read(&mut framed(&body).as_slice()) {
        Ok(Some(Incoming {
            message: Message::Notification(sent),
            ..
        })) => sent.params[0].as_str().unwrap().to_owned(),
        other => panic!("{escaped}: {other:?}"),
    }
}

#[test]
fn broken_messages_are_invalid_data_and_the_next_message_is_read() {
    for broken in [
        framed("{"),
        framed("[1]"),
        framed(""),
        b"Content-Length: 18446744073709551616\r\n\r\n".to_vec(),
        b"Content-Length: 99999999999999999999999\r\n\r\n".to_vec(),
        b"Content-Length: -1\r\n\r\n".to_vec(),
        b"Content-Type: a\r\n\r\n".to_vec(),
    ] {
        let context = String::from_utf8_lossy(&broken).into_owned();
        let bytes = [broken, framed(NEXT)].concat();
        let mut input = bytes.as_slice();

        let error = read(&mut input).expect_err(&context);
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{context}");
        assert_only_next_is_left(&mut input, &context);
    }
}

#[test]
fn unreadable_header_lines_are_skipped_wherever_they_are() {
    let length = format!("Content-Length: {}\r\n", NEXT.len());
    let length = length.as_bytes();
    for line in [
        &b"a\n"[..],
        b"a\r\n",
        b"\xff: 1\r\n",
        b"\xff\xfe\r\n",
        b"no colon here\r\n",
    ] {
        let context = String::from_utf8_lossy(line).into_owned();
        for header in [[line, length].concat(), [length, line].concat()] {
            let message = [&header[..], b"\r\n", NEXT.as_bytes()].concat();
            let bytes = [message, framed(NEXT)].concat();
            let mut input = bytes.as_slice();

            let first = read(&mut input);
            assert!(matches!(first, Ok(Some(_))), "{context}: {first:?}");
            assert_only_next_is_left(&mut input, &context);
        }
    }
}

#[test]
fn header_names_are_case_insensitive() {
    for name in ["content-length", "CONTENT-LENGTH", "Content-length"] {
        let bytes = format!("{name}: {}\r\n\r\n{NEXT}", NEXT.len());
        assert_only_next_is_left(&mut bytes.as_bytes(), name);
    }
}

#[test]
fn an_input_closed_in_the_middle_of_a_message_has_no_message() {
    for bytes in [
        "",
        "Content-",
        "Content-Length: 5",
        "Content-Length: 5\r\n",
        "Content-Length: 5\r\n\r\n",
        "Content-Length: 5\r\n\r\n{",
    ] {
        let message = read(&mut bytes.as_bytes());
        assert!(matches!(message, Ok(None)), "{bytes:?}: {message:?}");
    }
}

#[test]
fn a_huge_length_with_a_short_body_has_no_message() {
    for length in ["100", "9999999999999999", "18446744073709551615"] {
        let bytes = format!("Content-Length: {length}\r\n\r\n{{}}");
        let message = read(&mut bytes.as_bytes());
        assert!(matches!(message, Ok(None)), "{length}: {message:?}");
    }
}

/// 読むと、いつも失敗する入力。
struct Failing;

impl Read for Failing {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::ErrorKind::ConnectionReset.into())
    }
}

#[test]
fn errors_of_the_input_are_returned_as_they_are() {
    for sent in ["", "Content-Len", "Content-Length: 10\r\n\r\n{"] {
        let mut input = BufReader::new(sent.as_bytes().chain(Failing));
        let error = read(&mut input).expect_err(sent);
        assert_eq!(error.kind(), io::ErrorKind::ConnectionReset, "{sent:?}");
    }
}

#[test]
fn unpaired_surrogates_are_read_as_one_replacement_character_each() {
    for (escaped, expected) in [
        (r"\ud800", "\u{FFFD}"),
        (r"\uD800", "\u{FFFD}"),
        (r"\uDE00", "\u{FFFD}"),
        (r"a\ud800b", "a\u{FFFD}b"),
        (r"a\udc00b", "a\u{FFFD}b"),
        // 対になる下位の前に上位が 2 つあれば、前の 1 つだけ。
        (r"\ud800\ud83d\ude00", "\u{FFFD}😀"),
        (r"\ud83d\ud83d\ude00\ude00", "\u{FFFD}😀\u{FFFD}"),
        // 順が逆なら、別々に。
        (r"\udc00\ud800", "\u{FFFD}\u{FFFD}"),
        (r"\ud83d\n\ud83dあ", "\u{FFFD}\n\u{FFFD}あ"),
        (r"\ud83d\u0041\ud83d", "\u{FFFD}A\u{FFFD}"),
    ] {
        assert_eq!(decoded(escaped), expected, "{escaped}");
    }
}

#[test]
fn the_rest_of_a_message_with_a_lone_surrogate_is_unchanged() {
    assert_eq!(
        decoded(r"\ud800|\ud83d\ude00|\\ud800|\n\u3042|日本語"),
        "\u{FFFD}|😀|\\ud800|\nあ|日本語"
    );
    // エスケープされた逆スラッシュのすぐ後の、本物のエスケープ。
    assert_eq!(decoded(r"\\\ud800"), "\\\u{FFFD}");
    assert_eq!(
        decoded(r#"\\ud83d \\\ud83d \"\ud83d"#),
        "\\ud83d \\\u{FFFD} \"\u{FFFD}"
    );
}

#[test]
fn lone_surrogates_in_requests_and_responses_are_replacement_characters() {
    for body in [
        r#"{"jsonrpc":"2.0","id":1,"method":"m","params":["a\ud800"]}"#,
        r#"{"jsonrpc":"2.0","id":1,"result":["a\ud800"]}"#,
    ] {
        let message = read(&mut framed(body).as_slice()).unwrap().unwrap().message;
        let sent = match &message {
            Message::Request(request) => &request.params,
            Message::Response(_) => &json_of(&message)["result"],
            Message::Notification(_) => panic!("{body}: {message:?}"),
        };
        assert_eq!(sent, &json!(["a\u{FFFD}"]), "{body}");
    }
}

#[test]
fn broken_escapes_are_invalid_data_and_the_next_message_is_read() {
    let start = r#"{"jsonrpc":"2.0","method":"m","params":[""#;
    for end in [
        r"\",
        r"\ud8",
        r"\ud800",
        r"\ud800\",
        r#"\u日本語"]}"#,
        r#"\ud800\u日本語"]}"#,
    ] {
        let bytes = [framed(&format!("{start}{end}")), framed(NEXT)].concat();
        let mut input = bytes.as_slice();

        let error = read(&mut input).expect_err(end);
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{end}");
        assert_only_next_is_left(&mut input, end);
    }
}

#[test]
fn answers_are_read_like_responses_with_the_same_content() {
    for id in [RequestId::from(3), RequestId::from("a\"\\あ".to_owned())] {
        for result in [r#"["あ"]"#, "null", r#"{"a":[1,"\"😀"]}"#] {
            let value: Value = serde_json::from_str(result).unwrap();
            let response = Message::Response(Response::new_ok(id.clone(), value));
            let mut expected = Vec::new();
            Outgoing::Message(response).write(&mut expected).unwrap();
            let mut written = Vec::new();
            let answer = Outgoing::Answer {
                id: id.clone(),
                result: result.to_owned(),
            };
            answer.write(&mut written).unwrap();

            let expected = read(&mut expected.as_slice()).unwrap().unwrap().message;
            let written = read(&mut written.as_slice()).unwrap().unwrap().message;
            assert!(matches!(written, Message::Response(_)), "{written:?}");
            assert_eq!(json_of(&written), json_of(&expected), "{id} {result}");
        }
    }
}

#[test]
fn the_written_length_is_in_bytes() {
    let notice = Notification::new("m".to_owned(), ["あ😀"]);
    for outgoing in [
        Outgoing::Message(Message::Notification(notice)),
        Outgoing::Answer {
            id: RequestId::from("あ".to_owned()),
            result: r#""日本語""#.to_owned(),
        },
    ] {
        let mut written = Vec::new();
        outgoing.write(&mut written).unwrap();
        let written = String::from_utf8(written).unwrap();

        let (header, body) = written.split_once("\r\n\r\n").unwrap();
        let length = header
            .lines()
            .find_map(|line| line.strip_prefix("Content-Length: "))
            .unwrap();
        assert_eq!(length.parse::<usize>().unwrap(), body.len(), "{written}");
    }
}

#[test]
fn messages_written_one_after_another_are_read_back_in_order() {
    let messages = [
        Message::Request(Request::new(
            RequestId::from(1),
            "a".to_owned(),
            json!({ "text": "あ\r\n\r\n" }),
        )),
        Message::Notification(Notification::new("b".to_owned(), ["😀"])),
        Message::Response(Response::new_ok(RequestId::from(2), json!([]))),
    ];
    let mut written = Vec::new();
    for message in &messages {
        Outgoing::Message(message.clone())
            .write(&mut written)
            .unwrap();
    }
    let answer = Outgoing::Answer {
        id: RequestId::from(3),
        result: "true".to_owned(),
    };
    answer.write(&mut written).unwrap();
    Outgoing::Message(messages[1].clone())
        .write(&mut written)
        .unwrap();
    let answered = Message::Response(Response::new_ok(RequestId::from(3), json!(true)));

    let mut input = written.as_slice();
    for expected in messages.iter().chain([&answered, &messages[1]]) {
        let message = read(&mut input).unwrap().unwrap().message;
        assert_eq!(json_of(&message), json_of(expected));
    }
    assert!(read(&mut input).unwrap().is_none());
}

/// 本文つきで長さを間違えるときの、ふつうの本文。
const BROKEN: &str = r#"{"jsonrpc":"2.0","method":"broken","params":["a"]}"#;

const FOLLOWING: [&str; 5] = ["next0", "next1", "next2", "next3", "next4"];

fn numbered_body(method: &str) -> String {
    format!(r#"{{"jsonrpc":"2.0","method":"{method}"}}"#)
}

fn following_messages() -> Vec<u8> {
    FOLLOWING
        .iter()
        .flat_map(|method| framed(&numbered_body(method)))
        .collect()
}

/// `headers`（各行は `\r\n` で終わる）の後に、空行と `body` を続ける。
fn with_headers(headers: &str, body: &str) -> Vec<u8> {
    format!("{headers}\r\n{body}").into_bytes()
}

fn method_of(incoming: Incoming) -> String {
    match incoming.message {
        Message::Notification(sent) => sent.method,
        other => panic!("{other:?}"),
    }
}

/// 終わりまで読み、読めた method 名と InvalidData の回数を返す。
///
/// 1 回の読み取りは 1 バイト以上進むはずなので、回数はバイト数を超えない。
fn read_to_end(mut input: &[u8], context: &str) -> (Vec<String>, usize) {
    let mut methods = Vec::new();
    let mut errors = 0;
    for _ in 0..=input.len() {
        match read(&mut input) {
            Ok(Some(incoming)) => methods.push(method_of(incoming)),
            Ok(None) => return (methods, errors),
            Err(error) => {
                assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{context}");
                errors += 1;
            }
        }
    }
    panic!("{context}: the input does not end");
}

/// InvalidData が 1 度だけ返り、その後に `following` の 5 つが順に読めること。
fn assert_one_error_then_all_following(broken: &[u8], following: &[u8], context: &str) {
    let bytes = [broken, following].concat();
    let mut input = bytes.as_slice();

    let error = read(&mut input).expect_err(context);
    assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{context}");
    let (methods, errors) = read_to_end(input, context);
    assert_eq!(methods, FOLLOWING, "{context}");
    assert_eq!(errors, 0, "{context}");
}

/// 長さを読めないヘッダーの並び。
const UNREADABLE_LENGTHS: [&str; 6] = [
    "Content-Length: abc\r\n",
    "Content-Length: -1\r\n",
    "Content-Length: 18446744073709551616\r\n",
    "Content-Length: 99999999999999999999999\r\n",
    "Content-Type: application/vscode-jsonrpc\r\n",
    "X-Content-Length: 1\r\n",
];

#[test]
fn all_following_messages_are_read_after_a_body_of_unreadable_length() {
    for headers in UNREADABLE_LENGTHS {
        let broken = with_headers(headers, BROKEN);
        assert_one_error_then_all_following(&broken, &following_messages(), headers);
    }
}

#[test]
fn recovery_works_for_bodies_ending_in_brackets_or_containing_a_length_header() {
    for body in [
        r#"[{"jsonrpc":"2.0","method":"broken"}]"#,
        r#"{"jsonrpc":"2.0","method":"broken","params":["Content-Length: 5"]}"#,
        r#"{"jsonrpc":"2.0","method":"broken","params":["Content-Length: 5\r\n\r\n"]}"#,
        r#"["Content-Length: 5"]"#,
    ] {
        for headers in UNREADABLE_LENGTHS {
            let context = format!("{headers:?} {body}");
            let broken = with_headers(headers, body);
            assert_one_error_then_all_following(&broken, &following_messages(), &context);
        }
    }
}

#[test]
fn the_header_joined_to_a_leftover_body_is_found_in_any_case() {
    for name in ["content-length", "CONTENT-LENGTH", "Content-length"] {
        let following: Vec<u8> = FOLLOWING
            .iter()
            .flat_map(|method| {
                let body = numbered_body(method);
                with_headers(&format!("{name}: {}\r\n", body.len()), &body)
            })
            .collect();
        for headers in UNREADABLE_LENGTHS {
            let context = format!("{headers:?} {name}");
            let broken = with_headers(headers, BROKEN);
            assert_one_error_then_all_following(&broken, &following, &context);
        }
    }
}

#[test]
fn all_following_messages_are_read_after_a_length_shorter_than_the_body() {
    for length in [0, 1, BROKEN.len() / 2, BROKEN.len() - 1] {
        let broken = with_headers(&format!("Content-Length: {length}\r\n"), BROKEN);
        let context = format!("length {length}");
        assert_one_error_then_all_following(&broken, &following_messages(), &context);
    }
}

#[test]
fn the_next_header_is_found_after_a_length_cutting_just_before_a_length_header_in_a_string() {
    for name in ["Content-Length", "content-length"] {
        let body = format!(r#"{{"jsonrpc":"2.0","method":"broken","params":["abc {name}: 5"]}}"#);
        // 読み残しが本文の中の表記から始まり、次の本物のヘッダーと 1 行につながる長さ。
        let length = body.find(name).unwrap();
        let broken = with_headers(&format!("Content-Length: {length}\r\n"), &body);
        assert_one_error_then_all_following(&broken, &following_messages(), name);
    }
}

#[test]
fn only_the_overrun_messages_are_lost_after_a_length_longer_than_the_body() {
    let first = framed(&numbered_body(FOLLOWING[0])).len();
    let header = first - numbered_body(FOLLOWING[0]).len();
    // 食い込むバイト数と、失ってよいメッセージの数。
    for (overrun, lost) in [
        (1, 1),
        (10, 1),
        (header, 1),
        (header + 5, 1),
        (first - 1, 1),
        (first, 1),
        (first + 1, 2),
        (first + header + 5, 2),
    ] {
        let length = BROKEN.len() + overrun;
        let broken = with_headers(&format!("Content-Length: {length}\r\n"), BROKEN);
        let bytes = [broken, following_messages()].concat();
        let context = format!("overrun {overrun}");

        let (methods, errors) = read_to_end(&bytes, &context);

        assert!(errors >= 1, "{context}");
        // 読めたものは後ろから連続していて、食い込まれていないものをすべて含む。
        assert!(
            methods.len() >= FOLLOWING.len() - lost,
            "{context}: {methods:?}"
        );
        assert!(
            FOLLOWING.ends_with(&methods.iter().map(String::as_str).collect::<Vec<_>>()),
            "{context}: {methods:?}"
        );
    }
}

#[test]
fn a_similarly_named_header_is_not_taken_as_the_length() {
    for similar_first in [true, false] {
        let following: Vec<u8> = FOLLOWING
            .iter()
            .flat_map(|method| {
                let body = numbered_body(method);
                let length = format!("Content-Length: {}\r\n", body.len());
                let similar = "X-Content-Length: 1\r\n";
                let headers = if similar_first {
                    [similar, &length].concat()
                } else {
                    [&length, similar].concat()
                };
                with_headers(&headers, &body)
            })
            .collect();
        let context = format!("similar first: {similar_first}");

        let (methods, errors) = read_to_end(&following, &context);
        assert_eq!(methods, FOLLOWING, "{context}");
        assert_eq!(errors, 0, "{context}");

        // 読み残した本文の後でも同じ。
        let broken = with_headers("Content-Length: abc\r\n", BROKEN);
        assert_one_error_then_all_following(&broken, &following, &context);
    }
}

#[test]
fn all_following_messages_are_read_after_several_broken_messages_in_a_row() {
    let broken: Vec<u8> = UNREADABLE_LENGTHS
        .iter()
        .flat_map(|headers| with_headers(headers, BROKEN))
        .collect();
    let bytes = [broken, following_messages()].concat();

    let (methods, errors) = read_to_end(&bytes, "in a row");

    assert!(errors >= 1);
    assert_eq!(methods, FOLLOWING);
}

#[test]
fn an_input_of_only_broken_messages_comes_to_an_end() {
    for headers in UNREADABLE_LENGTHS {
        for body in [
            "",
            BROKEN,
            r#"["Content-Length: 5"]"#,
            "Content-Length: abc",
        ] {
            let context = format!("{headers:?} {body}");
            let bytes = with_headers(headers, body).repeat(20);

            let (methods, errors) = read_to_end(&bytes, &context);

            assert!(errors >= 1, "{context}");
            assert!(methods.is_empty(), "{context}: {methods:?}");
        }
    }
}
