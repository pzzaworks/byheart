//! Whether a condition of a requirement holds: `python_version < "3.11" and
//! extra == "socks"`.

/// `extra` is the one that is asked about. A condition that cannot be read
/// holds, since what it is for may then be needed.
pub fn holds(text: &str, python: (u32, u32), extra: &str) -> bool {
    let words = words(text);
    let mut at = 0;
    words.is_empty() || any(&words, &mut at, python, extra)
}

/// Quoted words keep their first quote.
fn words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = text.trim_start();
    while let Some(c) = rest.chars().next() {
        let end = match c {
            '"' | '\'' => {
                let end = rest[1..].find(c).map_or(rest.len(), |end| end + 1);
                out.push(format!("\"{}", &rest[1..end]));
                rest = rest.get(end + 1..).unwrap_or_default().trim_start();
                continue;
            }
            '(' | ')' => 1,
            _ if "<>=!~".contains(c) => rest.find(|c| !"<>=!~".contains(c)).unwrap_or(rest.len()),
            _ => rest.find(|c: char| c.is_whitespace() || "()<>=!~\"'".contains(c)).unwrap_or(rest.len()).max(c.len_utf8()),
        };
        out.push(rest[..end].to_owned());
        rest = rest[end..].trim_start();
    }
    out
}

fn any(words: &[String], at: &mut usize, python: (u32, u32), extra: &str) -> bool {
    let mut out = all(words, at, python, extra);
    while words.get(*at).is_some_and(|word| word == "or") {
        *at += 1;
        out |= all(words, at, python, extra);
    }
    out
}

fn all(words: &[String], at: &mut usize, python: (u32, u32), extra: &str) -> bool {
    let mut out = one(words, at, python, extra);
    while words.get(*at).is_some_and(|word| word == "and") {
        *at += 1;
        out &= one(words, at, python, extra);
    }
    out
}

fn one(words: &[String], at: &mut usize, python: (u32, u32), extra: &str) -> bool {
    if words.get(*at).is_some_and(|word| word == "(") {
        *at += 1;
        let out = any(words, at, python, extra);
        *at += 1;
        return out;
    }
    let mut next = || {
        let word = words.get(*at).cloned().unwrap_or_default();
        *at += 1;
        word
    };
    let (left, mut sign, mut right) = (next(), next(), next());
    if sign == "not" {
        sign = "not in".into();
        right = next();
    }
    let value = |word: &str| match word {
        "extra" => extra.to_owned(),
        "python_version" | "python_full_version" => format!("{}.{}", python.0, python.1),
        "sys_platform" => (if cfg!(windows) { "win32" } else if cfg!(target_os = "macos") { "darwin" } else { "linux" }).into(),
        "platform_system" => (if cfg!(windows) { "Windows" } else if cfg!(target_os = "macos") { "Darwin" } else { "Linux" }).into(),
        "os_name" => (if cfg!(windows) { "nt" } else { "posix" }).into(),
        "platform_python_implementation" => "CPython".into(),
        "implementation_name" => "cpython".into(),
        word => word.strip_prefix('"').unwrap_or_default().to_owned(),
    };
    let known = |word: &str| word.starts_with('"') || !value(word).is_empty() || word == "extra";
    if !known(&left) || !known(&right) {
        return true;
    }
    let numbered = left.starts_with("python") || right.starts_with("python");
    let (left, right) = (value(&left), value(&right));
    match sign.as_str() {
        "in" => return right.contains(&left),
        "not in" => return !right.contains(&left),
        _ => {}
    }
    let parts = |text: &str| text.trim_end_matches(".*").split('.').take(2).map(|part| part.parse::<u32>().unwrap_or_default()).collect::<Vec<_>>();
    let order = if numbered { parts(&left).cmp(&parts(&right)) } else { super::site::plainly(&left).cmp(&super::site::plainly(&right)) };
    match sign.as_str() {
        "==" | "===" => order.is_eq(),
        "!=" => order.is_ne(),
        "<" => order.is_lt(),
        ">" => order.is_gt(),
        "<=" => order.is_le(),
        ">=" | "~=" => order.is_ge(),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::holds;

    #[test]
    fn conditions_hold_as_an_installer_reads_them() {
        let on = |text: &str, extra: &str| holds(text, (3, 14), extra);
        assert!(on("", "") && on("extra == 'http2'", "http2") && !on("extra == 'http2'", ""));
        assert!(on("(platform_python_implementation == 'CPython') and extra == 'brotli'", "brotli"));
        assert!(!on("(platform_python_implementation != 'CPython') and extra == 'brotli'", "brotli"));
        assert!(!on("python_version < '3.9'", "") && on("python_version >= '3.10' or extra == 'x'", ""));
        assert!(on("something_else == 'x'", "") && on("python_version not in '3.1 3.2'", ""));
    }
}
