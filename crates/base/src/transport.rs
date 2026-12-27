//! 標準入出力での、メッセージの読み書き。
//!
//! `lsp-server` の読み取りは使わない。知らされた長さの領域を、届く前に確保して落ちる。応答も、いったん
//! [`serde_json::Value`] に組み立てるので、大きな答えで時間とメモリを多く使う。

use std::io::{self, BufRead, Read as _, Write};

use lsp_server::{Message, RequestId};
use serde_json::Value;

/// 送るもの。
#[derive(Clone, Debug)]
pub enum Outgoing {
    /// `lsp-server` のメッセージ。
    Message(Message),
    /// 結果を JSON にしてある応答。
    Answer {
        /// 応える要求の番号。
        id: RequestId,
        /// 正しい JSON であること。確かめずに、そのまま書く。
        result: String,
    },
}

/// 届いたもの。
#[derive(Clone, Debug)]
pub struct Incoming {
    /// 対のないサロゲートは、`U+FFFD` になっている。
    pub message: Message,
    /// 対のないサロゲートの、もとの値。
    pub marked: Marked,
}

/// 知らせの中の、対のないサロゲートのもとの値。文書に反映するとき、[`crate::text::Text`] に渡す。
///
/// [`Default`] は、対のないサロゲートのないもの。
#[derive(Clone, Debug, Default)]
pub struct Marked(
    /// 対のないサロゲートを、`U+FFFD` でなく、値の分かる別の文字（[`MARK`]）にして読んだ `params`。
    ///
    /// 同じ場所の文字を [`Incoming::message`] と比べれば、本物の `U+FFFD` や、もともとあった同じ文字と
    /// 見分けられる。
    Option<Value>,
);

/// サロゲートの値に足すと、私用領域の文字 `U+E000`〜`U+E7FF` になる。UTF-8 での長さは `U+FFFD` と同じ。
const MARK: u16 = 0x800;

impl Marked {
    /// `didOpen` の文書の内容 `text` の中の、対のないサロゲートの場所と値。
    pub(crate) fn opened(&self, text: &str) -> Vec<(usize, u16)> {
        self.halves(text, |params| &params["textDocument"]["text"])
    }

    /// `didChange` の `at` 番目の変更の `text` の中の、対のないサロゲートの場所と値。
    pub(crate) fn changed(&self, at: usize, text: &str) -> Vec<(usize, u16)> {
        self.halves(text, |params| &params["contentChanges"][at]["text"])
    }

    fn halves(&self, text: &str, find: impl Fn(&Value) -> &Value) -> Vec<(usize, u16)> {
        let Some(marked) = self.0.as_ref().and_then(|params| find(params).as_str()) else {
            return Vec::new();
        };
        let replaced = text.match_indices(char::REPLACEMENT_CHARACTER);
        let halves = replaced.filter_map(|(at, _)| {
            let mark = marked.get(at..)?.chars().next()?;
            let half = u16::try_from(u32::from(mark)).ok()?.checked_sub(MARK)?;
            matches!(half, 0xd800..=0xdfff).then_some((at, half))
        });
        halves.collect()
    }
}

/// 次のメッセージ。入力が閉じていれば、途中まで届いていても `None`。
///
/// # Errors
///
/// 壊れたメッセージは [`io::ErrorKind::InvalidData`]。続けて、その後ろを読める。長さが読めないか、本文と
/// 合わないときは、読み残した本文を飛ばして次のメッセージを探すので、`InvalidData` が続いたり、いくつかの
/// メッセージを失ったりすることがある。ほかは、入力を読めないとき。
pub fn read(input: &mut impl BufRead) -> io::Result<Option<Incoming>> {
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
        // 読み残しが `Content-Length:` で始まることもあるので、つながった行かどうかを先に見る。
        if let Some(found) = length_after_body(&line) {
            length = Some(found);
        } else if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case(CONTENT_LENGTH)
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
    let error = match serde_json::from_slice(&body) {
        Ok(message) => {
            let marked = Marked::default();
            return Ok(Some(Incoming { message, marked }));
        }
        Err(error) => error,
    };
    let Some(marked) = replace_unpaired_surrogates(&mut body) else {
        return Err(invalid(error));
    };
    let message = serde_json::from_slice(&body).map_err(invalid)?;
    // 文書の内容が届くのは、知らせだけ。
    let marked = match message {
        Message::Notification(_) => match serde_json::from_slice(&marked).map_err(invalid)? {
            Message::Notification(notice) => Some(notice.params),
            _ => None,
        },
        _ => None,
    };
    let marked = Marked(marked);
    Ok(Some(Incoming { message, marked }))
}

const CONTENT_LENGTH: &str = "Content-Length";

/// 読み残した本文のすぐ後に続く `Content-Length` の値。
///
/// 本文の終わりには改行がないので、長さの分からなかった本文は、次のメッセージの最初のヘッダーと 1 行になる。
/// ここで拾わないと、その次の本文も読み残し、後ろのメッセージをすべて失う。
fn length_after_body(line: &str) -> Option<u64> {
    let (before, value) = line.rsplit_once(':')?;
    let at = before.len().checked_sub(CONTENT_LENGTH.len())?;
    let (body, name) = before.split_at_checked(at)?;
    // `X-Content-Length` のような、別のヘッダーは拾わない。
    let follows_body = body.ends_with(['}', ']']) && name.eq_ignore_ascii_case(CONTENT_LENGTH);
    follows_body.then(|| value.trim().parse().ok())?
}

/// JSON の文字列の、対のない `\ud800` などを `\ufffd` にする。
///
/// 返すのは、代わりに値に [`MARK`] を足したもの。対のないものがなければ `None`。
///
/// JavaScript の文字列には、絵文字の片側だけを消した途中などで、対のないものがある。UTF-16 での長さは同じ
/// なので、この後の編集の位置もずれない。
fn replace_unpaired_surrogates(json: &mut [u8]) -> Option<Vec<u8>> {
    let mut marked = None;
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
            Some(half @ 0xd800..=0xdfff) => {
                let digits = at + 2..at + 6;
                let marked = marked.get_or_insert_with(|| json.to_vec());
                marked[digits.clone()].copy_from_slice(format!("{:04x}", half + MARK).as_bytes());
                json[digits].copy_from_slice(b"fffd");
                6
            }
            // `\\ud800` の 2 つ目の `\` は、エスケープの始まりでない。
            _ => 2,
        };
    }
    marked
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
