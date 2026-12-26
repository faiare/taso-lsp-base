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
