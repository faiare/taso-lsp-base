//! `taso_lsp_testing::spec` の結合試験。受け付けるものと、断るものを対にする。

use std::collections::HashSet;

use serde_json::{Value, json};
use taso_lsp_testing::spec::{self, Answered, Checked};

fn accepts(name: &str, value: &Value) {
    let checked = spec::check(name, value);
    assert!(checked.is_ok(), "{name}: {value}: {checked:?}");
}

fn rejects(name: &str, value: &Value) {
    assert!(spec::check(name, value).is_err(), "{name}: {value}");
}

fn position(line: i64, character: i64) -> Value {
    json!({"line": line, "character": character})
}

fn range(start: (i64, i64), end: (i64, i64)) -> Value {
    json!({"start": position(start.0, start.1), "end": position(end.0, end.1)})
}

fn here() -> Value {
    range((0, 0), (0, 1))
}

#[test]
fn a_missing_required_property_is_rejected() {
    accepts("Position", &position(0, 0));
    rejects("Position", &json!({"line": 0}));
    rejects("Position", &json!({"character": 0}));
    rejects("Range", &json!({"start": position(0, 0)}));
    rejects("Location", &json!({"uri": "file:///a"}));
    rejects("Location", &json!({"range": here()}));
    // 継承した必須の項目。
    rejects("HoverParams", &json!({"position": position(0, 0)}));
    // 入れ子の中の欠け。
    rejects(
        "Location",
        &json!({"uri": "file:///a", "range": {"start": position(0, 0), "end": {"line": 0}}}),
    );
}

#[test]
fn an_unknown_property_is_rejected() {
    rejects("Position", &json!({"line": 0, "character": 0, "colum": 0}));
    rejects(
        "Location",
        &json!({"uri": "file:///a", "range": here(), "name": "a"}),
    );
    rejects("CompletionItem", &json!({"label": "a", "details": "b"}));
    rejects(
        "Location",
        &json!({"uri": "file:///a", "range": {
            "start": position(0, 0), "end": {"line": 0, "character": 1, "offset": 1},
        }}),
    );
}

#[test]
fn values_of_the_wrong_type_are_rejected() {
    rejects("Position", &json!({"line": "0", "character": 0}));
    rejects("Position", &json!({"line": 0.5, "character": 0}));
    rejects("Position", &json!([0, 0]));
    rejects("CompletionItem", &json!({"label": 1}));
    rejects(
        "CompletionItem",
        &json!({"label": "a", "preselect": "true"}),
    );
    rejects("CompletionItem", &json!({"label": "a", "tags": 1}));
    rejects("CompletionItem", &json!({"label": "a", "tags": ["1"]}));
}

#[test]
fn integers_out_of_range_are_rejected() {
    let max = i64::from(i32::MAX);
    accepts("Position", &position(max, max));
    rejects("Position", &position(max + 1, 0));
    rejects("Position", &position(0, max + 1));
    rejects("Position", &position(-1, 0));
    rejects("Position", &position(0, -1));

    // `integer` は負も書けるが、32 ビットまで。
    let diagnostic = |code: i64| json!({"range": here(), "message": "", "code": code});
    accepts("Diagnostic", &diagnostic(-max - 1));
    accepts("Diagnostic", &diagnostic(max));
    rejects("Diagnostic", &diagnostic(max + 1));
    rejects("Diagnostic", &diagnostic(-max - 2));
}

#[test]
fn a_range_that_ends_before_it_starts_is_rejected() {
    accepts("Range", &range((1, 2), (1, 2)));
    accepts("Range", &range((0, 5), (1, 0)));
    rejects("Range", &range((0, 2), (0, 1)));
    rejects("Range", &range((1, 0), (0, 5)));
    rejects(
        "Location",
        &json!({"uri": "file:///a", "range": range((0, 2), (0, 1))}),
    );
}

#[test]
fn values_outside_an_enumeration_are_rejected_unless_it_allows_custom_ones() {
    accepts("CompletionItem", &json!({"label": "a", "kind": 25}));
    rejects("CompletionItem", &json!({"label": "a", "kind": 26}));
    rejects("CompletionItem", &json!({"label": "a", "kind": 0}));
    let diagnostic = |severity: u32| json!({"range": here(), "message": "", "severity": severity});
    accepts("Diagnostic", &diagnostic(4));
    rejects("Diagnostic", &diagnostic(5));
    accepts("MarkupContent", &json!({"kind": "plaintext", "value": ""}));
    rejects("MarkupContent", &json!({"kind": "html", "value": ""}));
    // `supportsCustomValues` の列挙。
    accepts("CodeAction", &json!({"title": "a", "kind": "my.kind"}));
    accepts(
        "FoldingRange",
        &json!({"startLine": 0, "endLine": 1, "kind": "my"}),
    );
    rejects("CodeAction", &json!({"title": "a", "kind": 1}));
}

