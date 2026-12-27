//! 試験の書いたとおりに応える、にせのサーバー。
//!
//! - `params.fake.send`（`initialize` では `params.capabilities.experimental.fake.send`）の文字列を、
//!   1 つずつ本文として送る。なければ、要求には `null` の結果で応える（`initialize` には `{"capabilities": {}}`）。
//! - `params.fake.raw` の文字列は、ヘッダーも付けずにそのまま送る。
//! - 届いた本文を、1 行ずつ標準エラーに書く。
//! - `exit` で終わる。終了コードは `params.code`。なければ 0。
//! - 入力が閉じたら、終了コード 7 で終わる。

use std::io::{self, BufRead, Read as _, Write as _};

use serde_json::{Value, json};

fn main() -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    loop {
        let mut length = None;
        loop {
            let mut line = String::new();
            if input.read_line(&mut line)? == 0 {
                std::process::exit(7);
            }
            match line.trim_end() {
                "" => break,
                line => {
                    let value = line.strip_prefix("Content-Length: ");
                    length = value.and_then(|value| value.parse().ok()).or(length);
                }
            }
        }
        let mut body = vec![0; length.expect("長さがない")];
        input.read_exact(&mut body)?;
        eprintln!("{}", String::from_utf8_lossy(&body));
        let message: Value = serde_json::from_slice(&body)?;
        let params = &message["params"];
        if message["method"] == "exit" {
            let code = params["code"].as_i64().unwrap_or(0);
            std::process::exit(i32::try_from(code).unwrap());
        }
        let is_initialize = message["method"] == "initialize";
        let fake = if is_initialize {
            &params["capabilities"]["experimental"]["fake"]
        } else {
            &params["fake"]
        };
        if let Some(raw) = fake["raw"].as_str() {
            output.write_all(raw.as_bytes())?;
        }
        let mut bodies: Vec<String> = Vec::new();
        if let Some(send) = fake["send"].as_array() {
            bodies.extend(send.iter().map(|body| body.as_str().unwrap().to_owned()));
        } else if message.get("id").is_some() && message.get("method").is_some() {
            let result = if is_initialize {
                json!({"capabilities": {}})
            } else {
                Value::Null
            };
            let answer = json!({"jsonrpc": "2.0", "id": message["id"], "result": result});
            bodies.push(answer.to_string());
        }
        for body in bodies {
            write!(output, "Content-Length: {}\r\n\r\n{body}", body.len())?;
        }
        output.flush()?;
    }
}
