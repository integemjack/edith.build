//! 系统的字体库。排版库碰到主字体里没有的字，先按它写死的名单找（Linux 上中文只认 Noto Sans CJK SC），名单里的没装就把所有字体
//! 挨个试一遍——每个词都这样，排一段从两三毫秒变成七八十毫秒。这里按装着的字体给名单。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use cosmic_text::fontdb::{Database, FaceInfo, Style, Weight};
use cosmic_text::{Fallback, FontSystem, PlatformFallback};
use unicode_script::{Script, UnicodeScript};

/// 正文、等宽的字体：各系统自带的里头一个有的。苹方在英文的 macOS 上不一定下载过（系统自己画界面的那份是新格式，这里画不了），冬青黑体都有
const SANS: [&str; 9] = ["PingFang SC", "Hiragino Sans GB", "Microsoft YaHei UI", "Microsoft YaHei", "Noto Sans CJK SC", "Source Han Sans SC", "Noto Sans SC", "WenQuanYi Micro Hei", "DejaVu Sans"];
const MONO: [&str; 7] = ["Menlo", "Cascadia Mono", "Consolas", "JetBrains Mono", "Noto Sans Mono", "DejaVu Sans Mono", "Liberation Mono"];
/// 系统名单里的中文字体没装时先看这几个
const HAN: [&str; 9] = ["Hiragino Sans GB", "Microsoft YaHei UI", "Microsoft YaHei", "Source Han Sans SC", "Source Han Sans CN", "Noto Sans SC", "WenQuanYi Micro Hei", "WenQuanYi Zen Hei", "Droid Sans Fallback"];
/// 界面用的几档粗细：正文 400、标题 600、等宽的 700
const WEIGHTS: [Weight; 3] = [Weight::NORMAL, Weight::SEMIBOLD, Weight::BOLD];

static MONO_NAME: OnceLock<&'static str> = OnceLock::new();
static FOUND: OnceLock<Found> = OnceLock::new();

/// 等宽字体的名字
pub fn mono_name() -> &'static str {
    MONO_NAME.get().copied().unwrap_or(MONO[0])
}

type Names = &'static [&'static str];

/// 这台上哪种文字用哪个字体
#[derive(Clone)]
struct Found {
    db: Arc<Database>,
    /// 中文的：别的文字它也有的话就用它，样子一致
    han: Option<&'static str>,
    common: Names,
    known: Arc<Mutex<HashMap<Script, Names>>>,
}

fn has(db: &Database, name: &str) -> bool {
    db.faces().any(|face| named(face, name))
}

fn named(face: &FaceInfo, name: &str) -> bool {
    face.families.iter().any(|(family, _)| family == name)
}

