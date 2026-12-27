//! 実行ファイルを起動し、標準入出力で話す相手。届いたメッセージは、すべて LSP 3.18 の仕様と照合する。
//!
//! 読み書きに `taso-lsp-base` を使わない。同じ間違いが両側にあると、気づけない。

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io::{BufReader, Read as _, Write as _};
#[cfg(unix)]
use std::os::fd::OwnedFd as Owned;
#[cfg(windows)]
use std::os::windows::io::OwnedHandle as Owned;
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;
use std::{fs, thread};

use serde_json::{Value, json};

use crate::spec::{self, CheckResult, Checked};

/// 言語サーバーの相手。
pub struct Client {
    pub process: Child,
    /// サーバーの標準入力。壊れたものを、そのまま書ける。
    pub input: ChildStdin,
    incoming: Receiver<Value>,
    /// 応答を待つ間に届いた、ほかのメッセージ。
    pub others: Vec<Value>,
    last_id: i64,
    /// `initialize` で宣言した機能。
    capabilities: Value,
    /// まだ応答のない要求の、番号とメソッドとパラメーター。
    pending: HashMap<String, (String, Value)>,
    is_initialized: bool,
    /// 開いているファイルの、URI と内容。
    documents: HashMap<String, String>,
    /// 開いている文書の URI。
    opened: HashSet<String>,
    /// 文書の URI と、最後に送った版。
    versions: HashMap<String, i64>,
    errors: Option<ChildStderr>,
    /// [`Self::did_open`] で書く `languageId`。
    language: &'static str,
    check_result: CheckResult,
}

impl Client {
    /// サーバーを起動する。
    ///
    /// `command` は、実行ファイルと環境変数。`env!("CARGO_BIN_EXE_…")` は使う側の結合試験でしか使えない。
    /// `check_result` は、機能ごとの決まり。応答が届くたびに、型の照合の後で呼ぶ。
    pub fn start(mut command: Command, language: &'static str, check_result: CheckResult) -> Self {
        let mut process = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let input = process.stdin.take().unwrap();
        let errors = process.stderr.take();
        let mut output = BufReader::new(process.stdout.take().unwrap());
        let (sender, incoming) = channel();
        thread::spawn(move || {
            while let Some(message) = read(&mut output) {
                if sender.send(message).is_err() {
                    break;
                }
            }
        });
        Self {
            process,
            input,
            incoming,
            others: Vec::new(),
            last_id: 0,
            capabilities: Value::Null,
            pending: HashMap::new(),
            is_initialized: false,
            documents: HashMap::new(),
            opened: HashSet::new(),
            versions: HashMap::new(),
            errors,
            language,
            check_result,
        }
    }

    /// 画面の言語を日本語として、`initialize` を済ませ、答えを返す。
    pub fn initialize(&mut self, root: &Path, capabilities: &Value) -> Value {
        self.initialize_in(Some("ja"), root, capabilities)
    }

    /// 画面の言語 `locale` を伝えて、`initialize` を済ませる。
    pub fn initialize_in(
        &mut self,
        locale: Option<&str>,
        root: &Path,
        capabilities: &Value,
    ) -> Value {
        let mut params = json!({
            "processId": null,
            "rootUri": uri(root),
            "workspaceFolders": [{"uri": uri(root), "name": "test"}],
            "capabilities": capabilities,
        });
        // 省けるが、`null` とは書けない。
        if let Some(locale) = locale {
            params["locale"] = json!(locale);
        }
        let result = self.request("initialize", &params);
        self.notify("initialized", &json!({}));
        result
    }