#[test]
fn a_uri_needs_a_scheme_and_only_usable_characters() {
    let location = |uri: &str| json!({"uri": uri, "range": here()});
    for uri in [
        "file:///a",
        "file:///C%3A/a%20b/%E3%81%82",
        "untitled:Untitled-1",
    ] {
        accepts("Location", &location(uri));
    }
    for uri in [
        "",
        "a.rs",
        "/a.rs",
        "file:///a b",
        "file:///あ",
        "file:///a<b>",
        "file:///a\"b",
        "file:///a\nb",
    ] {
        rejects("Location", &location(uri));
    }
    // `URI` の型も同じ。
    let coded = |href: &str| {
        json!({
            "range": here(), "message": "", "code": 1, "codeDescription": {"href": href},
        })
    };
    accepts("Diagnostic", &coded("https://example.com/a"));
    rejects("Diagnostic", &coded("example.com/a"));
}

#[test]
fn null_is_accepted_only_where_the_specification_writes_it() {
    accepts(
        "OptionalVersionedTextDocumentIdentifier",
        &json!({"uri": "file:///a", "version": null}),
    );
    rejects(
        "VersionedTextDocumentIdentifier",
        &json!({"uri": "file:///a", "version": null}),
    );
    accepts("CompletionItem", &json!({"label": "a", "data": null}));
    rejects("CompletionItem", &json!({"label": "a", "detail": null}));
    rejects("CompletionItem", &json!({"label": null}));
    rejects("Hover", &json!({"contents": "a", "range": null}));
    rejects("Position", &Value::Null);
}

fn sent(method: &str, params: &Value, capabilities: &Value) -> Checked {
    let message = json!({"jsonrpc": "2.0", "method": method, "params": params});
    spec::check_sent(&message, capabilities)
}

fn asked(method: &str, params: &Value, capabilities: &Value) -> Checked {
    let message = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    spec::check_sent(&message, capabilities)
}

#[test]
fn notifications_of_servers_are_checked() {
    let nothing = json!({});
    let log = json!({"type": 3, "message": "a"});
    assert_eq!(sent("window/logMessage", &log, &nothing), Ok(()));
    assert_eq!(sent("$/cancelRequest", &json!({"id": 1}), &nothing), Ok(()));
    let diagnostics = json!({"uri": "file:///a", "diagnostics": []});
    let method = "textDocument/publishDiagnostics";
    assert_eq!(sent(method, &diagnostics, &nothing), Ok(()));

    for (method, params) in [
        ("window/none", json!({})),
        ("window/logMessage", json!({"type": 3})),
        ("window/logMessage", json!({"type": 9, "message": "a"})),
        (method, json!({"uri": "file:///a"})),
        (method, json!({"uri": "a", "diagnostics": []})),
        // クライアントからしか送れない。
        ("initialized", json!({})),
        ("exit", Value::Null),
        (
            "textDocument/didClose",
            json!({"textDocument": {"uri": "file:///a"}}),
        ),
        // 要求を、知らせとしては送れない。
        ("workspace/applyEdit", json!({"edit": {}})),
    ] {
        assert!(
            sent(method, &params, &nothing).is_err(),
            "{method} {params}"
        );
    }
    let without = json!({"jsonrpc": "2.0", "method": "window/logMessage"});
    assert!(spec::check_sent(&without, &nothing).is_err());
    // 知らせを、要求としては送れない。
    assert!(asked("window/logMessage", &log, &nothing).is_err());
}

#[test]
fn requests_of_servers_need_the_capability_of_the_client() {
    let edit = json!({"edit": {}});
    let items = json!({"items": []});
    let token = json!({"token": 1});
    let document = json!({"uri": "file:///a"});
    for (method, params, capability) in [
        (
            "workspace/applyEdit",
            &edit,
            json!({"workspace": {"applyEdit": true}}),
        ),
        (
            "workspace/configuration",
            &items,
            json!({"workspace": {"configuration": true}}),
        ),
        (
            "window/workDoneProgress/create",
            &token,
            json!({"window": {"workDoneProgress": true}}),
        ),
        (
            "window/showDocument",
            &document,
            json!({"window": {"showDocument": {"support": true}}}),
        ),
    ] {
        assert_eq!(asked(method, params, &capability), Ok(()), "{method}");
        assert!(asked(method, params, &json!({})).is_err(), "{method}");
    }
    let refused = json!({"workspace": {"applyEdit": false}});
    assert!(asked("workspace/applyEdit", &edit, &refused).is_err());
    let declared = json!({"workspace": {"applyEdit": true}});
    assert!(asked("workspace/applyEdit", &json!({}), &declared).is_err());
    assert!(asked("textDocument/hover", &json!({}), &declared).is_err());
    assert!(asked("window/none", &json!({}), &declared).is_err());
}

