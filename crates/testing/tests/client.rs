//! `taso_lsp_testing::client` の結合試験。相手は、試験の書いたとおりに応える `taso-lsp-testing-fake`。

use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use taso_lsp_testing::client::{Client, at, place, project, uri, write_file};
use taso_lsp_testing::spec::{self, Answered, Checked};

fn pass(_: &Answered) -> Checked {
    Ok(())
}

fn fail_hover(answered: &Answered) -> Checked {
    spec::ensure(
        answered.method != "textDocument/hover",
        "機能の決まりに反する",
    )
}

/// 渡った位置を `seen[行:列,…]` の誤りにして返す。位置のない要求は通す。
fn report(answered: &Answered) -> Checked {
    let one = &answered.params["position"];
    let many = &answered.params["positions"];
    let positions: Vec<&Value> = spec::list(many)
        .chain((!one.is_null()).then_some(one))
        .collect();
    if positions.is_empty() {
        return Ok(());
    }
    let seen: Vec<String> = positions
        .iter()
        .map(|position| format!("{}:{}", position["line"], position["character"]))
        .collect();
    Err(format!("seen[{}]", seen.join(",")))
}

fn start(check: spec::CheckResult) -> Client {
    let command = Command::new(env!("CARGO_BIN_EXE_taso-lsp-testing-fake"));
    Client::start(command, "toml", check)
}

fn root() -> &'static Path {
    Path::new(env!("CARGO_TARGET_TMPDIR"))
}

/// `initialize` を済ませる。それが番号 1 を使うので、次の要求は 2。
fn ready_with(check: spec::CheckResult, capabilities: &Value) -> Client {
    let mut client = start(check);
    client.initialize(root(), capabilities);
    client
}

fn ready() -> Client {
    ready_with(pass, &json!({}))
}

fn answer(id: i64, result: &Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()
}

fn refusal(id: i64) -> String {
    let error = json!({"code": -32603, "message": "no"});
    json!({"jsonrpc": "2.0", "id": id, "error": error}).to_string()
}

fn notice(method: &str, params: &Value) -> String {
    json!({"jsonrpc": "2.0", "method": method, "params": params}).to_string()
}

fn log_message(text: &str) -> String {
    notice("window/logMessage", &json!({"type": 3, "message": text}))
}

fn sends(bodies: &[String]) -> Value {
    json!({"fake": {"send": bodies}})
}

fn panic_message(action: impl FnOnce()) -> String {
    let payload = catch_unwind(AssertUnwindSafe(action)).expect_err("panic しない");
    payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap_or_default()
        .to_owned()
}

/// 相手に届いた本文。
fn received_by_server(client: &mut Client) -> Vec<Value> {
    client
        .finish()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn of_method<'a>(bodies: &'a [Value], method: &str) -> Vec<&'a Value> {
    bodies
        .iter()
        .filter(|body| body["method"] == method)
        .collect()
}

/// 1 つだけ届いた `method` の本文。`params` が仕様の型かも確かめる。
fn only<'a>(bodies: &'a [Value], method: &str) -> &'a Value {
    let found = of_method(bodies, method);
    assert_eq!(found.len(), 1, "{method}: {bodies:?}");
    let definition = spec::request(method).or_else(|| spec::notification(method));
    if let Some(name) = definition.and_then(|found| found["params"]["name"].as_str()) {
        let checked = spec::check(name, &found[0]["params"]);
        assert!(checked.is_ok(), "{method}: {checked:?}");
    }
    assert_eq!(found[0]["jsonrpc"], "2.0");
    found[0]
}

