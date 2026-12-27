//! Reads and edits `.env` in the format python-dotenv writes.

/// `(key, value)` pairs in file order; a later line wins over an earlier one.
pub fn parse(text: &str) -> Vec<(String, String)> {
    text.lines().filter_map(parse_line).collect()
}

fn parse_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.starts_with('#') {
        return None;
    }
    let line = line.strip_prefix("export ").unwrap_or(line);
    let (key, value) = line.split_once('=')?;
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    Some((key.to_string(), parse_value(value.trim())))
}

fn parse_value(v: &str) -> String {
    for quote in ['\'', '"'] {
        if let Some(rest) = v.strip_prefix(quote) {
            if let Some(s) = unquote(rest, quote) {
                return s;
            }
        }
    }
    // Unquoted: a comment starts at whitespace followed by '#'.
    let mut end = v.len();
    let mut prev_space = false;
    for (i, c) in v.char_indices() {
        if c == '#' && prev_space {
            end = i;
            break;
        }
        prev_space = c.is_whitespace();
    }
    v[..end].trim_end().to_string()
}

fn unquote(rest: &str, quote: char) -> Option<String> {
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        if c == quote {
            return Some(out);
        }
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next()? {
            e if e == quote || e == '\\' => out.push(e),
            'n' if quote == '"' => out.push('\n'),
            't' if quote == '"' => out.push('\t'),
            'r' if quote == '"' => out.push('\r'),
            e => {
                out.push('\\');
                out.push(e);
            }
        }
    }
    None
}

/// Sets one key and leaves every other line, comments included, untouched.
pub fn set(text: &str, key: &str, value: &str) -> String {
    // A value is one line; a pasted key often carries a trailing newline.
    let value: String = value.chars().filter(|c| !matches!(c, '\n' | '\r')).collect();
    let line = format!("{key}='{}'", value.replace('\\', "\\\\").replace('\'', "\\'"));
    let mut out = String::with_capacity(text.len() + line.len() + 1);
    let mut done = false;
    for l in text.lines() {
        if parse_line(l).is_some_and(|(k, _)| k == key) {
            if !done {
                out.push_str(&line);
                out.push('\n');
                done = true;
            }
        } else {
            out.push_str(l);
            out.push('\n');
        }
    }
    if !done {
        out.push_str(&line);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(text: &str, key: &str) -> Option<String> {
        parse(text).into_iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    #[test]
    fn reads_what_python_dotenv_reads() {
        let s =
            "# c\nA=1\nexport B='two words'\nC=\"x\\ny\"\nD=v # note\nE=a#b\nF=\nbroken\n G = g \n";
        assert_eq!(get(s, "A").unwrap(), "1");
        assert_eq!(get(s, "B").unwrap(), "two words");
        assert_eq!(get(s, "C").unwrap(), "x\ny");
        assert_eq!(get(s, "D").unwrap(), "v");
        assert_eq!(get(s, "E").unwrap(), "a#b");
        assert_eq!(get(s, "F").unwrap(), "");
        assert_eq!(get(s, "G").unwrap(), "g");
        assert_eq!(get(s, "broken"), None);
    }

    #[test]
    fn set_keeps_other_lines_and_round_trips() {
        let s = "# my keys\nA=1\nB=2\nA=3\n";
        let out = set(s, "A", "it's \\ ok\n");
        assert_eq!(out, "# my keys\nA='it\\'s \\\\ ok'\nB=2\n");
        assert_eq!(get(&out, "A").unwrap(), "it's \\ ok");
        assert_eq!(set("", "K", "v"), "K='v'\n");
    }
}
