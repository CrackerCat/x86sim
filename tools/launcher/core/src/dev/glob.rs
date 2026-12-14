//! Shell-style globs on names and relative paths, shared by the build tools (Tuist's file lists, xtool's ROOT_RESOURCES,
//! JavaScript workspace membership)

/// fnmatch's pattern: * ? [seq] [!seq] (as a regex; None when it makes none)
pub fn fnmatch(pat: &str) -> Option<regex_lite::Regex> {
    let (mut re, mut rest) = (String::from("^"), pat);
    while let Some(c) = rest.chars().next() {
        rest = &rest[c.len_utf8()..];
        match c {
            '*' => re += ".*",
            '?' => re += ".",
            // a class runs to the first "]" after its first member ([!...]: not those)
            '[' => match rest.get(1 + rest.starts_with('!') as usize..).and_then(|r| r.find(']')).map(|e| e + 1 + rest.starts_with('!') as usize) {
                Some(e) => {
                    let (neg, set) = rest[..e].strip_prefix('!').map_or((false, &rest[..e]), |s| (true, s));
                    let set = set.replace('\\', "\\\\").replace('[', "\\[").replace('^', "\\^");
                    re += &format!("[{}{set}]", if neg { "^" } else { "" });
                    rest = &rest[e + 1..];
                }
                None => re += "\\[",
            },
            c => re += &regex_lite::escape(&c.to_string()),
        }
    }
    regex_lite::Regex::new(&(re + "$")).ok()
}

/// Whether GLOB (parts split on "/": `**` any number of parts, the others fnmatch patterns) matches REL, a relative
/// path's parts
pub fn path_matches(glob: &str, rel: &[&str]) -> bool {
    fn parts(g: &[&str], p: &[&str]) -> bool {
        match g.split_first() {
            None => p.is_empty(),
            Some((&"**", rest)) => (0..=p.len()).any(|i| parts(rest, &p[i..])),
            Some((pat, rest)) => p.split_first().is_some_and(|(name, p)| fnmatch(pat).is_some_and(|r| r.is_match(name)) && parts(rest, p)),
        }
    }
    let g: Vec<&str> = glob.split('/').filter(|s| !s.is_empty() && *s != ".").collect();
    parts(&g, rel)
}

#[cfg(test)]
mod tests {
    #[test]
    fn paths() {
        let m = |g: &str, rel: &str| super::path_matches(g, &rel.split('/').collect::<Vec<_>>());
        assert!(m("packages/*", "packages/app") && !m("packages/*", "packages/app/x") && !m("packages/*", "example"));
        assert!(m("apps/**", "apps") && m("apps/**", "apps/a/b") && m("./libs/*-ui", "libs/web-ui") && !m("libs/*-ui", "libs/web"));
        assert!(m("**/test/**", "packages/test") && m("p?ck/[ab]*", "pack/app") && !m("p?ck/[!ab]*", "pack/app"));
    }
}
