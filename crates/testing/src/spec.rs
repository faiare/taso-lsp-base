//! LSP 3.18 の仕様との照合。公式の metaModel（`metaModel.json`）を読み、値の形と、送ってよいものかを
//! 確かめる。
//!
//! 仕様の型を手で書き写さない。`lsp-types` は 3.17 までなので、照合に使わない。
//!
//! 型で表せない、機能ごとの決まりはここに書かず、使う側が [`CheckResult`] で渡す。

use std::collections::HashSet;
use std::sync::LazyLock;

use serde_json::{Value, json};

static MODEL: LazyLock<Value> = LazyLock::new(|| {
    let model: Value = serde_json::from_str(include_str!("metaModel.json")).unwrap();
    assert_eq!(model["metaData"]["version"], "3.18.0");
    model
});

/// 仕様に合わなければ、その理由。
pub type Checked = Result<(), String>;

/// 型の合っている応答が、機能ごとの決まりも守っているか。
pub type CheckResult = fn(&Answered) -> Checked;

/// 結果を返した応答と、尋ねたもの。
#[derive(Clone, Copy, Debug)]
pub struct Answered<'a> {
    pub method: &'a str,
    /// 要求の `params`。
    pub params: &'a Value,
    pub result: &'a Value,
    /// `initialize` で相手の宣言した機能。
    pub capabilities: &'a Value,
}

/// metaModel の配列 `list` の中の、項目 `key` が `name` のもの。
pub fn named(list: &'static str, key: &str, name: &str) -> Option<&'static Value> {
    MODEL[list]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item[key] == name)
}

/// 要求 `method` の定義。
pub fn request(method: &str) -> Option<&'static Value> {
    named("requests", "method", method)
}

/// 知らせ `method` の定義。
pub fn notification(method: &str) -> Option<&'static Value> {
    named("notifications", "method", method)
}

/// クライアントから送る要求か知らせ（`list` は `requests` か `notifications`）。
pub fn sent_by_clients(list: &str) -> impl Iterator<Item = &'static Value> {
    let all = MODEL[list].as_array().unwrap().iter();
    all.filter(|message| message["messageDirection"] != "serverToClient")
}

/// `a.b.c` の値。途中がなければ `null`。
pub fn at_path<'a>(value: &'a Value, path: &str) -> &'a Value {
    path.split('.').fold(value, |value, name| &value[name])
}

/// 機能の宣言が、使えることを表すか。`true` か、設定の書かれたもの。
pub fn is_supported(capabilities: &Value, path: &str) -> bool {
    !matches!(
        at_path(capabilities, path),
        Value::Null | Value::Bool(false)
    )
}

fn reference(name: &str) -> Value {
    json!({"kind": "reference", "name": name})
}