fn register(method: &str, options: Option<Value>, capabilities: &Value) -> Checked {
    let mut registration = json!({"id": "a", "method": method});
    if let Some(options) = options {
        registration["registerOptions"] = options;
    }
    let params = json!({"registrations": [registration]});
    asked("client/registerCapability", &params, capabilities)
}

fn dynamic() -> Value {
    json!({
        "textDocument": {
            "hover": {"dynamicRegistration": true},
            "definition": {"dynamicRegistration": false},
            "semanticTokens": {"dynamicRegistration": true},
            "synchronization": {"dynamicRegistration": true},
        },
        "workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}},
    })
}

#[test]
fn only_methods_with_dynamic_registration_can_be_registered() {
    let selector = || Some(json!({"documentSelector": null}));
    assert_eq!(
        register("textDocument/hover", selector(), &dynamic()),
        Ok(())
    );
    let sync = Some(json!({"documentSelector": null, "syncKind": 2}));
    assert_eq!(register("textDocument/didChange", sync, &dynamic()), Ok(()));

    for method in [
        "textDocument/definition",
        "textDocument/references",
        "textDocument/publishDiagnostics",
        "textDocument/none",
    ] {
        assert!(
            register(method, selector(), &dynamic()).is_err(),
            "{method}"
        );
    }
    assert!(register("textDocument/hover", selector(), &json!({})).is_err());
    // 1 つでも宣言のないものがあれば断る。
    let params = json!({"registrations": [
        {"id": "a", "method": "textDocument/hover", "registerOptions": {"documentSelector": null}},
        {"id": "b", "method": "textDocument/references"},
    ]});
    assert!(asked("client/registerCapability", &params, &dynamic()).is_err());
}

/// LSP の決まり: semantic tokens は、要求の名前ではなく `textDocument/semanticTokens` で登録する。
#[test]
fn semantic_tokens_are_registered_by_their_registration_method() {
    let options = json!({
        "documentSelector": null, "legend": {"tokenTypes": [], "tokenModifiers": []}, "full": true,
    });
    let method = "textDocument/semanticTokens";
    assert_eq!(register(method, Some(options), &dynamic()), Ok(()));
}

#[test]
fn register_options_are_checked() {
    for options in [
        json!({}),
        json!({"documentSelector": 1}),
        json!({"documentSelector": null, "unknown": true}),
    ] {
        let checked = register("textDocument/hover", Some(options.clone()), &dynamic());
        assert!(checked.is_err(), "{options}");
    }
    let method = "workspace/didChangeWatchedFiles";
    for options in [json!({}), json!({"watchers": [{"kind": 1}]})] {
        let checked = register(method, Some(options.clone()), &dynamic());
        assert!(checked.is_err(), "{options}");
    }
}

#[test]
fn a_relative_pattern_needs_its_support() {
    let method = "workspace/didChangeWatchedFiles";
    let plain = || Some(json!({"watchers": [{"globPattern": "**/*.rs"}]}));
    let relative = || {
        Some(json!({"watchers": [
            {"globPattern": "**/*.rs"},
            {"globPattern": {"baseUri": "file:///a", "pattern": "*"}},
        ]}))
    };
    let supports = |holds: bool| {
        json!({"workspace": {"didChangeWatchedFiles": {
            "dynamicRegistration": true, "relativePatternSupport": holds,
        }}})
    };
    assert_eq!(register(method, plain(), &dynamic()), Ok(()));
    assert_eq!(register(method, relative(), &supports(true)), Ok(()));
    assert!(register(method, relative(), &supports(false)).is_err());
    assert!(register(method, relative(), &dynamic()).is_err());
}