#[test]
fn initialize_tells_the_language_and_then_says_initialized() {
    let mut client = start(pass);
    let capabilities = json!({"workspace": {"applyEdit": true}});
    let answered = client.initialize(root(), &capabilities);
    assert_eq!(answered, json!({"capabilities": {}}));
    let bodies = received_by_server(&mut client);
    let initialize = only(&bodies, "initialize");
    assert_eq!(initialize["id"], 1);
    assert_eq!(initialize["params"]["locale"], "ja");
    assert_eq!(initialize["params"]["capabilities"], capabilities);
    assert!(initialize.to_string().contains(&uri(root())));
    assert!(only(&bodies, "initialized").get("id").is_none());
    assert_eq!(bodies[0]["method"], "initialize");
    assert_eq!(bodies[1]["method"], "initialized");
}

#[test]
fn initialize_in_writes_the_locale_only_when_there_is_one() {
    for locale in [Some("en-US"), None] {
        let mut client = start(pass);
        client.initialize_in(locale, root(), &json!({}));
        let bodies = received_by_server(&mut client);
        let params = &only(&bodies, "initialize")["params"];
        assert_eq!(
            params.get("locale").and_then(Value::as_str),
            locale,
            "{params}"
        );
        only(&bodies, "initialized");
    }
}

#[test]
fn messages_are_sent_as_written() {
    let mut client = ready();
    assert_eq!(client.request("shutdown", &Value::Null), Value::Null);
    let params = json!({"command": "a"});
    let id = client.send("workspace/executeCommand", &params);
    assert_eq!(id, 3);
    assert_eq!(client.response(id)["result"], Value::Null);
    client.send_as(&json!("abc"), "shutdown", &Value::Null);
    assert_eq!(client.response_to(&json!("abc"))["id"], "abc");
    client.notify("$/setTrace", &json!({"value": "off"}));
    client.notify("$/none", &Value::Null);
    let written = r#"{"jsonrpc":"2.0","method":"$/written","params":{"a":"あ😀"}}"#;
    client.write(written);

    let bodies = received_by_server(&mut client);
    let shutdown = of_method(&bodies, "shutdown");
    assert_eq!(shutdown[0]["id"], 2);
    assert_eq!(shutdown[1]["id"], "abc");
    for body in &shutdown[..2] {
        assert!(body.get("params").is_none(), "{body}");
    }
    let command = only(&bodies, "workspace/executeCommand");
    assert_eq!(command["id"], 3);
    assert_eq!(command["params"], params);
    let trace = only(&bodies, "$/setTrace");
    assert_eq!(trace["params"], json!({"value": "off"}));
    assert!(trace.get("id").is_none());
    assert!(only(&bodies, "$/none").get("params").is_none());
    assert!(bodies.contains(&serde_json::from_str(written).unwrap()));
}

#[test]
fn documents_are_reported_with_their_contents() {
    let mut client = ready();
    let path = root().join("sent.toml");
    let other = root().join("other.txt");
    client.did_open(&path, "a = \"あ\"\r\n");
    client.did_open_as("plaintext", &other, "b");
    let full = json!([{"text": "c"}]);
    let part = json!([{
        "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}},
        "text": "d",
    }]);
    client.did_change(&path, &full);
    client.did_change(&path, &part);
    client.did_close(&path);
    client.file_changed(&other, 3);
    let bodies = received_by_server(&mut client);

    let opened = of_method(&bodies, "textDocument/didOpen");
    let first = &opened[0]["params"]["textDocument"];
    assert_eq!(first["uri"], uri(&path));
    assert_eq!(first["languageId"], "toml");
    assert_eq!(first["text"], "a = \"あ\"\r\n");
    assert_eq!(
        opened[1]["params"]["textDocument"]["languageId"],
        "plaintext"
    );
    for body in &opened {
        let checked = spec::check("DidOpenTextDocumentParams", &body["params"]);
        assert_eq!(checked, Ok(()));
    }

    let changed = of_method(&bodies, "textDocument/didChange");
    assert_eq!(changed.len(), 2);
    for (body, changes) in changed.iter().zip([&full, &part]) {
        let params = &body["params"];
        assert_eq!(spec::check("DidChangeTextDocumentParams", params), Ok(()));
        assert_eq!(params["textDocument"]["uri"], uri(&path));
        assert_eq!(&params["contentChanges"], changes);
    }

    let closed = only(&bodies, "textDocument/didClose");
    assert_eq!(closed["params"]["textDocument"]["uri"], uri(&path));
    let watched = only(&bodies, "workspace/didChangeWatchedFiles");
    assert_eq!(
        watched["params"]["changes"],
        json!([{"uri": uri(&other), "type": 3}])
    );
}

