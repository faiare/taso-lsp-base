//! 標準入出力での、メッセージの読み書き。
//!
//! `lsp-server` の読み取りは使わない。知らされた長さの領域を、届く前に確保して落ちる。応答も、いったん
//! [`serde_json::Value`] に組み立てるので、大きな答えで時間とメモリを多く使う。

use std::io::{self, BufRead, Read as _, Write};

use lsp_server::{Message, RequestId};

/// 送るもの。
#[derive(Clone, Debug)]
pub enum Outgoing {
    Message(Message),
    /// 結果を JSON にしてある応答。
    Answer {
        id: RequestId,
        /// 正しい JSON であること。確かめずに、そのまま書く。
        result: String,
    },
}

/// 次のメッセージ。入力が閉じていれば、途中まで届いていても `None`。
///
/// # Errors
///
/// 壊れたメッセージは [`io::ErrorKind::InvalidData`]。続けて、その後ろを読める。ほかは、入力を読めないとき。
pub fn read(input: &mut impl BufRead) -> io::Result<Option<Message>> {
    let mut length = None;
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line)? == 0 {
            return Ok(None);
        }
        if line == b"\r\n" {
            break;
        }
        // 読めない行は飛ばす。ここでやめると、残りのヘッダーと本文を、次のメッセージとして読んでしまう。
        let line = String::from_utf8_lossy(&line);
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("Content-Length")
        {
            length = value.trim().parse::<u64>().ok();
        }
    }
    let length = length.ok_or_else(|| invalid("no valid Content-Length"))?;
    // 長さは相手の言い値なので、届いた分だけ確保する。
    let mut body = Vec::new();
    let read = input.take(length).read_to_end(&mut body)?;
    if (read as u64) < length {
        return Ok(None);
    }
    // 普通のメッセージを遅くしないよう、読めなかったときだけ直す。
    if let Ok(message) = serde_json::from_slice(&body) {
        return Ok(Some(message));
    }
    replace_unpaired_surrogates(&mut body);
    serde_json::from_slice(&body).map(Some).map_err(invalid)
}

/// JSON の文字列の、対のない `\ud800` などを `\ufffd` にする。
///
/// JavaScript の文字列には、絵文字の片側だけを消した途中などで、対のないものがある。UTF-16 での長さは同じ
/// なので、この後の編集の位置もずれない。
fn replace_unpaired_surrogates(json: &mut [u8]) {
    let mut at = 0;
    while at < json.len() {
        if json[at] != b'\\' {
            at += 1;
            continue;
        }
        at += match escaped_unit(json, at) {
            Some(0xd800..=0xdbff)
                if matches!(escaped_unit(json, at + 6), Some(0xdc00..=0xdfff)) =>
            {
                12
            }
            Some(0xd800..=0xdfff) => {
                json[at + 2..at + 6].copy_from_slice(b"fffd");
                6
            }
            // `\\ud800` の 2 つ目の `\` は、エスケープの始まりでない。
            _ => 2,
        };
    }
}

/// `json` の `at` から始まる `\uXXXX` の値。
fn escaped_unit(json: &[u8], at: usize) -> Option<u16> {
    let digits = json.get(at..at + 6)?.strip_prefix(b"\\u")?;
    u16::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
}

fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

impl Outgoing {
    /// 1 つ書き、すぐに届ける。
    ///
    /// # Errors
    ///
    /// 相手が閉じているとき。
    pub fn write(&self, output: &mut impl Write) -> io::Result<()> {
        match self {
            Self::Message(message) => message.write(output),
            Self::Answer { id, result } => {
                let id = serde_json::to_string(id)?;
                let start = format!(r#"{{"jsonrpc":"2.0","id":{id},"result":"#);
                let length = start.len() + result.len() + 1;
                write!(output, "Content-Length: {length}\r\n\r\n{start}{result}}}")?;
                output.flush()
            }
        }
    }
}
