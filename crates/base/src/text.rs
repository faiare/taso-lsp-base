//! 開いている文書の内容と、`didOpen`・`didChange` の反映。
//!
//! 相手（JavaScript など）の文字列は、サロゲートペアの片側だけを持てる。`😀` を `😁` にする編集が、後ろの
//! 片側だけの差し替えや、片側ずつの 2 つの編集で届くこともある。Rust の文字列では片側を表せないので、
//! `U+FFFD` で見せ、もとの値を別に覚えておき、相方が届いたら 1 つの文字に戻す。
//!
//! `U+FFFD` は、UTF-16 での長さが片側と同じなので、片側が残っていても位置はずれない。

use lsp_types::TextDocumentContentChangeEvent;

use crate::position::Encoding;
use crate::transport::Marked;

const REPLACEMENT: char = char::REPLACEMENT_CHARACTER;

/// 文書の内容。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Text {
    shown: String,
    /// `shown` の `U+FFFD` のうち、片側の代わりのものの場所と、もとの値。場所の順。ふつうは空。
    halves: Vec<(usize, u16)>,
}

impl From<String> for Text {
    fn from(shown: String) -> Self {
        let halves = Vec::new();
        Self { shown, halves }
    }
}

impl Text {
    /// `didOpen` の文書の内容。`marked` は、その知らせと一緒に読んだもの。
    #[must_use]
    pub fn open(shown: String, marked: &Marked) -> Self {
        let halves = marked.opened(&shown);
        Self { shown, halves }
    }

    /// 片側は `U+FFFD` になっている。
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.shown
    }

    /// 片側だけの文字が残っているか。
    ///
    /// 残っている間に、文書の一部を写した編集（整形や改名など）を返すと、相手の文書に `U+FFFD` が入りうる。
    #[must_use]
    pub fn has_halves(&self) -> bool {
        !self.halves.is_empty()
    }

    /// `didChange` の変更を、順に当てる。`marked` は、その知らせと一緒に読んだもの。
    ///
    /// 範囲のない変更は、全体を置き換える。終わりが始まりより前にある、壊れた範囲は、始まりの位置への挿入とみなす。
    pub fn apply(
        &mut self,
        encoding: Encoding,
        changes: &[TextDocumentContentChangeEvent],
        marked: &Marked,
    ) {
        for (at, change) in changes.iter().enumerate() {
            let halves = marked.changed(at, &change.text);
            match change.range {
                Some(range) => {
                    let from = encoding.locate(&self.shown, range.start);
                    let to = encoding.locate(&self.shown, range.end).max(from);
                    self.replace(from, to, &change.text, halves);
                }
                None => {
                    self.shown.clone_from(&change.text);
                    self.halves = halves;
                }
            }
        }
    }

    /// 範囲の端は、バイトの位置と、そこにある文字のサロゲートペアの間を指しているか。
    fn replace(
        &mut self,
        (mut start, splits_first): (usize, bool),
        (mut end, splits_last): (usize, bool),
        new: &str,
        halves: Vec<(usize, u16)>,
    ) {
        // 新しい文字と隣り合って、1 つの文字になりうる片側。
        let before = start.checked_sub(REPLACEMENT.len_utf8());
        let before = before.and_then(|before| self.half(before));
        let after = self.half(end);
        let is_plain = halves.is_empty() && before.is_none() && after.is_none();
        if is_plain && !splits_first && !splits_last {
            self.splice(start, end, new, []);
            return;
        }

        let mut units = Vec::with_capacity(new.len() + 2);
        if splits_first {
            units.extend(self.shown[start..].encode_utf16().next());
        } else if let Some(before) = before {
            units.push(before);
            start -= REPLACEMENT.len_utf8();
        }
        let mut copied = 0;
        for (at, half) in halves {
            units.extend(new[copied..at].encode_utf16());
            units.push(half);
            copied = at + REPLACEMENT.len_utf8();
        }
        units.extend(new[copied..].encode_utf16());
        if splits_last {
            units.extend(self.shown[end..].encode_utf16().nth(1));
            end += self.shown[end..].chars().next().map_or(0, char::len_utf8);
        } else if let Some(after) = after {
            units.push(after);
            end += REPLACEMENT.len_utf8();
        }

        let mut joined = String::with_capacity(new.len() + 2 * REPLACEMENT.len_utf8());
        let mut left = Vec::new();
        for character in char::decode_utf16(units) {
            joined.push(character.unwrap_or_else(|half| {
                left.push((joined.len(), half.unpaired_surrogate()));
                REPLACEMENT
            }));
        }
        self.splice(start, end, &joined, left);
    }

    /// `at` にある片側の値。
    fn half(&self, at: usize) -> Option<u16> {
        let found = self.halves.binary_search_by_key(&at, |(at, _)| *at);
        found.ok().map(|found| self.halves[found].1)
    }

    /// `start..end` を `new` にする。`halves` は、`new` の中の片側。
    fn splice(
        &mut self,
        start: usize,
        end: usize,
        new: &str,
        halves: impl IntoIterator<Item = (usize, u16)>,
    ) {
        self.shown.replace_range(start..end, new);
        let first = self.halves.partition_point(|(at, _)| *at < start);
        let last = self.halves.partition_point(|(at, _)| *at < end);
        for (at, _) in &mut self.halves[last..] {
            *at = *at - end + start + new.len();
        }
        let halves = halves.into_iter().map(|(at, half)| (start + at, half));
        self.halves.splice(first..last, halves);
    }
}