/// LSP の決まり: 文書の版は、変えるたびに増える。
#[test]
fn the_version_of_a_document_increases_with_every_change() {
    let mut client = ready();
    let path = root().join("versions.toml");
    client.did_open(&path, "a");
    client.did_change(&path, &json!([{"text": "b"}]));
    client.did_change(&path, &json!([{"text": "c"}]));
    let bodies = received_by_server(&mut client);
    let versions: Vec<i64> = bodies
        .iter()
        .filter_map(|body| body["params"]["textDocument"]["version"].as_i64())
        .collect();
    assert_eq!(versions.len(), 3);
    assert!(
        versions.windows(2).all(|pair| pair[0] < pair[1]),
        "{versions:?}"
    );
}

#[test]
fn other_messages_are_kept_in_order_while_waiting() {
    let mut client = ready_with(pass, &json!({"window": {"workDoneProgress": true}}));
    // サーバーの要求の番号は、こちらの番号と重なってもよい。
    let create = json!({
        "jsonrpc": "2.0", "id": 2, "method": "window/workDoneProgress/create",
        "params": {"token": 1},
    });
    let bodies = [
        log_message("a"),
        create.to_string(),
        log_message("b"),
        answer(2, &Value::Null),
    ];
    let id = client.send("shutdown", &sends(&bodies));
    assert_eq!(id, 2);
    assert_eq!(client.response(id)["id"], 2);
    let expected: Vec<Value> = bodies[..3]
        .iter()
        .map(|body| serde_json::from_str(body).unwrap())
        .collect();
    assert_eq!(client.others, expected);
}

#[test]
fn a_response_that_came_early_can_be_taken_later() {
    let mut client = ready();
    let first = client.send("textDocument/hover", &sends(&[]));
    let answers = [
        answer(3, &Value::Null),
        answer(2, &json!({"contents": "a"})),
    ];
    let second = client.send("shutdown", &sends(&answers));
    assert_eq!((first, second), (2, 3));
    assert_eq!(client.response(first)["result"]["contents"], "a");
    assert_eq!(client.response(second)["result"], Value::Null);
}

#[test]
fn receive_returns_the_next_message() {
    let mut client = ready();
    client.notify("$/go", &sends(&[log_message("a"), log_message("b")]));
    assert_eq!(client.receive()["params"]["message"], "a");
    assert_eq!(client.receive()["params"]["message"], "b");
}

/// `bodies` を送らせると、受け取るときに panic する。
fn assert_rejected(bodies: &[String]) {
    let mut client = ready();
    client.notify("$/go", &sends(bodies));
    let result = catch_unwind(AssertUnwindSafe(|| client.receive()));
    assert!(result.is_err(), "{bodies:?}");
}

#[test]
fn messages_against_the_specification_panic() {
    for body in [
        json!({"method": "window/logMessage", "params": {"type": 3, "message": ""}}),
        json!({"jsonrpc": "1.0", "method": "window/logMessage", "params": {"type": 3, "message": ""}}),
        json!({"jsonrpc": "2.0", "method": "window/logMessage", "params": {"type": 3, "message": ""},
            "extra": 1}),
        json!({"jsonrpc": "2.0", "method": "window/logMessage", "params": {"type": 3}}),
        json!({"jsonrpc": "2.0", "method": "window/none"}),
        json!({"jsonrpc": "2.0", "id": 1, "method": "workspace/diagnostic/refresh"}),
        // 待っていない応答。
        json!({"jsonrpc": "2.0", "id": 99, "result": null}),
    ] {
        assert_rejected(&[body.to_string()]);
    }
    assert_rejected(&["not json".to_owned()]);
}

