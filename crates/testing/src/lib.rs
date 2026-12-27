//! Taso Code の言語サーバーの、試験に共通の土台。dev-dependency としてだけ使う。
//!
//! | モジュール | 役割 |
//! |---|---|
//! | [`client`] | サーバーを起動して話す相手 |
//! | [`spec`] | LSP 3.18 の metaModel との、型の照合 |
//! | [`samples`] | metaModel の型から作る、値の例 |
//!
//! 機能ごとの決まりと補助の関数は、使う側に置く。[`client::Client`] を包んだ型を作り、
//! [`Deref`](std::ops::Deref) と [`DerefMut`](std::ops::DerefMut) で開くと、`impl` を足せる。
//!
//! 試験のためのものなので、思ったとおりでなければ panic する。

pub mod client;
pub mod samples;
pub mod spec;
