// SPDX-License-Identifier: GPL-2.0-or-later
//! Just enough JSON: read one flat object of strings, write strings safely.
pub fn quote(o: &mut String, s: &str) {
    o.push('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => {
                o.push('\\');
                o.push(c)
            }
            c if (c as u32) < 32
                || c == '\u{7f}'
                || c == '<'
                || c == '\u{2028}'
                || c == '\u{2029}' =>
            {
                o.push_str("\\u");
                for i in [12, 8, 4, 0] {
                    o.push(char::from_digit(c as u32 >> i & 15, 16).unwrap_or('0'))
                }
            }
            c => o.push(c),
        }
    }
    o.push('"')
}
/// Builder for one object or array level.
pub struct Obj(pub String, char);
impl Obj {
    pub fn new() -> Obj {
        Obj("{".into(), '}')
    }
    pub fn arr() -> Obj {
        Obj("[".into(), ']')
    }
    fn sep(&mut self) {
        if self.0.len() > 1 {
            self.0.push(',')
        }
    }
    pub fn s(&mut self, k: &str, v: &str) -> &mut Obj {
        self.sep();
        quote(&mut self.0, k);
        self.0.push(':');
        quote(&mut self.0, v);
        self
    }
    pub fn n(&mut self, k: &str, v: u64) -> &mut Obj {
        self.raw(k, &v.to_string())
    }
    pub fn b(&mut self, k: &str, v: bool) -> &mut Obj {
        self.raw(k, if v { "true" } else { "false" })
    }
    pub fn raw(&mut self, k: &str, v: &str) -> &mut Obj {
        self.sep();
        quote(&mut self.0, k);
        self.0.push(':');
        self.0.push_str(v);
        self
    }
    pub fn item(&mut self, v: &str) -> &mut Obj {
        self.sep();
        self.0.push_str(v);
        self
    }
    pub fn str(&mut self, v: &str) -> &mut Obj {
        self.sep();
        quote(&mut self.0, v);
        self
    }
    pub fn end(mut self) -> String {
        self.0.push(self.1);
        self.0
    }
}
/// Parse {"k":"v",...}. Only strings, no nesting, no NUL, at most 512 pairs.
pub fn flat(s: &str) -> Option<Vec<(String, String)>> {
    let mut it = s.chars().peekable();
    let mut out = Vec::new();
    type It<'a> = std::iter::Peekable<std::str::Chars<'a>>;
    fn ws(it: &mut It) {
        while it
            .peek()
            .is_some_and(|c| matches!(c, ' ' | '\n' | '\r' | '\t'))
        {
            it.next();
        }
    }
    fn hex4(it: &mut It) -> Option<u32> {
        let mut x = 0;
        for _ in 0..4 {
            x = x * 16 + it.next()?.to_digit(16)?
        }
        Some(x)
    }
    fn string(it: &mut It) -> Option<String> {
        if it.next()? != '"' {
            return None;
        }
        let mut o = String::new();
        loop {
            match it.next()? {
                '"' => return Some(o),
                '\\' => o.push(match it.next()? {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    c @ ('"' | '\\' | '/') => c,
                    'u' => {
                        let mut x = hex4(it)?;
                        if (0xd800..0xdc00).contains(&x) {
                            if it.next()? != '\\' || it.next()? != 'u' {
                                return None;
                            }
                            let y = hex4(it)?;
                            if !(0xdc00..0xe000).contains(&y) {
                                return None;
                            }
                            x = 0x10000 + ((x - 0xd800) << 10) + (y - 0xdc00)
                        }
                        char::from_u32(x).filter(|c| *c != '\0')?
                    }
                    _ => return None,
                }),
                c if (c as u32) < 32 => return None,
                c => o.push(c),
            }
        }
    }
    ws(&mut it);
    if it.next()? != '{' {
        return None;
    }
    ws(&mut it);
    if it.peek() == Some(&'}') {
        it.next();
    } else {
        loop {
            ws(&mut it);
            let k = string(&mut it)?;
            ws(&mut it);
            if it.next()? != ':' {
                return None;
            }
            ws(&mut it);
            out.push((k, string(&mut it)?));
            if out.len() > 512 {
                return None;
            }
            ws(&mut it);
            match it.next()? {
                ',' => {}
                '}' => break,
                _ => return None,
            }
        }
    }
    ws(&mut it);
    it.next().is_none().then_some(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn good_and_bad() {
        assert_eq!(
            flat(r#" {"a":"b\u00e9\ud83d\ude00\n","c":""} "#).unwrap(),
            vec![("a".into(), "bé😀\n".into()), ("c".into(), "".into())]
        );
        for b in [
            "",
            "{",
            "{}x",
            r#"{"a":1}"#,
            r#"{"a":"b",}"#,
            r#"{"a":"\u0000"}"#,
            r#"{"a":"\ud800"}"#,
            r#"{"a":"\x"}"#,
            "{\"a\":\"\n\"}",
            r#"{"a":{"b":"c"}}"#,
            r#"["a"]"#,
        ] {
            assert!(flat(b).is_none(), "{b}")
        }
        let mut o = Obj::new();
        o.s("k\"", "</script>\u{1}\\");
        assert_eq!(
            flat(&o.end()).unwrap(),
            vec![("k\"".into(), "</script>\u{1}\\".into())]
        );
    }
}