fn first(db: &Database, names: &[&'static str]) -> Option<&'static str> {
    names.iter().find(|name| has(db, name)).copied()
}

/// 这种文字常用的几个字
fn sample(script: Script) -> Vec<char> {
    match script {
        // 要有简体才有的字：日文、韩文的字体里也有不少汉字
        Script::Han => "中文的一是这说们选录".chars().collect(),
        Script::Hiragana => "あいのをん".chars().collect(),
        Script::Katakana => "アイノヲン".chars().collect(),
        Script::Hangul => "가나다한글".chars().collect(),
        _ => ('\u{80}'..='\u{1ffff}').filter(|c| c.is_alphabetic() && c.script() == script).take(40).collect(),
    }
}

fn covers(db: &Database, face: &FaceInfo, sample: &[char]) -> usize {
    let count = |data: &[u8], index: u32| {
        let map = swash::FontRef::from_index(data, index as usize)?.charmap();
        Some(sample.iter().filter(|c| map.map(**c) != 0).count())
    };
    db.with_face_data(face.id, count).flatten().unwrap_or(0)
}

/// 装着的字体里这种文字最全的；一样全的先要黑体、等宽放后面
fn search(db: &Database, script: Script, prefer: Option<&'static str>) -> Option<&'static str> {
    let sample = sample(script);
    let full = |name: &str| db.faces().find(|face| named(face, name)).is_some_and(|face| covers(db, face, &sample) == sample.len());
    if let Some(name) = prefer.filter(|name| full(name)) {
        return Some(name);
    }
    let plain = |name: &str| ["Serif", "Mono", "Song", "Ming", "Kai"].iter().filter(|word| name.contains(**word)).count();
    let all = db.faces().filter(|face| face.style == Style::Normal).filter_map(|face| {
        let (count, name) = (covers(db, face, &sample), &face.families.first()?.0);
        (count > 0).then(|| ((count, std::cmp::Reverse(plain(name))), name))
    });
    let (_, name) = all.max_by_key(|(rank, _)| *rank)?;
    Some(Box::leak(name.clone().into_boxed_str()))
}

impl Found {
    fn new(db: Database, locale: &str) -> Found {
        let installed = |names: &[&'static str]| names.iter().copied().filter(|name| has(&db, name)).collect::<Vec<_>>();
        let listed = installed(PlatformFallback.script_fallback(Script::Han, locale));
        let han = listed.first().copied().or_else(|| first(&db, &HAN)).or_else(|| search(&db, Script::Han, None));
        // 标点、符号不算哪种文字，只看这一份：中文字体里也有不少
        let mut common = installed(PlatformFallback.common_fallback());
        common.extend(han.filter(|han| !common.contains(han)));
        Found { db: Arc::new(db), han, common: common.leak(), known: Arc::default() }
    }
}

impl Fallback for Found {
    fn common_fallback(&self) -> &[&'static str] {
        self.common
    }

    fn forbidden_fallback(&self) -> &[&'static str] {
        PlatformFallback.forbidden_fallback()
    }

    fn script_fallback(&self, script: Script, locale: &str) -> &[&'static str] {
        let mut known = self.known.lock().unwrap();
        known.entry(script).or_insert_with(|| {
            let listed: Vec<_> = PlatformFallback.script_fallback(script, locale).iter().copied().filter(|name| has(&self.db, name)).collect();
            let found = if listed.is_empty() { search(&self.db, script, self.han).into_iter().collect() } else { listed };
            found.leak()
        })
    }
}

/// 排版库只用正好有那一档粗细的字体；没有的（Noto、雅黑没有 600，冬青黑体只有 300 和 600）拿最接近的顶上，要粗的先往粗里找
fn fill_weights(db: &mut Database, names: &[&str]) {
    let mut more = Vec::new();
    for name in names {
        let faces: Vec<&FaceInfo> = db.faces().filter(|face| named(face, name) && face.style == Style::Normal).collect();
        for want in WEIGHTS {
            let varies = |data: &[u8], index: u32| {
                let axis = swash::FontRef::from_index(data, index as usize)?.variations().find_by_tag(swash::tag_from_bytes(b"wght"))?;
                Some((axis.min_value()..=axis.max_value()).contains(&(want.0 as f32)))
            };
            if faces.iter().any(|face| face.weight == want || db.with_face_data(face.id, varies).flatten() == Some(true)) {
                continue;
            }
            let near = |face: &&&FaceInfo| (want > Weight::NORMAL && face.weight < want, face.weight.0.abs_diff(want.0));
            more.extend(faces.iter().min_by_key(near).map(|face| FaceInfo { weight: want, ..(*face).clone() }));
        }
    }
    more.into_iter().for_each(|face| {
        db.push_face_info(face);
    });
}

fn build(locale: String, mut db: Database) -> (FontSystem, Found, &'static str) {
    if let Some(name) = first(&db, &SANS) {
        db.set_sans_serif_family(name);
    }
    let mono = first(&db, &MONO).unwrap_or(MONO[0]);
    db.set_monospace_family(mono);
    let found = Found::new(db.clone(), &locale);
    let sans = db.family_name(&cosmic_text::Family::SansSerif).to_string();
    let names: Vec<&str> = found.common.iter().copied().chain([sans.as_str(), mono]).collect();
    fill_weights(&mut db, &names);
    (FontSystem::new_with_locale_and_db_and_fallback(locale, db, found.clone()), found, mono)
}

/// 系统的语言、装着的字体
#[cfg(not(windows))]
fn installed() -> (String, Database) {
    FontSystem::new().into_locale_and_db()
}

/// 杀毒软件每打开一个字体都要查一遍，头一次开一个个读要十来秒：几个线程分着读
#[cfg(windows)]
fn installed() -> (String, Database) {
    let dirs = [("SystemRoot", "Fonts"), ("LOCALAPPDATA", "Microsoft\\Windows\\Fonts"), ("APPDATA", "Microsoft\\Windows\\Fonts")];
    let dirs = dirs.iter().filter_map(|(root, dir)| Some(std::path::PathBuf::from(std::env::var_os(root)?).join(dir)));
    (sys_locale::get_locale().unwrap_or_else(|| "en-US".into()), read(dirs))
}

/// 这几个目录里的字体（不看子目录），先后和一个个读的一样
#[cfg(any(windows, test))]
fn read(dirs: impl Iterator<Item = std::path::PathBuf>) -> Database {
    let known = |path: &std::path::PathBuf| path.extension().is_some_and(|e| ["ttf", "ttc", "otf", "otc"].iter().any(|k| e.eq_ignore_ascii_case(k)));
    let files: Vec<_> = dirs.filter_map(|dir| std::fs::read_dir(dir).ok()).flatten().flatten().map(|e| e.path()).filter(known).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let work = || {
        let mut got = Vec::new();
        while let Some((i, file)) = Some(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)).and_then(|i| Some((i, files.get(i)?))) {
            let mut one = Database::new();
            let _ = one.load_font_file(file);
            got.push((i, one));
        }
        got
    };
    let many = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(4, 12);
    let mut all: Vec<_> = std::thread::scope(|s| {
        let threads: Vec<_> = (0..many).map(|_| s.spawn(work)).collect();
        threads.into_iter().flat_map(|t| t.join().unwrap_or_default()).collect()
    });
    all.sort_by_key(|(i, _)| *i);
    let mut db = Database::new();
    all.iter().flat_map(|(_, one)| one.faces()).for_each(|face| {
        db.push_face_info(face.clone());
    });
    db
}

static ALL: OnceLock<(String, Database)> = OnceLock::new();

fn all() -> &'static (String, Database) {
    ALL.get_or_init(|| {
        let t = std::time::Instant::now();
        let (locale, db) = installed();
        let read = t.elapsed();
        let (fs, found, mono) = build(locale, db);
        let _ = (MONO_NAME.set(mono), FOUND.set(found));
        eprintln!("字体库：{} 个字体，读 {:.0} ms，挑 {:.0} ms", fs.db().len(), read.as_secs_f64() * 1000.0, (t.elapsed() - read).as_secs_f64() * 1000.0);
        fs.into_locale_and_db()
    })
}

/// 一启动就在旁边读起来，建窗口、开显卡时不闲着
pub fn start() {
    let _ = std::thread::Builder::new().name("fonts".into()).spawn(all);
}

/// 装着的字体都读进来；只读一遍，再开窗口用现成的
pub fn load() -> FontSystem {
    let (locale, db) = all();
    copy(locale.clone(), db.clone())
}

/// Windows 的图标字体（窗口按钮用）
#[cfg(windows)]
pub fn signs() -> Option<&'static str> {
    static NAME: OnceLock<Option<&'static str>> = OnceLock::new();
    *NAME.get_or_init(|| first(&all().1, &["Segoe Fluent Icons", "Segoe MDL2 Assets"]))
}

/// 另一个线程用的：字体、id 都一样
pub fn copy(locale: String, db: Database) -> FontSystem {
    match FOUND.get() {
        Some(found) => FontSystem::new_with_locale_and_db_and_fallback(locale, db, found.clone()),
        None => FontSystem::new_with_locale_and_db(locale, db),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmic_text::{Attrs, Buffer, Family, Metrics, Shaping};

    /// 名单上的中文字体一个都没装（文泉驿、Droid 的 Linux）：自己找得到，粗的、等宽的里头也用它，不满世界找
    #[test]
    fn finds_chinese_without_the_listed_fonts() {
        let (locale, mut db) = FontSystem::new().into_locale_and_db();
        let gone = [PlatformFallback.script_fallback(Script::Han, &locale), &SANS, &HAN].concat();
        let ids: Vec<_> = db.faces().filter(|face| gone.iter().any(|name| *name != "DejaVu Sans" && named(face, name))).map(|face| face.id).collect();
        ids.into_iter().for_each(|id| db.remove_face(id));
        let Some(han) = search(&db, Script::Han, None) else { return eprintln!("这台没有别的中文字体，不测") };
        let latin = db.faces().find(|face| face.weight == Weight::NORMAL && !named(face, han) && covers(&db, face, &['a']) == 1 && covers(&db, face, &['中', '文', '的', '字']) == 0).map(|face| face.families[0].0.clone());
        db.set_sans_serif_family(latin.unwrap_or_else(|| han.into()));
        let (mut fs, found, mono) = build(locale, db);
        assert_eq!(found.han, Some(han));
        assert_eq!(found.script_fallback(Script::Han, ""), [han]);
        for family in [Family::SansSerif, Family::Name(mono)] {
            for weight in [Weight::NORMAL, Weight::SEMIBOLD, Weight::BOLD] {
                let mut b = Buffer::new(&mut fs, Metrics::new(15.0, 24.0));
                b.set_text("中文的字", &Attrs::new().family(family).weight(weight), Shaping::Advanced, None);
                b.shape_until_scroll(&mut fs, false);
                let glyphs: Vec<_> = b.layout_runs().flat_map(|run| run.glyphs.to_vec()).collect();
                assert_eq!(glyphs.len(), 4);
                for glyph in glyphs {
                    let face = fs.db().face(glyph.font_id).unwrap();
                    assert!(glyph.glyph_id != 0 && named(face, han), "{family:?} {weight:?}：要 {han}，用了 {:?}", face.families);
                }
            }
        }
    }

    /// 没下载过苹方的 Mac：正文、中文都用冬青黑体，不去挑日文、韩文的
    #[test]
    #[cfg(target_os = "macos")]
    fn does_without_pingfang() {
        let (locale, mut db) = FontSystem::new().into_locale_and_db();
        let ids: Vec<_> = db.faces().filter(|face| face.families.iter().any(|(name, _)| name.contains("PingFang"))).map(|face| face.id).collect();
        ids.into_iter().for_each(|id| db.remove_face(id));
        let han = search(&db, Script::Han, None).unwrap();
        assert!(!["Hiragino Sans", "Apple SD Gothic Neo"].contains(&han), "{han} 里没有简体字");
        let (fs, found, _) = build(locale, db);
        assert_eq!((fs.db().family_name(&Family::SansSerif), found.han), ("Hiragino Sans GB", Some("Hiragino Sans GB")));
    }

    /// 分着读的和一个个读的一样
    #[test]
    fn reads_the_same_in_parts() {
        let Some(dir) = ["C:\\Windows\\Fonts", "/System/Library/Fonts", "/usr/share/fonts/truetype/dejavu"].iter().find(|dir| std::path::Path::new(dir).is_dir()) else { return };
        let faces = |db: &Database| db.faces().map(|face| (face.post_script_name.clone(), face.index, face.weight)).collect::<Vec<_>>();
        let (parts, mut one) = (read([dir.into()].into_iter()), Database::new());
        let files = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_file());
        files.filter(|p| p.extension().is_some_and(|e| ["ttf", "ttc", "otf", "otc"].iter().any(|k| e.eq_ignore_ascii_case(k)))).for_each(|p| drop(one.load_font_file(p)));
        assert!(!parts.is_empty());
        assert_eq!(faces(&parts), faces(&one));
    }

    /// 只有 300 和 600 的（冬青黑体）：正文用细的那份，粗的都用粗的那份
    #[test]
    fn lends_the_nearest_weight() {
        let (_, db) = FontSystem::new().into_locale_and_db();
        let plain = |face: &&FaceInfo| db.with_face_data(face.id, |data, index| swash::FontRef::from_index(data, index as usize).is_some_and(|f| f.variations().next().is_none())).unwrap_or(false);
        let Some(face) = db.faces().filter(|face| face.style == Style::Normal).find(plain) else { return };
        let mut two = Database::new();
        for weight in [300, 600] {
            two.push_face_info(FaceInfo { weight: Weight(weight), post_script_name: weight.to_string(), families: vec![("两档".into(), face.families[0].1)], ..face.clone() });
        }
        fill_weights(&mut two, &["两档"]);
        let from = |want: Weight| two.faces().find(|face| face.weight == want).map(|face| face.post_script_name.as_str());
        assert_eq!(WEIGHTS.map(from), [Some("300"), Some("600"), Some("600")]);
    }

    /// 界面要的几档粗细都有，常用的字都画得出来
    #[test]
    fn every_weight_has_a_face() {
        let (mut fs, found, mono) = {
            let (locale, db) = FontSystem::new().into_locale_and_db();
            build(locale, db)
        };
        if fs.db().is_empty() {
            return;
        }
        let sans = fs.db().family_name(&Family::SansSerif).to_string();
        // 中文字体里不一定有英文字母
        for (name, text) in [(sans.as_str(), "a"), (mono, "a")].into_iter().chain(found.han.map(|h| (h, "中"))) {
            for weight in WEIGHTS {
                let attrs = Attrs::new().family(Family::Name(name)).weight(weight);
                let mut b = Buffer::new(&mut fs, Metrics::new(15.0, 24.0));
                b.set_text(text, &attrs, Shaping::Advanced, None);
                b.shape_until_scroll(&mut fs, false);
                let id = b.layout_runs().next().unwrap().glyphs[0].font_id;
                assert!(!has(fs.db(), name) || named(fs.db().face(id).unwrap(), name), "{name} {weight:?}");
            }
        }
    }
}
