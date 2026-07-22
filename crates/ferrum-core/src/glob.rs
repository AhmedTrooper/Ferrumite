use regex::Regex;

/// P-07: Real glob matcher using regex under the hood.
/// Supports two wildcard tokens:
/// - `*`  — matches any sequence of characters that does **not** contain `/`
/// - `**` — matches any sequence of characters including `/`
/// The match must cover the entire `text`. Case-sensitive.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let mut re = String::new();
    re.push('^');
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '*' {
            if chars.peek() == Some(&'*') {
                chars.next(); // Consume second '*'
                re.push_str(".*");
            } else {
                re.push_str("[^/]*");
            }
        } else {
            re.push_str(&regex::escape(&c.to_string()));
        }
    }
    re.push('$');
    
    thread_local! {
        static CACHE: std::cell::RefCell<std::collections::HashMap<String, Regex>> = std::cell::RefCell::new(std::collections::HashMap::new());
    }
    
    CACHE.with(|cache| {
        let mut map = cache.borrow_mut();
        let regex = map.entry(pattern.to_string()).or_insert_with(|| {
            Regex::new(&re).unwrap()
        });
        regex.is_match(text)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_glob_match() {
        assert!(glob_match("https://*.github.com", "https://api.github.com"));
        assert!(!glob_match("https://*.github.com", "https://api/v1.github.com"));
        assert!(glob_match("$APP_DATA/*", "$APP_DATA/config.json"));
        assert!(!glob_match("$APP_DATA/*", "$APP_DATA/subdir/config.json"));
        assert!(glob_match("$APP_DATA/**", "$APP_DATA/subdir/config.json"));
        assert!(glob_match("**/*.txt", "a/b/c.txt"));
        assert!(!glob_match("*.txt", "a/b/c.txt"));
        assert!(glob_match("http://*", "http://localhost:8080"));
        assert!(glob_match("http://**", "http://localhost:8080/foo/bar"));
    }
}