/// `shutdown` に `body` を返させると、panic する。
fn assert_bad_answer(body: &Value) {
    let mut client = ready();
    let id = client.send("shutdown", &sends(&[body.to_string()]));
    let result = catch_unwind(AssertUnwindSafe(|| client.response(id)));
    assert!(result.is_err(), "{body}");
}

#[test]
fn responses_against_the_specification_panic() {
    let error = json!({"code": 1, "message": ""});
    for body in [
        json!({"id": 2, "result": null}),
        json!({"jsonrpc": "2.0", "id": 2, "result": null, "extra": 1}),
        json!({"jsonrpc": "2.0", "id": 2, "result": null, "error": error}),
        json!({"jsonrpc": "2.0", "id": 2}),
        json!({"jsonrpc": "2.0", "id": 2, "result": {}}),
        json!({"jsonrpc": "2.0", "id": 2, "error": {"code": 1}}),
        // 番号の型が違えば、別の番号。
        json!({"jsonrpc": "2.0", "id": "2", "result": null}),
    ] {
        assert_bad_answer(&body);
    }
}

#[test]
fn a_second_answer_to_the_same_request_panics() {
    let mut client = ready();
    let twice = [answer(2, &Value::Null), answer(2, &Value::Null)];
    let id = client.send("shutdown", &sends(&twice));
    client.response(id);
    panic_message(|| {
        client.receive();
    });
}

#[test]
fn a_server_that_ended_makes_receive_panic() {
    let mut client = ready();
    client.notify("exit", &Value::Null);
    panic_message(|| {
        client.receive();
    });
}

/// `initialize` に応える前に `first` を送らせる。
fn before_initialize(first: &str) -> Value {
    let bodies = [first.to_owned(), answer(1, &json!({"capabilities": {}}))];
    json!({
        "window": {"showMessage": {}},
        "experimental": sends(&bodies),
    })
}

#[test]
fn only_some_messages_may_come_before_the_answer_to_initialize() {
    let message = json!({"type": 3, "message": "a"});
    let question = json!({
        "jsonrpc": "2.0", "id": 1, "method": "window/showMessageRequest", "params": message,
    });
    for first in [
        notice("window/showMessage", &message),
        notice("window/logMessage", &message),
        notice("telemetry/event", &json!({})),
        question.to_string(),
    ] {
        let mut client = start(pass);
        client.initialize(root(), &before_initialize(&first));
        let expected: Value = serde_json::from_str(&first).unwrap();
        assert_eq!(client.others, [expected]);
    }

    let diagnostics = json!({"uri": "file:///a", "diagnostics": []});
    let early = notice("textDocument/publishDiagnostics", &diagnostics);
    let capabilities = before_initialize(&early);
    let mut client = start(pass);
    panic_message(|| {
        client.initialize(root(), &capabilities);
    });
}

