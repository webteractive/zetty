//! Paths as the workspace keeps them.

/// `path` with `.` and empty parts dropped and each `..` taking the part
/// before it, without touching the disk (symlinks stay as written): the
/// app's `standardizingPath`, for the comparisons it is used for. A
/// relative path stays relative; `..` above the root is the root.
pub fn normalize(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|p| *p != "..") {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            p => parts.push(p),
        }
    }
    let joined = parts.join("/");
    match (absolute, joined.is_empty()) {
        (true, _) => format!("/{joined}"),
        (false, true) => ".".to_owned(),
        (false, false) => joined,
    }
}

#[cfg(test)]
mod tests {
    use super::normalize;

    #[test]
    fn dots_and_slashes_go() {
        for (from, to) in [
            ("/Users/g/.", "/Users/g"),
            ("/Users/g/work/..", "/Users/g"),
            ("/Users//g/./a/../b/", "/Users/g/b"),
            ("/..", "/"),
            ("/", "/"),
            ("a/../..", ".."),
            ("./", "."),
        ] {
            assert_eq!(normalize(from), to, "{from}");
        }
    }
}
