//! LSP の位置（行と列）と、ソースの中のバイトの位置の変換。
//!
//! 行は `\n` だけで区切る。使う側（Taso Code）のエディターと同じ数え方で、単独の `\r` は
//! 行の中の文字とみなす。

use std::ops::Range;

use lsp_types::{Position, PositionEncodingKind};
use serde_json::Value;

/// 列の数え方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    /// UTF-8 のバイトの数。
    Utf8,
    /// UTF-16 の単位の数。サロゲートペアは 2。
    Utf16,
}

impl Encoding {
    /// 相手が受け付ければ、変換の軽い UTF-8。だめなら、必ず使える UTF-16。
    ///
    /// `accepted` は、相手の宣言した `positionEncodings`。宣言がなければ [`Value::Null`]。
    #[must_use]
    pub fn choose(accepted: &Value) -> Self {
        let utf8 = PositionEncodingKind::UTF8;
        let mut accepted = accepted.as_array().into_iter().flatten();
        if accepted.any(|kind| kind == utf8.as_str()) {
            Self::Utf8
        } else {
            Self::Utf16
        }
    }

    /// `initialize` の答えの `positionEncoding` に書く値。
    #[must_use]
    pub fn kind(self) -> PositionEncodingKind {
        match self {
            Self::Utf8 => PositionEncodingKind::UTF8,
            Self::Utf16 => PositionEncodingKind::UTF16,
        }
    }

    fn units(self, character: char) -> usize {
        match self {
            Self::Utf8 => character.len_utf8(),
            Self::Utf16 => character.len_utf16(),
        }
    }

    /// 行や列が足りなければ行末か末尾に、文字の途中ならその文字の先頭に丸める。
    #[must_use]
    pub fn offset(self, text: &str, position: Position) -> usize {
        self.locate(text, position).0
    }

    /// [`Self::offset`] と、そこにある文字のサロゲートペアの間を指しているか。
    pub(crate) fn locate(self, text: &str, position: Position) -> (usize, bool) {
        let Some(start) = line_start(text.as_bytes(), position.line as usize) else {
            return (text.len(), false);
        };
        let rest = &text[start..];
        let line = match rest.split_once('\n') {
            // 落とすのは、改行の一部だけ。
            Some((line, _)) => line.strip_suffix('\r').unwrap_or(line),
            None => rest,
        };
        let asked = position.character as usize;
        let mut column = 0;
        for (at, character) in line.char_indices() {
            let before = column;
            column += self.units(character);
            if column > asked {
                return (start + at, self == Self::Utf16 && before < asked);
            }
        }
        (start + line.len(), false)
    }

    /// ディスクのファイルは UTF-8 とは限らないので、バイトのまま受け取る。末尾を超えれば、末尾に丸める。
    #[must_use]
    pub fn position(self, source: &[u8], offset: usize) -> Position {
        let before = &source[..offset.min(source.len())];
        let start = before
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |newline| newline + 1);
        written(newlines(before), self.length(&before[start..]))
    }

    /// 1 行の中の `text` の長さ。
    fn length(self, text: &[u8]) -> usize {
        if text.is_ascii() {
            return text.len();
        }
        let text = String::from_utf8_lossy(text);
        text.chars().map(|character| self.units(character)).sum()
    }

    /// バイトの範囲の両端を、[`Self::position`] で変換したもの。
    #[must_use]
    pub fn range(self, source: &[u8], range: Range<usize>) -> lsp_types::Range {
        lsp_types::Range::new(
            self.position(source, range.start),
            self.position(source, range.end),
        )
    }
}

fn newlines(text: &[u8]) -> usize {
    text.iter().filter(|byte| **byte == b'\n').count()
}

/// 0 から数えて `line` 番目の行の始まり。なければ `None`。
fn line_start(text: &[u8], line: usize) -> Option<usize> {
    const BLOCK: usize = 1024;
    if line == 0 {
        return Some(0);
    }
    let mut left = line;
    for (at, block) in text.chunks(BLOCK).enumerate() {
        // まとめて数えられるので、1 行ずつ探すより速い。
        let count = newlines(block);
        if count >= left {
            let mut found = block.iter().enumerate().filter(|(_, byte)| **byte == b'\n');
            return found.nth(left - 1).map(|(inner, _)| at * BLOCK + inner + 1);
        }
        left -= count;
    }
    None
}

fn written(line: usize, column: usize) -> Position {
    Position::new(
        u32::try_from(line).unwrap_or(u32::MAX),
        u32::try_from(column).unwrap_or(u32::MAX),
    )
}

/// 1 つのソースの、多くの位置をまとめて変換したもの。[`Encoding::position`] は、呼ぶたびに先頭から数える。
#[derive(Clone, Debug)]
pub struct Positions(Vec<(usize, Position)>);

impl Positions {
    /// `offsets` は、後で尋ねる位置のすべて。順は問わず、重なってもよい。
    #[must_use]
    pub fn new(
        encoding: Encoding,
        source: &[u8],
        offsets: impl IntoIterator<Item = usize>,
    ) -> Self {
        let mut offsets: Vec<usize> = offsets.into_iter().collect();
        offsets.sort_unstable();
        offsets.dedup();
        let (mut before, mut line, mut column) = (0, 0, 0);
        let positions = offsets.into_iter().map(|offset| {
            let end = offset.min(source.len());
            let passed = &source[before..end];
            before = end;
            let mut last = passed;
            if let Some(newline) = passed.iter().rposition(|byte| *byte == b'\n') {
                line += newlines(passed);
                column = 0;
                last = &passed[newline + 1..];
            }
            column += encoding.length(last);
            (offset, written(line, column))
        });
        Self(positions.collect())
    }

    /// `new` に渡していない位置は、渡したもののうちすぐ後のものになる。
    #[must_use]
    pub fn position(&self, offset: usize) -> Position {
        let at = self.0.partition_point(|(known, _)| *known < offset);
        self.0
            .get(at)
            .map(|(_, position)| *position)
            .unwrap_or_default()
    }

    /// バイトの範囲の両端を、[`Self::position`] で変換したもの。両端とも `new` に渡しておく。
    #[must_use]
    pub fn range(&self, range: Range<usize>) -> lsp_types::Range {
        lsp_types::Range::new(self.position(range.start), self.position(range.end))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_found_in_long_texts() {
        let text = "ab\n".repeat(2000);
        for line in 0..=2000 {
            assert_eq!(line_start(text.as_bytes(), line), Some(line * 3));
        }
        assert_eq!(line_start(text.as_bytes(), 2001), None);
        assert_eq!(line_start(b"", 1), None);
    }
}
