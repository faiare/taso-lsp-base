//! `file:` の URI と、ディスクのパスの変換。

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use lsp_types::Uri;

/// スキームが `file` か。ホストの付いたものなど、[`to_path`] でパスにできないものも含む。
#[must_use]
pub fn is_file(uri: &Uri) -> bool {
    let scheme = uri.as_str().split(':').next();
    scheme.is_some_and(|scheme| scheme.eq_ignore_ascii_case("file"))
}

/// 絶対パスの URI。相対パス、UTF-8 でないパス、Windows の共有フォルダーなどは `None`。
///
/// 使う側（Taso Code）は URI を文字列で比べるので、同じく unreserved と `/` のほかをすべて
/// `%XX` にする。
#[must_use]
pub fn from_path(path: &Path) -> Option<Uri> {
    if !path.is_absolute() {
        return None;
    }
    let path = path.to_str()?;
    let path = if cfg!(windows) {
        with_slashes(path)?
    } else {
        path.to_owned()
    };
    let mut uri = String::from("file://");
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            write!(uri, "%{byte:02X}").ok()?;
        }
    }
    uri.parse().ok()
}

/// `file://` の URI のパス。ほかのスキームと、ホストの付いたものは `None`。
#[must_use]
pub fn to_path(uri: &Uri) -> Option<PathBuf> {
    let encoded = uri.as_str().strip_prefix("file://")?;
    if !encoded.starts_with('/') {
        return None;
    }
    let mut path = Vec::with_capacity(encoded.len());
    let mut bytes = encoded.bytes();
    while let Some(byte) = bytes.next() {
        path.push(if byte == b'%' {
            let mut digit = || char::from(bytes.next()?).to_digit(16);
            u8::try_from(digit()? * 16 + digit()?).ok()?
        } else {
            byte
        });
    }
    let path = String::from_utf8(path).ok()?;
    Some(if cfg!(windows) {
        without_slash(&path).into()
    } else {
        path.into()
    })
}

/// Windows のパス `C:\a` を、URI に書く `/C:/a` にしたもの。
///
/// 共有フォルダーなど、`\\` で始まるものは `None`。URI では、ホストを書くことになる。
fn with_slashes(path: &str) -> Option<String> {
    (!path.starts_with(r"\\")).then(|| format!("/{}", path.replace('\\', "/")))
}

/// [`with_slashes`] の逆。区切りは `/` のまま。Windows では、どちらで書いても同じパスになる。
fn without_slash(path: &str) -> &str {
    match path.as_bytes() {
        [b'/', drive, b':', ..] if drive.is_ascii_alphabetic() => &path[1..],
        _ => path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Windows でしか通らない所も、どの環境でも確かめる。
    #[test]
    fn paths_of_windows_are_written_with_slashes() {
        assert_eq!(with_slashes(r"C:\a b\c").as_deref(), Some("/C:/a b/c"));
        assert_eq!(with_slashes(r"\\host\a"), None);
        for (written, expected) in [("/c:/a", "c:/a"), ("/a/c:/b", "/a/c:/b"), ("/a", "/a")] {
            assert_eq!(without_slash(written), expected);
        }
    }
}
