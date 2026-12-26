//! Taso Code の言語サーバーに共通の土台。
//!
//! 関数と小さな型だけを置く。スレッドもループも持たず、使う側に trait の実装を求めない。
//!
//! | モジュール | 役割 |
//! |---|---|
//! | [`transport`] | メッセージの読み書き |
//! | [`text`] | 開いている文書の内容と、変更の反映 |
//! | [`position`] | LSP の位置と、バイトの位置の変換 |
//! | [`uri`] | `file:` の URI と、パスの変換 |
//!
//! # 使い方
//!
//! 読んで、文書に反映し、位置を変換して、答えを書く。
//!
//! ```
//! use std::io::ErrorKind;
//!
//! use lsp_server::Message;
//! use lsp_types::{DidChangeTextDocumentParams, DidOpenTextDocumentParams, HoverParams};
//! use taso_lsp_base::position::Encoding;
//! use taso_lsp_base::text::Text;
//! use taso_lsp_base::transport::{self, Outgoing};
//! use taso_lsp_base::uri;
//!
//! # fn framed(body: &str) -> String {
//! #     format!("Content-Length: {}\r\n\r\n{body}", body.len())
//! # }
//! # let input = [
//! #     r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///a.php","languageId":"php","version":1,"text":"a 😀 b"}}}"#,
//! #     "{",
//! #     r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///a.php","version":2},"contentChanges":[{"range":{"start":{"line":0,"character":3},"end":{"line":0,"character":4}},"text":"\ude01"}]}}"#,
//! #     r#"{"jsonrpc":"2.0","id":1,"method":"textDocument/hover","params":{"textDocument":{"uri":"file:///a.php"},"position":{"line":0,"character":5}}}"#,
//! # ].map(framed).concat();
//! # let mut input = input.as_bytes();
//! # let mut output = Vec::new();
//! // 相手の `initialize` の `general.positionEncodings` から決める。
//! let encoding = Encoding::choose(&serde_json::json!(["utf-16"]));
//! let mut text = Text::default();
//!
//! loop {
//!     let incoming = match transport::read(&mut input) {
//!         Ok(Some(incoming)) => incoming,
//!         // 壊れたメッセージは飛ばす。次は読める。
//!         Err(error) if error.kind() == ErrorKind::InvalidData => continue,
//!         // 相手が閉じた。
//!         Ok(None) => break,
//!         Err(error) => return Err(error.into()),
//!     };
//!     match incoming.message {
//!         Message::Notification(sent) if sent.method == "textDocument/didOpen" => {
//!             let params: DidOpenTextDocumentParams = serde_json::from_value(sent.params)?;
//!             assert!(uri::to_path(&params.text_document.uri).is_some());
//!             // `marked` は、必ず同じ知らせのものを渡す。
//!             text = Text::open(params.text_document.text, &incoming.marked);
//!         }
//!         Message::Notification(sent) if sent.method == "textDocument/didChange" => {
//!             let params: DidChangeTextDocumentParams = serde_json::from_value(sent.params)?;
//!             text.apply(encoding, &params.content_changes, &incoming.marked);
//!         }
//!         Message::Request(asked) if asked.method == "textDocument/hover" => {
//!             let params: HoverParams = serde_json::from_value(asked.params)?;
//!             let position = params.text_document_position_params.position;
//!             let offset = encoding.offset(text.as_str(), position);
//!             let range = encoding.range(text.as_str().as_bytes(), offset..offset + 1);
//!             let hover = serde_json::json!({"contents": "b", "range": range});
//!             let result = hover.to_string();
//!             Outgoing::Answer { id: asked.id, result }.write(&mut output)?;
//!         }
//!         _ => {}
//!     }
//! }
//!
//! // 絵文字の後ろの片側だけを差し替える編集も、1 つの文字になる。
//! assert_eq!(text.as_str(), "a 😁 b");
//! // 真の間は、整形や改名などの、文書を書き換える答えを断る。
//! assert!(!text.has_halves());
//! # let answer = transport::read(&mut output.as_slice())?.unwrap().message;
//! # let answer = serde_json::to_value(answer)?;
//! # assert_eq!(answer["result"]["range"]["start"]["character"], 5);
//! # assert_eq!(answer["result"]["range"]["end"]["character"], 6);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

pub mod position;
pub mod text;
pub mod transport;
pub mod uri;
