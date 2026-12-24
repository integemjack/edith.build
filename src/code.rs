//! 代码块上色：一行一行认，跨行的（块注释、多行字符串）记在 Hl 里带到下一行，流式时从中间接着认。
//! 不是语法分析：认注释、字符串、数字、关键字、大写开头的类型、后面跟括号的调用，够看清结构。

use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tok {
    Keyword,
    Str,
    Comment,
    Number,
    Call,
    Type,
    /// 键名、属性、变量
    Name,
    Add,
    Del,
}

/// 哪一类写法
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Lang {
    /// 不认识的、没写的：不上色
    #[default]
    None,
    C,
    Rust,
    Script,
    Python,
    Shell,
    Ruby,
    Data,
    Json,
    Sql,
    Lua,
    Markup,
    Css,
    Diff,
}

/// 到这一行为止还在什么里面
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Inside {
    #[default]
    Nothing,
    /// 块注释，套了几层（只有 Rust 能套）
    Comment(u8),
    /// 多行字符串：三个双引号、三个单引号、反引号
    Str(Quote),
    /// 标签里
    Tag,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Quote {
    Double3,
    Single3,
    Tick,
}

impl Quote {
    fn end(self) -> &'static str {
        match self {
            Quote::Double3 => "\"\"\"",
            Quote::Single3 => "'''",
            Quote::Tick => "`",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Hl {
    lang: Lang,
    inside: Inside,
}

impl Hl {
    pub fn new(name: &str) -> Hl {
        let lang = match name.to_lowercase().trim_matches(['{', '}', '.']) {
            "rust" | "rs" => Lang::Rust,
            "js" | "javascript" | "jsx" | "ts" | "typescript" | "tsx" | "mjs" | "go" | "golang" => Lang::Script,
            "c" | "h" | "cpp" | "c++" | "cc" | "hpp" | "cs" | "csharp" | "java" | "kotlin" | "kt" | "swift" | "scala" | "dart" | "php" | "objc" | "objective-c" | "zig" | "qml" | "glsl" | "wgsl" | "hlsl" | "metal" | "proto" | "protobuf" | "groovy" | "gradle" => Lang::C,
            "python" | "py" | "python3" => Lang::Python,
            "sh" | "bash" | "zsh" | "shell" | "console" | "fish" | "powershell" | "ps1" | "dockerfile" | "docker" | "makefile" | "make" | "cmake" => Lang::Shell,
            "ruby" | "rb" | "perl" | "r" | "elixir" | "ex" | "julia" | "nim" => Lang::Ruby,
            "yaml" | "yml" | "toml" | "ini" | "conf" | "properties" | "env" | "dotenv" => Lang::Data,
            "json" | "jsonc" | "json5" | "jsonl" => Lang::Json,
            "sql" | "mysql" | "postgresql" | "sqlite" => Lang::Sql,
            "lua" | "haskell" | "hs" => Lang::Lua,
            "html" | "xml" | "svg" | "vue" | "svelte" | "plist" | "xaml" => Lang::Markup,
            "css" | "scss" | "less" | "sass" => Lang::Css,
            "diff" | "patch" => Lang::Diff,
            _ => Lang::None,
        };
        Hl { lang, inside: Inside::Nothing }
    }
}

const C: &str = " abstract as async await auto bool break byte case catch char class const constexpr continue data default defer deinit delegate do double dynamic else enum explicit export extends extension extern false final finally float fn for foreach friend from fun func function get goto guard if implements import in init inline int interface internal is lateinit let long mutating namespace native new nil noexcept null nullptr object open operator optional out override package private protected property protocol public readonly ref required return sealed self set short signed sizeof some static string struct super suspend switch template this throw throws trait true try typealias typedef typename uint union unowned unsigned using val var virtual void volatile weak when where while with yield signal emit pragma ";
const RUST: &str = " as async await box break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type union unsafe use where while bool char f32 f64 i8 i16 i32 i64 i128 isize str u8 u16 u32 u64 u128 usize ";
const SCRIPT: &str = " abstract any as async await boolean break case catch chan class const continue debugger declare default defer delete do else enum export extends fallthrough false finally for from func function get go goto if implements import in infer instanceof int interface is keyof let map namespace never new nil null number of package private protected public range readonly return select set static string struct super switch this throw true try type typeof undefined unknown var void while with yield error bool byte rune int64 float64 uint ";
const PYTHON: &str = " False None True and as assert async await break case class continue def del elif else except finally for from global if import in is lambda match nonlocal not or pass raise return self try while with yield ";
const SHELL: &str = " if then else elif fi for while until do done case esac in function return exit export local readonly set unset source alias eval exec trap shift break continue declare cd echo sudo FROM RUN COPY ADD CMD ENTRYPOINT ENV WORKDIR EXPOSE ARG USER VOLUME param foreach ";
const RUBY: &str = " and begin break case class def defmodule defp do else elsif elseif end ensure false for function if in include library module my next nil not or package print redo require rescue retry return self sub super then true undef unless until use when while yield TRUE FALSE NULL ";
const SQL: &str = " add all alter and as asc begin between bigint boolean by case cascade check column commit constraint create cross date default delete desc distinct drop else end exists false foreign from full group having if in index inner insert int integer into is join key left like limit not null numeric offset on or order outer over partition primary references replace returning right rollback select serial set table text then timestamp true union unique update using values varchar view when where with ";
const LUA: &str = " and break case class data deriving do else elseif end false for function goto if import in infixl infixr instance let local module newtype nil not of or qualified repeat return then true type until where while ";

/// 比这还长的一行不上色
const LONG: usize = 5000;

/// 认一行，给出要上色的几段；认不出的不给（用平常的颜色）
pub fn line(t: &str, hl: &mut Hl) -> Vec<(Range<usize>, Tok)> {
    let mut out = Vec::new();
    match hl.lang {
        Lang::None => {}
        // 压成一行的（几万个词）：排版的时间按上了色的词数的平方涨，会卡住窗口
        _ if t.len() > LONG => {}
        Lang::Diff => {
            let tok = match t.as_bytes().first() {
                Some(b'+') => Tok::Add,
                Some(b'-') => Tok::Del,
                Some(b'@') => Tok::Call,
                _ if t.starts_with("diff ") || t.starts_with("index ") => Tok::Comment,
                _ => return out,
            };
            out.push((0..t.len(), tok));
        }
        Lang::Markup => markup(t, hl, &mut out),
        _ => code(t, hl, &mut out),
    }
    out
}

fn code(t: &str, hl: &mut Hl, out: &mut Vec<(Range<usize>, Tok)>) {
    let lang = hl.lang;
    let words = match lang {
        Lang::Rust => RUST,
        Lang::Script => SCRIPT,
        Lang::Python => PYTHON,
        Lang::Shell => SHELL,
        Lang::Ruby => RUBY,
        Lang::Sql => SQL,
        Lang::Lua => LUA,
        Lang::Json | Lang::Data => " true false null yes no on off ",
        Lang::Css => " important media import supports keyframes ",
        _ => C,
    };
    let hash = matches!(lang, Lang::Python | Lang::Shell | Lang::Ruby | Lang::Data);
    let dashes = matches!(lang, Lang::Sql | Lang::Lua);
    let slashes = matches!(lang, Lang::C | Lang::Rust | Lang::Script | Lang::Json);
    let blocks = slashes || matches!(lang, Lang::Sql | Lang::Css);
    let mut i = 0;
    // 键名：yaml / toml 的、css 的冒号前、json 的字符串
    if lang == Lang::Data && hl.inside == Inside::Nothing {
        let start = t.len() - t.trim_start_matches([' ', '-']).len();
        let end = t[start..].find([':', '=']).map(|n| start + n);
        if let Some(end) = end.filter(|end| *end > start && !t[start..*end].contains(['#', '"', '\'', ' ']) || t[start..*end].ends_with(' ') && !t[start..*end].trim().contains(['#', '"', '\'', ' '])) {
            out.push((start..end, Tok::Name));
            i = end;
        } else if t.trim_start().starts_with('[') && t.trim_end().ends_with(']') {
            out.push((0..t.len(), Tok::Type));
            return;
        }
    }
    while i < t.len() {
        let rest = &t[i..];
        match hl.inside {
            Inside::Comment(depth) => {
                let (close, open) = (rest.find("*/"), rest.find("/*").filter(|_| lang == Lang::Rust));
                let n = match (close, open) {
                    (Some(c), Some(o)) if o < c => {
                        hl.inside = Inside::Comment(depth.saturating_add(1));
                        o + 2
                    }
                    (Some(c), _) => {
                        hl.inside = if depth > 1 { Inside::Comment(depth - 1) } else { Inside::Nothing };
                        c + 2
                    }
                    (None, Some(o)) => {
                        hl.inside = Inside::Comment(depth.saturating_add(1));
                        o + 2
                    }
                    (None, None) => rest.len(),
                };
                out.push((i..i + n, Tok::Comment));
                i += n;
                continue;
            }
            Inside::Str(quote) => {
                let n = close_of(rest, quote.end()).inspect(|_| hl.inside = Inside::Nothing).unwrap_or(rest.len());
                out.push((i..i + n, Tok::Str));
                i += n;
                continue;
            }
            _ => {}
        }
        let c = rest.chars().next().unwrap();
        let before = t[..i].chars().next_back();
        // 注释
        let comment = (hash && c == '#' && before.is_none_or(char::is_whitespace)) || (dashes && rest.starts_with("--")) || (slashes && rest.starts_with("//"));
        if comment {
            out.push((i..t.len(), Tok::Comment));
            return;
        }
        if blocks && rest.starts_with("/*") {
            hl.inside = Inside::Comment(1);
            out.push((i..i + 2, Tok::Comment));
            i += 2;
            continue;
        }
        // 字符串
        if matches!(c, '"' | '\'' | '`') {
            let multi = match c {
                '"' if rest.starts_with("\"\"\"") && !matches!(lang, Lang::Shell | Lang::Json) => Some(Quote::Double3),
                '\'' if rest.starts_with("'''") && matches!(lang, Lang::Python | Lang::Data) => Some(Quote::Single3),
                '`' if lang == Lang::Script => Some(Quote::Tick),
                _ => None,
            };
            if let Some(quote) = multi {
                let n = quote.end().len();
                hl.inside = Inside::Str(quote);
                out.push((i..i + n, Tok::Str));
                i += n;
                continue;
            }
            // Rust 的 'a 是生命周期，不是没写完的字符
            if lang == Lang::Rust && c == '\'' && !rest[1..].starts_with('\\') && rest[1..].chars().nth(1) != Some('\'') {
                let n = 1 + rest[1..].find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(rest.len() - 1);
                out.push((i..i + n, Tok::Type));
                i += n;
                continue;
            }
            // 单词里的撇号（SQL 之外的 don't）不算
            if c == '\'' && before.is_some_and(char::is_alphanumeric) {
                i += 1;
                continue;
            }
            let n = 1 + close_of(&rest[1..], &rest[..1]).unwrap_or(rest.len() - 1);
            let key = matches!(lang, Lang::Json | Lang::Data) && t[i + n..].trim_start().starts_with(':');
            out.push((i..i + n, if key { Tok::Name } else { Tok::Str }));
            i += n;
            continue;
        }
        if c.is_ascii_digit() && !before.is_some_and(|b| b.is_alphanumeric() || b == '_') {
            let n = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.')).unwrap_or(rest.len());
            let n = rest[..n].trim_end_matches('.').len();
            // 1..10 的两个点不算数字
            let n = rest[..n].find("..").unwrap_or(n);
            out.push((i..i + n, Tok::Number));
            i += n;
            continue;
        }
        if c == '$' && matches!(lang, Lang::Shell | Lang::C | Lang::Ruby) {
            let braced = rest.starts_with("${");
            let n = if braced { rest.find('}').map_or(rest.len(), |n| n + 1) } else { 1 + rest[1..].find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(rest.len() - 1) };
            out.push((i..i + n, Tok::Name));
            i += n.max(1);
            continue;
        }
        if c.is_alphabetic() || c == '_' || (c == '@' && !matches!(lang, Lang::Shell | Lang::Sql)) {
            let first = c.len_utf8();
            let hyphen = matches!(lang, Lang::Css | Lang::Shell);
            let n = first + rest[first..].find(|c: char| !(c.is_alphanumeric() || c == '_' || (hyphen && c == '-'))).unwrap_or(rest.len() - first);
            let word = &rest[..n];
            let after = &rest[n..];
            let known = |w: &str| words.contains(&format!(" {w} "));
            let tok = if known(word) || (lang == Lang::Sql && known(&word.to_lowercase())) {
                Some(Tok::Keyword)
            } else if c == '@' {
                Some(Tok::Name)
            } else if lang == Lang::Css {
                after.trim_start().starts_with(':').then_some(Tok::Name)
            } else if after.starts_with('(') || (lang == Lang::Rust && after.starts_with('!') && !after.starts_with("!=")) {
                Some(Tok::Call)
            } else if c.is_uppercase() && !matches!(lang, Lang::Shell | Lang::Json | Lang::Data | Lang::Sql) {
                Some(Tok::Type)
            } else if lang == Lang::Shell && word.len() > 1 && after.starts_with('=') {
                Some(Tok::Name)
            } else {
                None
            };
            if let Some(tok) = tok {
                out.push((i..i + n, tok));
            }
            i += n;
            continue;
        }
        i += c.len_utf8();
    }
    // 普通字符串不跨行，到这里还开着的只有多行的
}

/// 找到结束的那几个字符，回到它后面有多远；反斜杠后面的不算
fn close_of(t: &str, end: &str) -> Option<usize> {
    let mut i = 0;
    while i < t.len() {
        if t[i..].starts_with(end) {
            return Some(i + end.len());
        }
        let c = t[i..].chars().next().unwrap();
        i += c.len_utf8();
        if c == '\\' {
            i += t[i..].chars().next().map_or(0, char::len_utf8);
        }
    }
    None
}

fn markup(t: &str, hl: &mut Hl, out: &mut Vec<(Range<usize>, Tok)>) {
    let mut i = 0;
    while i < t.len() {
        let rest = &t[i..];
        let n = match hl.inside {
            Inside::Comment(_) => {
                let n = rest.find("-->").map(|n| n + 3).inspect(|_| hl.inside = Inside::Nothing).unwrap_or(rest.len());
                out.push((i..i + n, Tok::Comment));
                n
            }
            Inside::Tag => match rest.chars().next().unwrap() {
                '>' => {
                    hl.inside = Inside::Nothing;
                    1
                }
                q @ ('"' | '\'') => {
                    let n = 1 + rest[1..].find(q).map_or(rest.len() - 1, |n| n + 1);
                    out.push((i..i + n, Tok::Str));
                    n
                }
                c if c.is_alphabetic() || matches!(c, '@' | ':' | '_') => {
                    let n = rest.find(|c: char| !(c.is_alphanumeric() || "-_:@.".contains(c))).unwrap_or(rest.len());
                    out.push((i..i + n, Tok::Name));
                    n
                }
                c => c.len_utf8(),
            },
            _ if rest.starts_with("<!--") => {
                hl.inside = Inside::Comment(1);
                out.push((i..i + 4, Tok::Comment));
                4
            }
            _ if rest.starts_with('<') => {
                let name = 1 + rest[1..].find(|c: char| !(c.is_alphanumeric() || "/!?-:".contains(c))).unwrap_or(rest.len() - 1);
                if name > 1 {
                    hl.inside = Inside::Tag;
                    out.push((i + 1..i + name, Tok::Keyword));
                }
                name
            }
            _ => rest.find('<').unwrap_or(rest.len()),
        };
        i += n;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marks(lang: &str, text: &str) -> Vec<(String, Tok)> {
        let mut hl = Hl::new(lang);
        text.lines().flat_map(|l| line(l, &mut hl).into_iter().map(|(r, tok)| (l[r].to_string(), tok)).collect::<Vec<_>>()).collect()
    }

    fn has(got: &[(String, Tok)], text: &str, tok: Tok) {
        assert!(got.iter().any(|(t, k)| t == text && *k == tok), "没有 {text:?} {tok:?}：{got:?}");
    }

    #[test]
    fn colors_common_languages() {
        let rust = marks("rust", "fn a<'x>(v: &'x str) -> u8 { println!(\"a\\\"b\"); 'c' } // 完\n/* 一 /* 二 */\n三 */ let n = 0..10;");
        for (t, k) in [("fn", Tok::Keyword), ("'x", Tok::Type), ("println", Tok::Call), ("\"a\\\"b\"", Tok::Str), ("'c'", Tok::Str), ("// 完", Tok::Comment), ("三 */", Tok::Comment), ("let", Tok::Keyword), ("0", Tok::Number), ("10", Tok::Number)] {
            has(&rust, t, k);
        }
        let py = marks("py", "def f(x):  # 说明\n    \"\"\"第一行\n    return 不是\n    \"\"\"\n    return x.y(1.5)");
        for (t, k) in [("def", Tok::Keyword), ("f", Tok::Call), ("# 说明", Tok::Comment), ("    return 不是", Tok::Str), ("return", Tok::Keyword), ("1.5", Tok::Number)] {
            has(&py, t, k);
        }
        let json = marks("json", "{ \"键\": \"值\", \"n\": -3, \"b\": true }");
        for (t, k) in [("\"键\"", Tok::Name), ("\"值\"", Tok::Str), ("3", Tok::Number), ("true", Tok::Keyword)] {
            has(&json, t, k);
        }
        has(&marks("yaml", "- name: 甲 # 注\n  key = 1"), "name", Tok::Name);
        has(&marks("sh", "A=1; echo \"${A}\" $B # 完"), "$B", Tok::Name);
        has(&marks("sql", "SELECT * FROM t -- 查"), "FROM", Tok::Keyword);
        has(&marks("html", "<a href=\"x\">字</a><!-- 一\n二 -->"), "二 -->", Tok::Comment);
        has(&marks("html", "<a\n  href=\"x\">"), "href", Tok::Name);
        has(&marks("diff", "-旧\n+新"), "+新", Tok::Add);
        has(&marks("ts", "const s = `一\n二 ${x}`; const y = 1"), "1", Tok::Number);
        assert!(marks("", "let x = 1").is_empty());
    }

    /// 什么乱七八糟的都不能崩，段要在字的边界上、按先后不重叠
    #[test]
    fn a_huge_line_stays_plain() {
        let one = "{\"a\": 1}, ";
        assert!(!line(&one.repeat(10), &mut Hl::new("json")).is_empty());
        assert!(line(&one.repeat(1000), &mut Hl::new("json")).is_empty());
    }

    #[test]
    fn never_breaks_on_odd_input() {
        let odd = ["'", "\"", "\\", "'\\", "/*", "*/", "`", "$", "${", "${é", "<", "<é", "<!--", "é'x", "'é", "'é'", "@", "1.", "1..", "#", "---", "=", ":", "[]", " = ", "\"\"\"", "'''é", "中文“引号”(", "a::b!=c", "😀'😀\"😀"];
        for lang in ["rust", "ts", "c", "py", "sh", "rb", "yaml", "json", "sql", "lua", "html", "css", "diff", "没有"] {
            for a in odd {
                for b in odd {
                    let mut hl = Hl::new(lang);
                    for l in [format!("{a}{b}"), format!("{b} {a}"), String::new()] {
                        let mut at = 0;
                        for (r, _) in line(&l, &mut hl) {
                            assert!(r.start >= at && r.end >= r.start && l.get(r.clone()).is_some(), "{lang} {l:?} {r:?}");
                            at = r.end;
                        }
                    }
                }
            }
        }
    }
}
