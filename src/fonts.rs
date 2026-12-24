//! 系统的字体库。排版库碰到主字体里没有的字，先按它写死的名单找（Linux 上中文只认 Noto Sans CJK SC），名单里的没装就把所有字体
//! 挨个试一遍——每个词都这样，排一段从两三毫秒变成七八十毫秒。这里按装着的字体给名单。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use cosmic_text::fontdb::{Database, FaceInfo, Style, Weight};
use cosmic_text::{Fallback, FontSystem, PlatformFallback};
use unicode_script::{Script, UnicodeScript};

/// 正文、等宽的字体：各系统自带的里头一个有的
const SANS: [&str; 8] = ["PingFang SC", "Microsoft YaHei UI", "Microsoft YaHei", "Noto Sans CJK SC", "Source Han Sans SC", "Noto Sans SC", "WenQuanYi Micro Hei", "DejaVu Sans"];
const MONO: [&str; 7] = ["Menlo", "Cascadia Mono", "Consolas", "JetBrains Mono", "Noto Sans Mono", "DejaVu Sans Mono", "Liberation Mono"];
/// 系统名单里的中文字体没装时先看这几个
const HAN: [&str; 8] = ["Microsoft YaHei UI", "Microsoft YaHei", "Source Han Sans SC", "Source Han Sans CN", "Noto Sans SC", "WenQuanYi Micro Hei", "WenQuanYi Zen Hei", "Droid Sans Fallback"];
/// 界面用的两档粗：正文的标题 600、等宽的 700
const BOLD: [Weight; 2] = [Weight::SEMIBOLD, Weight::BOLD];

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
        Script::Han => "中文的一是了我不在有".chars().collect(),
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

/// 排版库只用正好有那一档粗细的字体；没有的（Noto、雅黑没有 600，不少中文字体只有一档）拿最接近的顶上：先往粗里找
fn fill_weights(db: &mut Database, names: &[&str]) {
    let mut more = Vec::new();
    for name in names {
        let faces: Vec<&FaceInfo> = db.faces().filter(|face| named(face, name) && face.style == Style::Normal).collect();
        for want in BOLD {
            let varies = |data: &[u8], index: u32| {
                let axis = swash::FontRef::from_index(data, index as usize)?.variations().find_by_tag(swash::tag_from_bytes(b"wght"))?;
                Some((axis.min_value()..=axis.max_value()).contains(&(want.0 as f32)))
            };
            if faces.iter().any(|face| face.weight == want || db.with_face_data(face.id, varies).flatten() == Some(true)) {
                continue;
            }
            let near = |face: &&&FaceInfo| (face.weight < want, face.weight.0.abs_diff(want.0));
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

/// 装着的字体都读进来
pub fn load() -> FontSystem {
    let (locale, db) = FontSystem::new().into_locale_and_db();
    let (fs, found, mono) = build(locale, db);
    let _ = (MONO_NAME.set(mono), FOUND.set(found));
    fs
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

    /// 界面要的两档粗细都有，常用的字都画得出来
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
            for weight in BOLD {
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