#[test]
fn unregistration_is_only_for_those_who_declared_it() {
    let method = "client/unregisterCapability";
    let params = |name: &str| json!({"unregisterations": [{"id": "a", "method": name}]});
    let hover = params("textDocument/hover");
    assert_eq!(asked(method, &hover, &dynamic()), Ok(()));
    assert!(asked(method, &hover, &json!({})).is_err());
    assert!(asked(method, &params("textDocument/references"), &dynamic()).is_err());
    let corrected = json!({"unregistrations": [{"id": "a", "method": "textDocument/hover"}]});
    assert!(asked(method, &corrected, &dynamic()).is_err());
}

#[test]
fn progress_values_are_checked_by_their_kind() {
    let progress = |value: &Value| {
        let params = json!({"token": 1, "value": value});
        sent("$/progress", &params, &json!({}))
    };
    for value in [
        json!({"kind": "begin", "title": "a", "percentage": 0}),
        json!({"kind": "report", "message": "a"}),
        json!({"kind": "end"}),
    ] {
        assert_eq!(progress(&value), Ok(()), "{value}");
    }
    for value in [
        json!({"kind": "begin"}),
        json!({"kind": "report", "title": "a"}),
        json!({"kind": "end", "percentage": 100}),
        json!({"kind": "report", "percentage": -1}),
        json!({"kind": "middle"}),
    ] {
        assert!(progress(&value).is_err(), "{value}");
    }
}

fn pass(_: &Answered) -> Checked {
    Ok(())
}

fn never(_: &Answered) -> Checked {
    panic!("呼ばないはず");
}

fn echo(answered: &Answered) -> Checked {
    Err(format!(
        "{}|{}|{}|{}",
        answered.method, answered.params, answered.result, answered.capabilities
    ))
}

fn respond(method: &str, message: &Value) -> Checked {
    spec::check_response(method, &json!({}), message, &json!({}), never)
}

#[test]
fn a_response_has_exactly_one_of_result_and_error() {
    for message in [
        json!({"id": 1}),
        json!({"id": 1, "result": null, "error": {"code": 1, "message": ""}}),
    ] {
        assert!(respond("shutdown", &message).is_err(), "{message}");
    }
}

#[test]
fn the_shape_of_an_error_is_checked() {
    for error in [
        json!({"code": -32601, "message": "a"}),
        json!({"code": 1, "message": "", "data": {"a": [null]}}),
    ] {
        let message = json!({"id": 1, "error": error});
        assert_eq!(respond("textDocument/hover", &message), Ok(()));
        // 仕様にない要求にも、誤りは返せる。
        assert_eq!(respond("textDocument/none", &message), Ok(()));
    }
    for error in [
        Value::Null,
        json!("a"),
        json!({"code": 1}),
        json!({"message": "a"}),
        json!({"code": "1", "message": "a"}),
        json!({"code": 1.5, "message": "a"}),
        json!({"code": 1, "message": 1}),
    ] {
        let message = json!({"id": 1, "error": error});
        assert!(respond("shutdown", &message).is_err(), "{message}");
    }
}

#[test]
fn results_of_the_wrong_type_are_rejected_without_the_extra_check() {
    for (method, result) in [
        ("textDocument/none", Value::Null),
        ("textDocument/didOpen", Value::Null),
        ("shutdown", json!({})),
        ("initialize", json!({})),
        ("textDocument/hover", json!({})),
        ("textDocument/hover", json!({"contents": "a", "extra": 1})),
        ("textDocument/definition", json!({"uri": "file:///a"})),
        ("textDocument/formatting", json!([{"range": here()}])),
    ] {
        let message = json!({"id": 1, "result": result});
        assert!(respond(method, &message).is_err(), "{method}: {result}");
    }
}

#[test]
fn a_well_typed_result_is_given_to_the_extra_check() {
    let params = json!({"position": position(1, 2)});
    let result = json!({"contents": "a"});
    let capabilities = json!({"general": {}});
    let message = json!({"id": 1, "result": result});
    let method = "textDocument/hover";
    let checked = spec::check_response(method, &params, &message, &capabilities, pass);
    assert_eq!(checked, Ok(()));
    let error = spec::check_response(method, &params, &message, &capabilities, echo).unwrap_err();
    let expected = format!("{method}|{params}|{result}|{capabilities}");
    assert!(error.contains(&expected), "{error}");
}

