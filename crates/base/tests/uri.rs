//! `taso_lsp_base::uri` の結合試験。

use std::path::{Path, PathBuf};

use lsp_types::Uri;
use taso_lsp_base::uri::{from_path, is_file, to_path};

fn parsed(uri: &str) -> Uri {
    uri.parse().unwrap()
}

/// 絶対パスの根と、URI でそれに当たる部分。
fn root() -> (&'static Path, &'static str) {
    if cfg!(windows) {
        (Path::new("C:/"), "/C%3A")
    } else {
        (Path::new("/"), "")
    }
}

#[test]
fn paths_round_trip() {
    let (root, drive) = root();
    let path = root.join("a b/日本/c#(1)%.graphql");
    let uri = from_path(&path).unwrap();
    assert_eq!(
        uri.as_str(),
        format!("file://{drive}/a%20b/%E6%97%A5%E6%9C%AC/c%23%281%29%25.graphql")
    );
    assert_eq!(to_path(&uri).unwrap(), path);
}

#[test]
fn only_unreserved_characters_and_slashes_are_written_as_they_are() {
    let (root, drive) = root();
    let path = root.join("azAZ09-._~/x !$&'()*+,;=:@[]^`{}#%?");
    let uri = from_path(&path).unwrap();
    assert_eq!(
        uri.as_str(),
        format!(
            "file://{drive}/azAZ09-._~/x%20%21%24%26%27%28%29%2A%2B%2C%3B%3D%3A%40%5B%5D%5E%60%7B%7D%23%25%3F"
        )
    );
    assert_eq!(to_path(&uri).unwrap(), path);
}

#[test]
fn paths_of_windows_drives_become_uris() {
    // `C:\a` は Windows でだけ絶対パス。
    let uri = from_path(Path::new(r"C:\a"));
    if cfg!(windows) {
        let uri = uri.unwrap();
        assert_eq!(uri.as_str(), "file:///C%3A/a");
        assert_eq!(to_path(&uri).unwrap(), PathBuf::from(r"C:\a"));
    } else {
        assert!(uri.is_none(), "{uri:?}");
    }
}

#[test]
fn relative_paths_have_no_uris() {
    for path in ["a.graphql", "./a", "../a", "a/b", ""] {
        assert!(from_path(Path::new(path)).is_none(), "{path:?}");
    }
}

#[test]
fn local_file_uris_have_paths() {
    let (root, drive) = root();
    let uri = parsed(&format!("file://{drive}/a/b.php"));
    assert_eq!(to_path(&uri), Some(root.join("a/b.php")));
}

#[test]
fn lowercase_escapes_are_read() {
    let (root, drive) = root();
    let drive = drive.to_lowercase().replace("/c", "/C");
    let uri = parsed(&format!("file://{drive}/%e6%97%a5/a%2fb%20c"));
    assert_eq!(to_path(&uri), Some(root.join("日/a/b c")));
}

#[test]
fn only_local_files_have_paths() {
    for uri in [
        "untitled:Untitled-1",
        "untitled:/p/a.php",
        "git:/p/a.php?ref=~#1",
        "https://example.com/a",
        "https:///a",
        "file://host/a",
        "file://host/a.graphql",
        "file:a",
        "FILE:a.php",
        "file:/a",
    ] {
        assert!(to_path(&parsed(uri)).is_none(), "{uri}");
    }
}

#[test]
fn escapes_that_are_not_utf8_have_no_paths() {
    for uri in ["file:///%FF", "file:///a/%E6%97", "file:///%C0%AF"] {
        assert!(to_path(&parsed(uri)).is_none(), "{uri}");
    }
}

#[test]
fn uris_of_the_file_scheme_are_files() {
    for uri in [
        "file:///a",
        "FILE:///a",
        "File:a.php",
        "file://host/a",
        "file:/a",
    ] {
        assert!(is_file(&parsed(uri)), "{uri}");
    }
}

#[test]
fn uris_of_other_schemes_are_not_files() {
    for uri in [
        "untitled:Untitled-1",
        "untitled:file",
        "https://example.com/file:///a",
        "git:/p/a.php",
        "files:///a",
        "fil:///a",
    ] {
        assert!(!is_file(&parsed(uri)), "{uri}");
    }
}