#[test]
fn an_untitled_document_must_be_open() {
    let untitled = Path::new("untitled:Untitled-1");
    let range = json!({"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}});
    let location = |uri: &str| json!({"uri": uri, "range": range});
    let define = |client: &mut Client, id: i64, uri: &str| {
        let body = answer(id, &location(uri));
        let sent = client.send("textDocument/definition", &sends(&[body]));
        assert_eq!(sent, id);
        client.response(id)
    };

    let mut client = ready();
    client.did_open(untitled, "a");
    define(&mut client, 2, "untitled:Untitled-1");
    client.did_close(untitled);
    panic_message(|| {
        define(&mut client, 3, "untitled:Untitled-1");
    });

    let mut client = ready();
    panic_message(|| {
        define(&mut client, 2, "untitled:Untitled-1");
    });
}

#[test]
fn a_request_of_the_server_cannot_point_at_an_unopened_untitled_document() {
    let mut client = ready_with(pass, &json!({"workspace": {"applyEdit": true}}));
    let edit = json!({
        "jsonrpc": "2.0", "id": 1, "method": "workspace/applyEdit",
        "params": {"edit": {"changes": {"untitled:none": []}}},
    });
    client.notify("$/go", &sends(&[edit.to_string()]));
    panic_message(|| {
        client.receive();
    });
}

#[test]
fn an_error_of_the_extra_check_panics_with_its_reason() {
    let mut client = ready_with(fail_hover, &json!({}));
    client.request("shutdown", &Value::Null);
    let id = client.send("textDocument/hover", &json!({}));
    let message = panic_message(|| {
        client.response(id);
    });
    assert!(message.contains("機能の決まりに反する"), "{message}");
}

#[test]
fn an_error_response_is_returned_by_response_but_not_by_request() {
    let mut client = ready_with(fail_hover, &json!({}));
    let id = client.send("textDocument/hover", &sends(&[refusal(2)]));
    let response = client.response(id);
    assert_eq!(response["error"]["code"], -32603);
    assert!(response.get("result").is_none());
    panic_message(|| {
        client.request("shutdown", &sends(&[refusal(3)]));
    });
}

/// `text` を開いて、`positions` を尋ねたとき、`check_result` に渡る位置。
fn seen(client: &mut Client, path: &Path, positions: &[(u32, u32)]) -> String {
    let list: Vec<Value> = positions
        .iter()
        .map(|&(line, character)| json!({"line": line, "character": character}))
        .collect();
    let params = json!({"textDocument": {"uri": uri(path)}, "positions": list});
    let id = client.send("textDocument/selectionRange", &params);
    panic_message(|| {
        client.response(id);
    })
}

fn assert_seen(encodings: &Value, text: &str, asked: &[(u32, u32)], expected: &str) {
    let capabilities = json!({"general": {"positionEncodings": encodings}});
    let mut client = ready_with(report, &capabilities);
    let path = root().join("positions.toml");
    client.did_open(&path, text);
    let message = seen(&mut client, &path, asked);
    assert!(
        message.contains(expected),
        "{encodings} {text:?}: {message}"
    );
}

#[test]
fn positions_past_the_end_are_corrected_for_the_extra_check() {
    let text = "a😀b\r\nあ\n";
    let asked = [(0, 99), (0, 1), (1, 99), (2, 5), (9, 0), (9, 99)];
    let utf16 = "seen[0:4,0:1,1:1,2:0,2:0,2:0]";
    assert_seen(&json!(["utf-16"]), text, &asked, utf16);
    let utf8 = "seen[0:6,0:1,1:3,2:0,2:0,2:0]";
    assert_seen(&json!(["utf-8", "utf-16"]), text, &asked, utf8);
    // 改行で終わらない内容。
    let asked = [(5, 0)];
    assert_seen(&json!(["utf-16"]), "ab\nあい", &asked, "seen[1:2]");
    assert_seen(&json!(["utf-8"]), "ab\nあい", &asked, "seen[1:6]");
}

#[test]
fn only_the_carriage_return_of_a_line_break_is_left_out_of_a_line() {
    let encodings = json!(["utf-16"]);
    assert_seen(&encodings, "a\r\r\nb", &[(0, 99)], "seen[0:2]");
    assert_seen(&encodings, "a\r", &[(0, 99)], "seen[0:2]");
    assert_seen(&encodings, "a\r\nb", &[(0, 99)], "seen[0:1]");
}

#[test]
fn a_single_position_is_corrected_but_sent_as_written() {
    let mut client = ready_with(report, &json!({}));
    let path = root().join("single.toml");
    client.did_open(&path, "ab");
    let id = client.send("textDocument/hover", &at(&path, 7, 8));
    let message = panic_message(|| {
        client.response(id);
    });
    assert!(message.contains("seen[0:2]"), "{message}");
    let bodies = received_by_server(&mut client);
    let sent = only(&bodies, "textDocument/hover");
    assert_eq!(sent["params"], at(&path, 7, 8));
}

#[test]
fn positions_follow_full_changes_and_are_left_after_partial_ones() {
    let mut client = ready_with(report, &json!({}));
    let path = root().join("changed.toml");
    client.did_open(&path, "abcdef");
    client.did_change(&path, &json!([{"text": "xy"}]));
    let message = seen(&mut client, &path, &[(9, 9)]);
    assert!(message.contains("seen[0:2]"), "{message}");

    let mut client = ready_with(report, &json!({}));
    client.did_open(&path, "abcdef");
    let range = json!({"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}});
    client.did_change(&path, &json!([{"range": range, "text": ""}]));
    let message = seen(&mut client, &path, &[(9, 9)]);
    assert!(message.contains("seen[9:9]"), "{message}");
    // 全体を書き直せば、また補正できる。
    client.did_change(&path, &json!([{"text": "z"}]));
    let message = seen(&mut client, &path, &[(9, 9)]);
    assert!(message.contains("seen[0:1]"), "{message}");
}

#[test]
fn closing_the_input_ends_the_server() {
    let mut client = ready();
    client.close_input();
    assert_eq!(client.exit_code(), Some(7));
}

#[test]
fn finish_ends_the_server_and_returns_its_errors() {
    let mut client = ready();
    let errors = client.finish();
    assert!(errors.contains(r#""method":"initialize""#), "{errors}");
    assert_eq!(client.exit_code(), Some(0));
}

#[cfg(unix)]
#[test]
fn a_path_is_written_as_a_uri() {
    assert_eq!(uri(Path::new("/a/b-c._~9")), "file:///a/b-c._~9");
    assert_eq!(
        uri(Path::new("/a b/あ#?%:@+.rs")),
        "file:///a%20b/%E3%81%82%23%3F%25%3A%40%2B.rs"
    );
}

#[cfg(windows)]
#[test]
fn a_path_is_written_as_a_uri() {
    assert_eq!(uri(Path::new(r"C:\a\b-c._~9")), "file:///C%3A/a/b-c._~9");
    assert_eq!(
        uri(Path::new(r"C:\a b\あ#%.rs")),
        "file:///C%3A/a%20b/%E3%81%82%23%25.rs"
    );
}

#[test]
fn a_relative_path_is_already_a_uri() {
    assert_eq!(uri(Path::new("untitled:Untitled-1")), "untitled:Untitled-1");
}

#[test]
fn positions_are_written_and_found() {
    let path = root().join("a.toml");
    assert_eq!(
        at(&path, 1, 2),
        json!({"textDocument": {"uri": uri(&path)}, "position": {"line": 1, "character": 2}})
    );
    let text = "ab\r\ncde de\n";
    assert_eq!(place(text, "ab"), (0, 0));
    assert_eq!(place(text, "de"), (1, 1));
    assert_eq!(place("a\n\nb", "b"), (2, 0));
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

#[test]
fn a_project_is_made_again_with_only_its_files() {
    let directory: PathBuf = root().join("client-project");
    write_file(&directory.join("stale/old.txt"), "old");
    project(&directory, &[("a.txt", "a"), ("b/c/d.txt", "あ")]);
    assert!(!directory.join("stale").exists());
    assert_eq!(read(&directory.join("a.txt")), "a");
    assert_eq!(read(&directory.join("b/c/d.txt")), "あ");
}

#[test]
fn a_file_is_written_with_its_parents() {
    let directory = root().join("client-write-file");
    project(&directory, &[]);
    let path = directory.join("a/b/c.txt");
    write_file(&path, "long text");
    write_file(&path, "c");
    assert_eq!(read(&path), "c");
}