#[test]
fn uris_that_are_not_files_must_have_been_opened() {
    let opened = HashSet::from(["untitled:a".to_owned()]);
    for result in [
        Value::Null,
        json!({"uri": "file:///b"}),
        json!([{"uri": "untitled:a"}]),
        json!([{"targetUri": "untitled:a"}]),
        json!({"changes": {"untitled:a": [], "file:///b": []}}),
        json!({"documentChanges": [{"kind": "rename", "oldUri": "file:///a", "newUri": "file:///b"}]}),
    ] {
        assert_eq!(spec::check_uris(&result, &opened), Ok(()), "{result}");
    }
    for result in [
        json!({"uri": "untitled:b"}),
        // 書かれたままの URI でだけ指せる。
        json!({"uri": "untitled:A"}),
        json!([{"targetUri": "untitled:b"}]),
        json!({"changes": {"untitled:b": []}}),
        json!([{"relatedInformation": [{"location": {"uri": "untitled:b"}}]}]),
        json!({"documentChanges": [{"textDocument": {"uri": "untitled:b"}, "edits": []}]}),
        json!({"documentChanges": [{"kind": "rename", "oldUri": "untitled:a", "newUri": "file:///b"}]}),
        json!({"documentChanges": [{"kind": "rename", "oldUri": "file:///a", "newUri": "untitled:a"}]}),
    ] {
        assert!(spec::check_uris(&result, &opened).is_err(), "{result}");
    }
}

#[test]
fn small_helpers_work() {
    assert_eq!(spec::ensure(true, "a"), Ok(()));
    assert_eq!(spec::ensure(false, "a"), Err("a".to_owned()));

    let array = json!([1, 2]);
    assert_eq!(
        spec::list(&array).collect::<Vec<_>>(),
        [&json!(1), &json!(2)]
    );
    assert_eq!(spec::list(&json!({"a": 1})).count(), 0);
    assert_eq!(spec::list(&Value::Null).count(), 0);
    assert!(spec::includes(&array, &json!(2)));
    assert!(!spec::includes(&array, &json!(3)));
    assert!(!spec::includes(&Value::Null, &json!(1)));

    assert_eq!(spec::position(&position(1, 2)), (Some(1), Some(2)));
    assert_eq!(spec::position(&json!({})), (None, None));
    assert!(spec::position(&position(0, 9)) < spec::position(&position(1, 0)));

    let value = json!({"a": {"b": {"c": 1}}});
    assert_eq!(spec::at_path(&value, "a.b.c"), &json!(1));
    assert_eq!(spec::at_path(&value, "a.x.c"), &Value::Null);

    let capabilities = json!({"a": {"yes": true, "options": {}, "no": false}});
    assert!(spec::is_supported(&capabilities, "a.yes"));
    assert!(spec::is_supported(&capabilities, "a.options"));
    assert!(!spec::is_supported(&capabilities, "a.no"));
    assert!(!spec::is_supported(&capabilities, "a.none"));
    assert!(!spec::is_supported(&capabilities, "b.yes"));
}

fn names(name: &str) -> Vec<&'static str> {
    let structure = spec::named("structures", "name", name).unwrap();
    let properties = spec::properties(structure);
    let mut names: Vec<_> = properties
        .iter()
        .map(|property| property["name"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    names
}

#[test]
fn definitions_are_found_with_inherited_properties() {
    assert!(spec::named("structures", "name", "None").is_none());
    assert_eq!(
        names("CompletionParams"),
        [
            "context",
            "partialResultToken",
            "position",
            "textDocument",
            "workDoneToken"
        ]
    );
    // 自分のものが、継承したものより優先する。
    assert_eq!(
        names("CreateFile"),
        ["annotationId", "kind", "options", "uri"]
    );
    let create = spec::named("structures", "name", "CreateFile").unwrap();
    let kind = spec::properties(create)
        .into_iter()
        .find(|property| property["name"] == "kind")
        .unwrap();
    assert_eq!(kind["type"]["value"], "create");

    assert!(spec::request("initialize").is_some());
    assert!(spec::request("initialized").is_none());
    assert!(spec::notification("initialized").is_some());
    assert!(spec::notification("initialize").is_none());
}

#[test]
fn the_messages_sent_by_clients_are_listed() {
    let methods = |list: &str| -> Vec<&str> {
        spec::sent_by_clients(list)
            .map(|message| message["method"].as_str().unwrap())
            .collect()
    };
    let requests = methods("requests");
    assert!(requests.contains(&"initialize"));
    assert!(requests.contains(&"textDocument/hover"));
    assert!(!requests.contains(&"workspace/configuration"));
    let notifications = methods("notifications");
    assert!(notifications.contains(&"textDocument/didOpen"));
    assert!(notifications.contains(&"$/progress"));
    assert!(!notifications.contains(&"textDocument/publishDiagnostics"));
}