/// 継承したものも含むプロパティ。同じ名前なら、自分のものが優先する。
pub fn properties(structure: &'static Value) -> Vec<&'static Value> {
    let mut found: Vec<&Value> = structure["properties"].as_array().unwrap().iter().collect();
    for key in ["extends", "mixins"] {
        for parent in structure[key].as_array().into_iter().flatten() {
            let parent = named("structures", "name", parent["name"].as_str().unwrap()).unwrap();
            for property in properties(parent) {
                if found.iter().all(|own| own["name"] != property["name"]) {
                    found.push(property);
                }
            }
        }
    }
    found
}

/// 値 `value` が、名前 `name` の型か。
pub fn check(name: &str, value: &Value) -> Checked {
    check_type(&reference(name), value, name)
}

/// `at` は、誤りを知らせるときの場所。
fn check_type(r#type: &Value, value: &Value, at: &str) -> Checked {
    let expect = |holds: bool, expected: &str| {
        if holds {
            Ok(())
        } else {
            Err(format!("{at}: {expected} でない: {value}"))
        }
    };
    let items = || r#type["items"].as_array().unwrap();
    match r#type["kind"].as_str().unwrap() {
        "base" => {
            let name = r#type["name"].as_str().unwrap();
            let holds = match name {
                "string" => value.is_string(),
                "URI" | "DocumentUri" => value.as_str().is_some_and(is_uri),
                "boolean" => value.is_boolean(),
                "null" => value.is_null(),
                "decimal" => value.is_number(),
                "integer" => value.as_i64().is_some_and(|n| i32::try_from(n).is_ok()),
                // 仕様の上限は 2^31 - 1。
                "uinteger" => value.as_u64().is_some_and(|n| i32::try_from(n).is_ok()),
                _ => panic!("知らない基本の型: {name}"),
            };
            expect(holds, name)
        }
        "reference" => check_reference(r#type["name"].as_str().unwrap(), value, at),
        "array" => {
            expect(value.is_array(), "配列")?;
            let mut elements = value.as_array().unwrap().iter().enumerate();
            elements.try_for_each(|(n, value)| {
                check_type(&r#type["element"], value, &format!("{at}[{n}]"))
            })
        }
        "map" => {
            expect(value.is_object(), "表")?;
            value
                .as_object()
                .unwrap()
                .iter()
                .try_for_each(|(key, value)| {
                    let at = format!("{at}[{key:?}]");
                    check_type(&r#type["key"], &json!(key), &at)?;
                    check_type(&r#type["value"], value, &at)
                })
        }
        "tuple" => {
            let values = value
                .as_array()
                .filter(|values| values.len() == items().len());
            expect(values.is_some(), "組")?;
            let mut pairs = items().iter().zip(values.unwrap());
            pairs.try_for_each(|(r#type, value)| check_type(r#type, value, at))
        }
        "or" => {
            let mut errors = Vec::new();
            for item in items() {
                match check_type(item, value, at) {
                    Ok(()) => return Ok(()),
                    Err(error) => errors.push(error),
                }
            }
            Err(format!("{at}: どの型でもない（{}）", errors.join(" / ")))
        }
        "stringLiteral" => expect(*value == r#type["value"], "決まった文字列"),
        "literal" => {
            let properties = r#type["value"]["properties"].as_array().unwrap();
            check_properties(&properties.iter().collect::<Vec<_>>(), value, at)
        }
        kind => panic!("知らない種類の型: {kind}"),
    }
}

fn check_reference(name: &str, value: &Value, at: &str) -> Checked {
    match name {
        "LSPAny" => return Ok(()),
        "LSPObject" if value.is_object() => return Ok(()),
        "LSPArray" if value.is_array() => return Ok(()),
        "LSPObject" | "LSPArray" => return Err(format!("{at}: {name} でない: {value}")),
        _ => {}
    }
    if let Some(alias) = named("typeAliases", "name", name) {
        return check_type(&alias["type"], value, at);
    }
    if let Some(enumeration) = named("enumerations", "name", name) {
        check_type(&enumeration["type"], value, at)?;
        let mut values = enumeration["values"].as_array().unwrap().iter();
        let is_custom = enumeration["supportsCustomValues"] == true;
        return if is_custom || values.any(|known| known["value"] == *value) {
            Ok(())
        } else {
            Err(format!("{at}: {name} にない値: {value}"))
        };
    }
    let structure = named("structures", "name", name).unwrap_or_else(|| panic!("{name}"));
    check_properties(&properties(structure), value, at)?;
    if name == "Range" && position(&value["start"]) > position(&value["end"]) {
        return Err(format!("{at}: 始まりが終わりより後: {value}"));
    }
    Ok(())
}

fn check_properties(properties: &[&Value], value: &Value, at: &str) -> Checked {
    let Some(object) = value.as_object() else {
        return Err(format!("{at}: オブジェクトでない: {value}"));
    };
    for property in properties {
        let name = property["name"].as_str().unwrap();
        match object.get(name) {
            Some(value) => check_type(&property["type"], value, &format!("{at}.{name}"))?,
            None if property["optional"] == true => {}
            None => return Err(format!("{at}: {name} がない: {value}")),
        }
    }
    // 綴りの誤りを見逃さないよう、仕様にない名前も誤りとする。
    let mut names = object.keys();
    match names.find(|name| properties.iter().all(|property| property["name"] != **name)) {
        Some(unknown) => Err(format!("{at}: 仕様にない {unknown}: {value}")),
        None => Ok(()),
    }
}

/// スキームがあり、URI に使えない文字がないか（RFC 3986）。
fn is_uri(text: &str) -> bool {
    let Some((scheme, rest)) = text.split_once(':') else {
        return false;
    };
    let is_scheme = |c: char| c.is_ascii_alphanumeric() || "+-.".contains(c);
    let bytes = rest.as_bytes();
    let is_escape = |at: usize| {
        let digits = bytes.get(at + 1..at + 3);
        digits.is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit))
    };
    scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.chars().all(is_scheme)
        && bytes.iter().enumerate().all(|(at, byte)| match byte {
            b'%' => is_escape(at),
            byte => byte.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=".contains(byte),
        })
}

/// 行と列。大小を比べられる。
pub fn position(position: &Value) -> (Option<u64>, Option<u64>) {
    (position["line"].as_u64(), position["character"].as_u64())
}

// サーバーの送ったもの。

/// JSON-RPC の、応答でないメッセージ `message` を確かめる。
pub fn check_sent(message: &Value, capabilities: &Value) -> Checked {
    let method = message["method"].as_str().ok_or("method が文字列でない")?;
    let is_request = message.get("id").is_some();
    let definition = if is_request {
        request(method)
    } else {
        notification(method)
    };
    let definition = definition.ok_or_else(|| format!("仕様にない: {message}"))?;
    if definition["messageDirection"] == "clientToServer" {
        return Err(format!("サーバーからは送れない: {method}"));
    }
    match (definition.get("params"), message.get("params")) {
        (Some(r#type), Some(params)) => check_type(r#type, params, method)?,
        (None, None) => {}
        (expected, _) => return Err(format!("{method}: params は {expected:?}: {message}")),
    }
    // 知らせの `clientCapability` は、送ってよいかでなく、使える項目を表す。
    if is_request
        && let Some(needed) = definition["clientCapability"].as_str()
        && !is_supported(capabilities, needed)
    {
        return Err(format!("相手が {needed} を宣言していない: {method}"));
    }
    match method {
        "client/registerCapability" => {
            let registrations = message["params"]["registrations"].as_array().unwrap();
            registrations
                .iter()
                .try_for_each(|registration| check_registration(registration, capabilities))
        }
        // 登録できる相手だけが、外せる。
        "client/unregisterCapability" => {
            let removed = list(&message["params"]["unregisterations"]);
            removed.into_iter().try_for_each(|removed| {
                let method = removed["method"].as_str().unwrap();
                check_registration(&json!({"method": method}), capabilities)
            })
        }
        "$/progress" => {
            let value = &message["params"]["value"];
            check(
                match value["kind"].as_str() {
                    Some("begin") => "WorkDoneProgressBegin",
                    Some("report") => "WorkDoneProgressReport",
                    Some("end") => "WorkDoneProgressEnd",
                    kind => return Err(format!("$/progress: 知らない種類 {kind:?}")),
                },
                value,
            )
        }
        _ => Ok(()),
    }
}

fn check_registration(registration: &Value, capabilities: &Value) -> Checked {
    let method = registration["method"].as_str().unwrap();
    // 登録の名前は、`textDocument/semanticTokens` のように、要求の名前と違うことがある。
    let mut definitions = list(&MODEL["requests"]).chain(list(&MODEL["notifications"]));
    let definition = definitions.find(|definition| {
        let registered = definition.get("registrationMethod");
        *registered.unwrap_or(&definition["method"]) == method
    });
    let definition = definition.ok_or_else(|| format!("仕様にない登録: {method}"))?;
    let feature = definition["clientCapability"].as_str().unwrap_or_default();
    if at_path(capabilities, feature)["dynamicRegistration"] != true {
        return Err(format!("相手が {method} の登録を受け付けない"));
    }
    // 外すときには書かない。
    let Some(options) = registration.get("registerOptions") else {
        return Ok(());
    };
    let mut watchers = list(&options["watchers"]);
    if watchers.any(|watcher| watcher["globPattern"].is_object())
        && at_path(capabilities, feature)["relativePatternSupport"] != true
    {
        return Err(format!("相手が RelativePattern を受け付けない: {method}"));
    }
    match definition.get("registrationOptions") {
        Some(r#type) => check_type(r#type, options, method),
        None => Ok(()),
    }
}

/// 要求 `method` への応答 `message`。型が合えば、`check_result` でも確かめる。
pub fn check_response(
    method: &str,
    params: &Value,
    message: &Value,
    capabilities: &Value,
    check_result: CheckResult,
) -> Checked {
    match (message.get("result"), message.get("error")) {
        (None, Some(error)) => check_error(error),
        (Some(result), None) => {
            let Some(definition) = request(method) else {
                return Err(format!("仕様にない要求に、結果を返した: {message}"));
            };
            check_type(&definition["result"], result, method)?;
            let answered = Answered {
                method,
                params,
                result,
                capabilities,
            };
            check_result(&answered).map_err(|error| format!("{method}: {error}: {result}"))
        }
        _ => Err(format!("result と error のちょうど 1 つでない: {message}")),
    }
}

/// `ResponseError` は metaModel になく、仕様の本文だけにある。
fn check_error(error: &Value) -> Checked {
    let property = |name: &str, r#type: &Value, optional: bool| json!({"name": name, "type": r#type, "optional": optional});
    let base = |name: &str| json!({"kind": "base", "name": name});
    let properties = [
        property("code", &base("integer"), false),
        property("message", &base("string"), false),
        property("data", &reference("LSPAny"), true),
    ];
    check_properties(&properties.iter().collect::<Vec<_>>(), error, "error")
}

/// `holds` でなければ、`message` の誤り。
pub fn ensure(holds: bool, message: &str) -> Checked {
    if holds { Ok(()) } else { Err(message.into()) }
}

/// 配列の要素。配列でなければ、空。
pub fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

/// 配列 `accepted` に、`value` があるか。
pub fn includes(accepted: &Value, value: &Value) -> bool {
    list(accepted).any(|accepted| accepted == value)
}

/// `file:` でない文書は、相手の開いたもの（`opened`）を、書かれたままの URI でだけ指せる。ファイルの操作は、
/// ディスクにあるものだけにできる。
pub fn check_uris(result: &Value, opened: &HashSet<String>) -> Checked {
    let is_file = |uri: &str| uri.starts_with("file:");
    let check = |uri: &str| {
        ensure(
            is_file(uri) || opened.contains(uri),
            &format!("開いていない文書を指した: {uri}"),
        )
    };
    match result {
        Value::Array(items) => items.iter().try_for_each(|item| check_uris(item, opened)),
        Value::Object(items) => items.iter().try_for_each(|(name, value)| {
            match (name.as_str(), value) {
                ("uri" | "targetUri", Value::String(uri)) => check(uri)?,
                ("oldUri" | "newUri", Value::String(uri)) => {
                    ensure(is_file(uri), &format!("ファイルでないものの操作: {uri}"))?;
                }
                ("changes", Value::Object(changes)) => changes.keys().try_for_each(|k| check(k))?,
                _ => {}
            }
            check_uris(value, opened)
        }),
        _ => Ok(()),
    }
}