    /// 本文を、長さを付けて送る。
    pub fn write(&mut self, body: &str) {
        write!(self.input, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        self.input.flush().unwrap();
    }

    /// サーバーへの入力を閉じる。
    pub fn close_input(&mut self) {
        let (_, writer) = std::io::pipe().unwrap();
        self.input = Owned::from(writer).into();
    }

    /// 知らせを送る。
    pub fn notify(&mut self, method: &str, params: &Value) {
        let mut message = json!({"jsonrpc": "2.0", "method": method});
        if !params.is_null() {
            message["params"] = params.clone();
        }
        self.write(&message.to_string());
    }

    /// 要求を送り、番号を返す。
    pub fn send(&mut self, method: &str, params: &Value) -> i64 {
        self.last_id += 1;
        let id = self.last_id;
        self.send_as(&json!(id), method, params);
        id
    }

    /// 番号を決めて要求を送る。
    pub fn send_as(&mut self, id: &Value, method: &str, params: &Value) {
        if method == "initialize" {
            self.capabilities = params["capabilities"].clone();
        }
        let mut asked = params.clone();
        self.clamp(&mut asked);
        self.pending
            .insert(id.to_string(), (method.to_owned(), asked));
        let mut message = json!({"jsonrpc": "2.0", "id": id, "method": method});
        // `params` のない要求（`shutdown`）に、`null` は書けない。
        if !params.is_null() {
            message["params"] = params.clone();
        }
        self.write(&message.to_string());
    }

    /// 行末より後の位置は、仕様のとおり行末とする。最後の行より後は決まりがないので、サーバーと同じく
    /// 内容の終わりとする。
    fn clamp(&self, params: &mut Value) {
        let uri = params["textDocument"]["uri"].as_str();
        let Some(text) = uri.and_then(|uri| self.documents.get(uri)) else {
            return;
        };
        // サーバーは、受け付ける相手には UTF-8 を選ぶ。
        let encodings = &self.capabilities["general"]["positionEncodings"];
        let accepted = encodings.as_array().into_iter().flatten();
        let is_utf8 = accepted.into_iter().any(|encoding| encoding == "utf-8");
        if let Some(position) = params.get_mut("position") {
            clamp_position(position, text, is_utf8);
        }
        let positions = params.get_mut("positions").and_then(Value::as_array_mut);
        for position in positions.into_iter().flatten() {
            clamp_position(position, text, is_utf8);
        }
    }

    /// 次に届いたもの。
    ///
    /// # Panics
    ///
    /// 仕様に合わないものが届いたときと、サーバーが応えないか終わったとき。
    pub fn receive(&mut self) -> Value {
        let message = self
            .incoming
            .recv_timeout(Duration::from_secs(60))
            .expect("サーバーが応えない");
        if let Err(error) = self.check(&message) {
            panic!("LSP の仕様に合わない: {error}");
        }
        message
    }

    /// 届いたメッセージが、仕様どおりか。
    fn check(&mut self, message: &Value) -> Checked {
        if message["jsonrpc"] != "2.0" {
            return Err(format!("jsonrpc が 2.0 でない: {message}"));
        }
        let expected: &[&str] = if message.get("method").is_some() {
            &["jsonrpc", "id", "method", "params"]
        } else {
            &["jsonrpc", "id", "result", "error"]
        };
        let mut names = message.as_object().unwrap().keys();
        if let Some(unknown) = names.find(|name| !expected.contains(&name.as_str())) {
            return Err(format!("仕様にない {unknown}: {message}"));
        }
        if let Some(method) = message["method"].as_str() {
            // `initialize` に応えるまでに送れるもの（進み具合は、頼んでいないので送れない）。
            let early = [
                "window/showMessage",
                "window/logMessage",
                "window/showMessageRequest",
                "telemetry/event",
            ];
            if !self.is_initialized && !early.contains(&method) {
                return Err(format!("initialize に応える前に送った: {message}"));
            }
            spec::check_sent(message, &self.capabilities)?;
            // 頼む編集も、応答の編集と同じく、開いていない文書を指せない。
            return match method {
                "workspace/applyEdit" => spec::check_uris(&message["params"], &self.opened),
                _ => Ok(()),
            };
        }
        let asked = self.pending.remove(&message["id"].to_string());
        let (method, params) = asked.ok_or_else(|| format!("待っていない応答: {message}"))?;
        self.is_initialized |= method == "initialize" && message.get("result").is_some();
        spec::check_response(
            &method,
            &params,
            message,
            &self.capabilities,
            self.check_result,
        )?;
        spec::check_uris(&message["result"], &self.opened)
    }

    /// `id` への応答の全体。
    pub fn response(&mut self, id: i64) -> Value {
        self.response_to(&json!(id))
    }

    /// 番号を決めて送った要求への、応答の全体。
    pub fn response_to(&mut self, id: &Value) -> Value {
        let is_answer = |message: &Value| message["id"] == *id && message.get("method").is_none();
        // 後に送った要求の答えが、先に届いていることがある。
        if let Some(at) = self.others.iter().position(is_answer) {
            return self.others.remove(at);
        }
        loop {
            let message = self.receive();
            if is_answer(&message) {
                return message;
            }
            self.others.push(message);
        }
    }

    /// 要求を送り、結果を返す。
    ///
    /// # Panics
    ///
    /// 誤りが返ったとき。
    pub fn request(&mut self, method: &str, params: &Value) -> Value {
        let id = self.send(method, params);
        let response = self.response(id);
        assert!(response.get("error").is_none(), "{method}: {response}");
        response["result"].clone()
    }

    /// 決まった言語の文書を開く。
    pub fn did_open(&mut self, path: &Path, text: &str) {
        self.did_open_as(self.language, path, text);
    }

    /// `language` の文書を開く。
    pub fn did_open_as(&mut self, language: &str, path: &Path, text: &str) {
        self.documents.insert(uri(path), text.to_owned());
        self.opened.insert(uri(path));
        self.versions.insert(uri(path), 1);
        self.notify(
            "textDocument/didOpen",
            &json!({"textDocument": {
                "uri": uri(path), "languageId": language, "version": 1, "text": text
            }}),
        );
    }

    /// `changes` は `contentChanges`。
    pub fn did_change(&mut self, path: &Path, changes: &Value) {
        // 一部だけの変更は、サーバーと同じ計算をしないよう、追わない。
        let last = changes.as_array().and_then(|changes| changes.last());
        match last.filter(|change| change.get("range").is_none()) {
            Some(change) => {
                let text = change["text"].as_str().unwrap().to_owned();
                self.documents.insert(uri(path), text);
            }
            None => {
                self.documents.remove(&uri(path));
            }
        }
        // 版は、変更のたびに増える。
        let version = self.versions.entry(uri(path)).or_insert(1);
        *version += 1;
        let version = *version;
        self.notify(
            "textDocument/didChange",
            &json!({
                "textDocument": {"uri": uri(path), "version": version},
                "contentChanges": changes,
            }),
        );
    }

    /// 文書を閉じる。
    pub fn did_close(&mut self, path: &Path) {
        self.documents.remove(&uri(path));
        self.opened.remove(&uri(path));
        self.versions.remove(&uri(path));
        self.notify(
            "textDocument/didClose",
            &json!({"textDocument": {"uri": uri(path)}}),
        );
    }

    /// `kind` は、作成が 1、変更が 2、削除が 3。
    pub fn file_changed(&mut self, path: &Path, kind: u32) {
        self.notify(
            "workspace/didChangeWatchedFiles",
            &json!({"changes": [{"uri": uri(path), "type": kind}]}),
        );
    }

    /// 終わるのを待ち、終了コードを返す。
    pub fn exit_code(&mut self) -> Option<i32> {
        for _ in 0..500 {
            if let Some(status) = self.process.try_wait().unwrap() {
                return status.code();
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("サーバーが終わらない");
    }

    /// 終わらせて、標準エラーに出したものを返す。
    pub fn finish(&mut self) -> String {
        self.request("shutdown", &Value::Null);
        self.notify("exit", &Value::Null);
        assert_eq!(self.exit_code(), Some(0));
        let mut written = String::new();
        let mut errors = self.errors.take().unwrap();
        errors.read_to_string(&mut written).unwrap();
        written
    }
}

fn clamp_position(position: &mut Value, text: &str, is_utf8: bool) {
    let Some(line) = position["line"].as_u64() else {
        return;
    };
    let lines: Vec<&str> = text.split('\n').collect();
    let last = lines.len() - 1;
    let is_after = line > last as u64;
    let line = usize::try_from(line).unwrap_or(last).min(last);
    // 行に含めないのは、改行の一部の `\r` だけ。
    let line_text = match lines[line].strip_suffix('\r') {
        Some(text) if line < last => text,
        _ => lines[line],
    };
    let length = if is_utf8 {
        line_text.len()
    } else {
        line_text.encode_utf16().count()
    } as u64;
    let column = position["character"].as_u64();
    let column = column.filter(|_| !is_after).unwrap_or(length);
    *position = json!({"line": line, "character": column.min(length)});
}

impl Drop for Client {
    fn drop(&mut self) {
        self.process.kill().ok();
        self.process.wait().ok();
    }
}

fn read(output: &mut impl std::io::BufRead) -> Option<Value> {
    let mut length = 0;
    loop {
        let mut line = String::new();
        if output.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line
            .strip_suffix("\r\n")
            .expect("ヘッダーの行が CRLF で終わらない");
        match line {
            "" => break,
            header => length = header.strip_prefix("Content-Length: ")?.parse().ok()?,
        }
    }
    let mut body = vec![0; length];
    output.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

/// Taso Code と同じ書き方の URI。絶対パスでなければ、`untitled:` などの URI をそのまま書いたもの。
pub fn uri(path: &Path) -> String {
    if path.is_relative() {
        return path.to_str().unwrap().to_owned();
    }
    let mut uri = String::from("file://");
    let mut path = path.to_str().unwrap().to_owned();
    if cfg!(windows) {
        path = format!("/{}", path.replace('\\', "/"));
    }
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            write!(uri, "%{byte:02X}").unwrap();
        }
    }
    uri
}

/// `path` の、`line` 行 `column` 列を指す `params`。
pub fn at(path: &Path, line: usize, column: usize) -> Value {
    json!({
        "textDocument": {"uri": uri(path)},
        "position": {"line": line, "character": column},
    })
}

/// `text` の中の `needle` の先頭（ASCII だけの行で使う）。
pub fn place(text: &str, needle: &str) -> (usize, usize) {
    let offset = text.find(needle).unwrap_or_else(|| panic!("{needle}"));
    let before = &text[..offset];
    let line = before.matches('\n').count();
    (line, offset - before.rfind('\n').map_or(0, |at| at + 1))
}

/// ディレクトリ `root` を、`files` だけがあるものに作り直す。
///
/// `root` は丸ごと消すので、`CARGO_TARGET_TMPDIR` の下の、試験ごとの場所を渡す。
pub fn project(root: &Path, files: &[(&str, &str)]) {
    fs::remove_dir_all(root).ok();
    fs::create_dir_all(root).unwrap();
    for (name, text) in files {
        write_file(&root.join(name), text);
    }
}

/// 親のディレクトリも作って書く。
pub fn write_file(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}
