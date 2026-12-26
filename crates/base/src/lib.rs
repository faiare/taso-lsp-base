//! Taso Code の言語サーバーに共通の土台。
//!
//! 関数と小さな型だけを置く。スレッドもループも持たず、使う側に trait の実装を求めない。

pub mod position;
pub mod text;
pub mod transport;
pub mod uri;
