use std::collections::BTreeMap;
use std::fs;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use encoding_rs::{BIG5, EUC_JP, EUC_KR, Encoding, GBK};
use sha2::{Digest, Sha256};
use skrifa::instance::{LocationRef, Size};
use skrifa::string::StringId;
use skrifa::{FontRef, MetadataProvider};

use super::*;
use crate::fetch::server::{Response, Routes, Server};

const FACES: [Face; 9] = [
    Face::Pixel,
    Face::Sans,
    Face::Condensed,
    Face::Rounded,
    Face::Serif,
    Face::Blackletter,
    Face::Hand,
    Face::Brush,
    Face::Block,
];

/// What a language is written with besides the plain letters of Latin. Each
/// stands for its capital too.
const LETTERS: &[(&str, &str)] = &[
    ("af_za", "áéèêëíîïóôúû"),
    ("az_az", "çəğıöşü"),
    ("bs_ba", "čćđšž"),
    ("ca_es", "àçéèíïóòúü·"),
    ("cs_cz", "áčďéěíňóřšťúůýž"),
    ("cy_gb", "áàâäéèêëíìîïóòôöúùûüýỳŷÿẃẁŵẅ"),
    ("da_dk", "æøåé"),
    ("de_de", "äöüß"),
    ("en_us", ""),
    ("eo_uy", "ĉĝĥĵŝŭ"),
    ("es_mx", "áéíñóúü¿¡"),
    ("et_ee", "äõöüšž"),
    ("eu_es", "ñç"),
    ("fi_fi", "äöåšž"),
    ("fil_ph", "ñáéíóú"),
    ("fr_fr", "àâæçéèêëîïôœùûüÿ«»"),
    ("ga_ie", "áéíóú"),
    ("gl_es", "áéíïñóúü"),
    ("hr_hr", "čćđšž"),
    ("hu_hu", "áéíóöőúüű"),
    ("id_id", "é"),
    ("is_is", "áðéíóúýþæö"),
    ("it_it", "àèéìíîòóùú"),
    ("la_la", "āēīōūæœ"),
    ("lt_lt", "ąčęėįšųūž"),
    ("lv_lv", "āčēģīķļņšūž"),
    ("ms_my", "é"),
    ("mt_mt", "ċġħżàèìòù"),
    ("nl_nl", "áéèëíïóöúü"),
    ("nn_no", "æøåéèêóòôü"),
    ("no_no", "æøåéèêóòôü"),
    ("pl_pl", "ąćęłńóśźż"),
    ("pt_br", "ãáàâçéêíõóôúü"),
    ("ro_ro", "ăâîșț"),
    ("sk_sk", "áäčďéíĺľňóôŕšťúýž"),
    ("sl_si", "čšž"),
    ("sq_al", "ëç"),
    ("sr_cs", "čćđšž"),
    ("sv_se", "åäöéà"),
    ("tr_tr", "çğıöşüâîûİ"),
    ("uz_uz", "‘’"),
    (
        "vi_vn",
        "àảãáạăằẳẵắặâầẩẫấậđèẻẽéẹêềểễếệìỉĩíịòỏõóọôồổỗốộơờởỡớợùủũúụưừửữứựỳỷỹýỵ",
    ),
    ("be_by", "абвгдеёжзійклмнопрстуўфхцчшыьэюя"),
    ("bg_bg", "абвгдежзийклмнопрстуфхцчшщъьюя"),
    ("mk_mk", "абвгдѓежзѕијклљмнњопрстќуфхцчџш"),
    ("ru_ru", "абвгдеёжзийклмнопрстуфхцчшщъыьэюя"),
    ("sr_sp", "абвгдђежзијклљмнњопрстћуфхцчџш"),
    ("uk_ua", "абвгґдеєжзиіїйклмнопрстуфхцчшщьюя"),
    ("ba_ru", "абвгғдҙеёжзийкҡлмнңоөпрҫстуүфхһцчшщъыьэәюя"),
    ("cv_ru", "аӑбвгдеёӗжзийклмнопрсҫтуӳфхцчшщъыьэюя"),
    ("kk_kz", "аәбвгғдеёжзийкқлмнңоөпрстуұүфхһцчшщъыіьэюя"),
    ("mn_mn", "абвгдеёжзийклмноөпрстуүфхцчшщъыьэюя"),
    ("rpr", "абвгдежзиійклмнопрстуфхцчшщъыьѣэюяѳѵ"),
    ("tt_ru", "аәбвгдеёжҗзийклмнңоөпрстуүфхһцчшщъыьэюя"),
    ("el_gr", "αβγδεζηθικλμνξοπρσςτυφχψωάέήίόύώϊϋΐΰ"),
    ("ar_sa", "ءآأؤإئابةتثجحخدذرزسشصضطظعغفقكلمنهوىيًٌٍَُِّْ،؛؟٠١٢٣٤٥٦٧٨٩"),
    ("fa_ir", "آأؤئابپتثجچحخدذرزژسشصضطظعغفقکگلمنهوی،؛؟۰۱۲۳۴۵۶۷۸۹"),
    ("he_il", "אבגדהוזחטיךכלםמןנסעףפץצקרשת"),
    ("yi_de", "אבגדהוזחטיךכלםמןנסעףפץצקרשת"),
];

fn letters(locale: &str) -> Vec<char> {
    let double = |encoding: &'static Encoding, leads: std::ops::RangeInclusive<u8>| {
        leads
            .flat_map(|lead| (0x40..=0xfe).map(move |trail| [lead, trail]))
            .filter(move |[_, trail]| encoding == BIG5 || *trail >= 0xa1)
            // Behind the everyday characters Big5 has some of its extensions.
            .filter(move |pair| encoding != BIG5 || *pair <= [0xc6, 0x7e])
            .filter_map(move |pair| {
                let text = encoding.decode_without_bom_handling_and_without_replacement(&pair)?;
                text.chars().next().filter(|_| text.chars().count() == 1)
            })
    };
    match locale {
        // The syllables and characters in everyday use.
        "ko_kr" => double(EUC_KR, 0xb0..=0xc8).collect(),
        "ja_jp" => ('ぁ'..='ん')
            .chain('ァ'..='ヶ')
            .chain("ー、。「」・！？".chars())
            .chain(double(EUC_JP, 0xb0..=0xcf))
            .collect(),
        "zh_cn" => double(GBK, 0xb0..=0xd7)
            // The last row ends in characters of nobody's.
            .filter(|c| !('\u{e000}'..='\u{f8ff}').contains(c))
            .chain("，。！？：；“”（）".chars())
            .collect(),
        "zh_tw" | "zh_hk" | "lzh" => double(BIG5, 0xa4..=0xc6)
            .chain("，。！？：；「」（）".chars())
            .collect(),
        "th_th" => ('ก'..='\u{e3a}').chain('฿'..='๛').collect(),
        "hi_in" => ('\u{901}'..='\u{903}')
            .chain('अ'..='ह')
            .chain('\u{93c}'..='\u{94d}')
            .chain('०'..='९')
            .collect(),
        "hy_am" => ('Ա'..='Ֆ').chain('ա'..='և').collect(),
        "ka_ge" => ('ა'..='ჰ').collect(),
        "ta_in" => "அஆஇஈஉஊஎஏஐஒஓஔகஙசஞடணதநபமயரலவழளறனஜஷஸஹாிீுூெேைொோௌ்"
            .chars()
            .collect(),
        "kn_in" => "ಅಆಇಈಉಊಋಎಏಐಒಓಔಕಖಗಘಙಚಛಜಝಞಟಠಡಢಣತಥದಧನಪಫಬಭಮಯರಲವಶಷಸಹಳಾಿೀುೂೃೆೇೈೊೋೌ್"
            .chars()
            .collect(),
        _ => {
            let (_, own) = LETTERS
                .iter()
                .find(|(other, _)| *other == locale)
                .expect("a language with letters");
            own.chars()
                .chain(own.chars().filter_map(|letter| {
                    let mut capital = letter.to_uppercase();
                    capital.next().filter(|_| capital.next().is_none())
                }))
                .collect()
        }
    }
}

fn locales() -> impl Iterator<Item = &'static str> {
    let others = [
        "ko_kr", "ja_jp", "zh_cn", "zh_tw", "zh_hk", "lzh", "th_th", "hi_in", "hy_am", "ka_ge",
        "ta_in", "kn_in",
    ];
    LETTERS.iter().map(|(locale, _)| *locale).chain(others)
}

fn look(face: Face, weight: Weight) -> Look {
    Look {
        face,
        weight,
        coarse: true,
    }
}

fn every_look() -> impl Iterator<Item = Look> {
    FACES
        .into_iter()
        .flat_map(|face| [look(face, Weight::Regular), look(face, Weight::Bold)])
}

fn every_font() -> BTreeMap<&'static str, &'static Font> {
    locales()
        .chain(["tlh_aa"])
        .flat_map(|locale| wanted(Catalogue::of(locale), every_look()))
        .map(|Wanted { font, .. }| (font.sha256, font))
        .collect()
}

/// A file somebody publishes, which is gone from the first of its addresses.
fn published(web: &Server, file: &'static str, content: &[u8]) -> Wanted {
    let digest = Sha256::digest(content);
    let hash: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    let font = Font {
        name: file,
        folders: ["/gone/", "/"].map(|folder| &*web.at(folder).leak()),
        file,
        size: content.len(),
        sha256: hash.leak(),
    };
    Wanted {
        font: Box::leak(Box::new(font)),
        uses: vec![(Face::Sans, None)],
    }
}

fn two_fonts() -> (Server, [Wanted; 2]) {
    let web = Server::start(|_| {
        Routes::from([
            ("/one".to_owned(), Response::ok("one font")),
            ("/two".to_owned(), Response::ok("another")),
        ])
    });
    let wanted = [
        published(&web, "one", b"one font"),
        published(&web, "two", b"another"),
    ];
    (web, wanted)
}

fn names(locale: &str, look: Look) -> Vec<(&'static str, Face, Option<f32>)> {
    Catalogue::of(locale)
        .fonts(look)
        .map(|(font, face, size)| (font.name, face, size))
        .collect()
}

#[test]
fn a_look_takes_its_own_font_and_the_sans_of_its_language() {
    let smooth = |locale: &str, face: Face| {
        let look = Look {
            coarse: false,
            ..look(face, Weight::Black)
        };
        names(locale, look)
    };
    assert_eq!(
        smooth("ko_kr", Face::Block),
        [
            ("Do Hyeon", Face::Block, None),
            ("Pretendard", Face::Sans, None)
        ]
    );
    // Korean has no blackletter and Tamil no squares.
    let [closest, _] = smooth("ko_kr", Face::Blackletter)[..] else {
        panic!("a font and the sans behind it");
    };
    assert_eq!(closest, ("Nanum Myeongjo", Face::Serif, None));
    for face in FACES {
        let sans = [("Noto Sans Tamil", Face::Sans, None); 2];
        assert_eq!(smooth("ta_in", face), sans);
        assert_eq!(names("ta_in", look(face, Weight::Bold)), sans);
        // A language nobody chose fonts for.
        let sans = ("Noto Sans", Face::Sans, None);
        assert_eq!(smooth("tlh_aa", face).last(), Some(&sans));
    }
}

#[test]
fn only_letters_of_squares_need_the_largest_squares() {
    let small = [
        ("Galmuri7", Face::Pixel, Some(8.0)),
        ("Galmuri9", Face::Pixel, Some(10.0)),
        ("Galmuri11", Face::Pixel, Some(12.0)),
    ];
    let brush = names("ko_kr", look(Face::Brush, Weight::Regular));
    assert_eq!(brush[0], ("East Sea Dokdo", Face::Brush, None));
    assert_eq!(brush[2..], small);
    let pixel = names("ko_kr", look(Face::Pixel, Weight::Regular));
    // As it is for tilted lettering, which is drawn like any other.
    assert_eq!(pixel[0], ("Galmuri14", Face::Pixel, None));
    assert_eq!(pixel[2..5], small);
    assert_eq!(pixel[5..], [("Galmuri14", Face::Pixel, Some(15.0))]);
    // Where it is the only one it has to do for small letters too.
    let thai = names("th_th", look(Face::Brush, Weight::Regular));
    assert_eq!(thai[2..], [("Unifont", Face::Pixel, Some(16.0))]);
}

#[test]
fn a_file_is_wanted_once_for_all_it_is_for() {
    let looks = [Face::Block, Face::Condensed, Face::Block].map(|face| Look {
        coarse: false,
        ..look(face, Weight::Bold)
    });
    let wanted = wanted(Catalogue::of("ko_kr"), looks);
    let uses: Vec<_> = wanted
        .iter()
        .map(|file| (file.font.name, &file.uses[..]))
        .collect();
    assert_eq!(
        uses,
        [
            (
                "Do Hyeon",
                &[(Face::Block, None), (Face::Condensed, None)][..]
            ),
            ("Pretendard", &[(Face::Sans, None)])
        ]
    );
}

#[test]
fn a_bold_look_takes_the_bold_file() {
    let file = |weight| Catalogue::of("ja_jp").smooth(Face::Serif, weight).1.file;
    assert_ne!(file(Weight::Regular), file(Weight::Bold));
    assert_eq!(file(Weight::Bold), file(Weight::Black));
}

#[test]
fn the_ways_to_write_chinese_and_serbian_have_their_own_fonts() {
    let name = |locale, face| Catalogue::of(locale).smooth(face, Weight::Black).1.name;
    assert_eq!(name("zh_cn", Face::Sans), "Noto Sans SC");
    for locale in ["zh_tw", "zh_HK", "lzh"] {
        assert_eq!(name(locale, Face::Sans), "Noto Sans TC");
    }
    assert_eq!(name("sr_sp", Face::Block), "Russo One");
    assert_eq!(name("sr_cs", Face::Block), "Bungee");
}

#[test]
fn a_font_is_fetched_once_and_again_when_it_was_damaged() {
    let dir = tempfile::tempdir().unwrap();
    let (web, wanted) = two_fonts();
    let get = || files(&wanted, dir.path(), false, &|| false).unwrap();
    let fonts = [Ok(b"one font".to_vec()), Ok(b"another".to_vec())];
    assert_eq!(get(), fonts);
    let mut requests = web.requests();
    requests.sort();
    assert_eq!(requests, ["/gone/one", "/gone/two", "/one", "/two"]);
    assert_eq!(get(), fonts);
    assert!(web.requests().is_empty());

    let kept = dir.path().join(wanted[0].font.sha256);
    fs::write(&kept, "one fond").unwrap();
    assert_eq!(get(), fonts);
    assert_eq!(web.requests(), ["/gone/one", "/one"]);
    assert_eq!(fs::read(kept).unwrap(), b"one font");
}

#[test]
fn a_font_that_cannot_be_had_leaves_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let (web, [one, two]) = two_fonts();
    let wanted = [one, published(&web, "three", b"never published"), two];
    let offline = files(&wanted, dir.path(), true, &|| false).unwrap();
    assert!(offline.iter().all(|file| file.is_err()));
    assert!(web.requests().is_empty());

    let online = files(&wanted, dir.path(), false, &|| false).unwrap();
    assert!(online[0].is_ok() && online[2].is_ok());
    assert!(online[1].as_ref().unwrap_err().contains("HTTP 404"));
    let offline = files(&wanted, dir.path(), true, &|| false).unwrap();
    assert_eq!(offline[0], online[0]);
    assert!(offline[1].as_ref().unwrap_err().contains("--offline"));
}

#[test]
fn jobs_at_once_fetch_a_font_once() {
    let dir = tempfile::tempdir().unwrap();
    let (web, wanted) = two_fonts();
    let turn = FETCHING.blocking_lock();
    thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                let files = files(&wanted, dir.path(), false, &|| false).unwrap();
                assert!(files.iter().all(Result::is_ok));
            });
        }
        // Until all of them have seen that it isn't here.
        thread::sleep(Duration::from_millis(300));
        drop(turn);
    });
    assert_eq!(web.requests().len(), 4);
}

#[test]
fn a_stop_does_not_wait_for_an_answer() {
    let dir = tempfile::tempdir().unwrap();
    let (web, _) = two_fonts();
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut font = published(&web, "one", b"one font");
    let address = format!("http://{}/", silent.local_addr().unwrap());
    font.font = Box::leak(Box::new(Font {
        folders: [address.leak(); 2],
        ..*font.font
    }));
    let stopped = AtomicBool::new(false);
    thread::scope(|scope| {
        let _open = scope.spawn(|| {
            let connection = silent.accept().unwrap();
            stopped.store(true, Ordering::Relaxed);
            connection
        });
        let stop = || stopped.load(Ordering::Relaxed);
        assert!(files(&[font], dir.path(), false, &stop).is_none());
    });
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn a_look_says_which_of_its_fonts_is_not_here() {
    let data = tempfile::tempdir().unwrap();
    let looks = [Face::Brush, Face::Block].map(|face| Look {
        coarse: false,
        ..look(face, Weight::Bold)
    });
    let ready = Lettering::prepare(data.path(), "ja_jp", looks, true, &|| false).unwrap();
    assert!(!ready.is_whole());
    let why = "could not be fetched: offline mode (--offline)";
    for (look, font) in looks.into_iter().zip(["Potta One", "Mochiy Pop One"]) {
        assert_eq!(ready.lacks(look), Some(format!("the font {font} {why}")));
    }

    let none = Lettering::prepare(data.path(), "ja_jp", [], true, &|| false).unwrap();
    assert!(none.is_whole());
    assert!(Lettering::prepare(data.path(), "ja_jp", looks, false, &|| true).is_none());
}

#[test]
fn a_look_does_without_what_another_font_makes_up_for() {
    let without = |names: &[&str], face: Face| {
        let catalogue = Catalogue::of("ko_kr");
        let fonts = every_look().flat_map(|look| catalogue.fonts(look));
        let missing = fonts.filter(|(font, ..)| names.contains(&font.name));
        let short = Lettering {
            fonts: Fonts::new(false),
            catalogue,
            missing: missing.map(|(font, ..)| (font, "gone".into())).collect(),
        };
        short.lacks(look(face, Weight::Bold))
    };
    let gone = |font: &str| Some(format!("the font {font} could not be fetched: gone"));
    let small = ["Galmuri7", "Galmuri9", "Galmuri11"];
    assert_eq!(without(&small[..2], Face::Brush), None);
    assert_eq!(without(&small, Face::Brush), gone("Galmuri7"));
    // Letters of squares have the largest left.
    assert_eq!(without(&small, Face::Pixel), None);
    assert_eq!(without(&["Galmuri14"], Face::Pixel), None);
    assert_eq!(without(&["Pretendard"], Face::Brush), None);
    assert_eq!(without(&["Pretendard"], Face::Sans), gone("Pretendard"));
    assert_eq!(
        without(&["Nanum Myeongjo"], Face::Blackletter),
        gone("Nanum Myeongjo")
    );
}

#[test]
fn every_font_is_credited() {
    let credits = include_str!("../../../../THIRD_PARTY_NOTICES");
    for font in every_font().values() {
        let credit = format!("{}, by ", font.name);
        let credited = credits.lines().any(|line| line.starts_with(&credit));
        assert!(credited, "{} is not in THIRD_PARTY_NOTICES", font.name);
    }
}

/// Fetches 450 MB: every font from both of its addresses.
#[test]
#[ignore = "needs the network"]
fn every_font_is_as_the_catalogue_says() {
    let data = tempfile::tempdir().unwrap();
    let fonts = every_font();
    let published = fonts
        .values()
        .flat_map(|font| font.addresses().map(|address| (*font, address)));
    let files: BTreeMap<&str, Vec<u8>> = Fetcher::new(PATIENCE, &|| false)
        .unwrap()
        .run(async |client| {
            join_all(published.map(async |(font, address)| {
                let file = Remote {
                    addresses: vec![address.clone()],
                    ..font.remote()
                };
                match file.get(client).await {
                    Ok(bytes) => (font.sha256, bytes),
                    Err(problem) => panic!("{address}: {problem}"),
                }
            }))
            .await
        })
        .unwrap()
        .into_iter()
        .collect();
    for (hash, bytes) in &files {
        remember(&data.path().join("fonts").join(hash), bytes, &|| false);
    }

    // What the sans behind them has to add.
    let gaps = [("Galmuri9", "ΆΈΉΊΌΎΏ")];
    for locale in locales() {
        let catalogue = Catalogue::of(locale);
        let letters: Vec<char> = ('!'..='~').chain(letters(locale)).collect();
        for Wanted { font, uses } in wanted(catalogue, every_look()) {
            let file = FontRef::new(&files[font.sha256]).unwrap();
            let map = file.charmap();
            let lacking: String = letters
                .iter()
                .filter(|letter| map.map(**letter).is_none())
                .collect();
            let count = lacking.chars().count();
            let of = letters.len();
            println!("{locale} {}: {} of {of}", font.name, of - count);
            assert!(
                // Of thousands of characters the rarest few may be missing.
                count * 100 <= of || gaps.contains(&(font.name, &lacking)),
                "{locale}: {} lacks {lacking}",
                font.name
            );
            for size in uses.iter().filter_map(|(_, size)| *size) {
                let metrics = file.glyph_metrics(Size::new(size), LocationRef::default());
                let sides: Vec<f32> = letters
                    .iter()
                    .take(500)
                    .filter_map(|letter| metrics.bounds(map.map(*letter)?))
                    .flat_map(|ink| [ink.x_min, ink.y_min, ink.x_max, ink.y_max])
                    .collect();
                let on = |side: &&f32| (*side - side.round()).abs() < 0.05;
                let whole = sides.iter().filter(on).count();
                // At another size no more than half of them are.
                assert!(
                    whole * 5 > sides.len() * 4,
                    "{} isn't made for {size} pixels: {whole} of {} sides",
                    font.name,
                    sides.len()
                );
            }
        }
        // Regular and bold only go together as one family.
        for face in FACES {
            let [regular, bold] = [Weight::Regular, Weight::Bold].map(|weight| {
                let (_, font) = catalogue.smooth(face, weight);
                let file = FontRef::new(&files[font.sha256]).unwrap();
                let names = file.localized_strings(StringId::FAMILY_NAME);
                names.english_or_first().map(|name| name.to_string())
            });
            assert_eq!(regular, bold, "{locale} {face:?}");
        }
        let ready = Lettering::prepare(data.path(), locale, every_look(), true, &|| false);
        assert!(ready.unwrap().is_whole());
    }
    let (_, sans) = Catalogue::of("ko_kr").smooth(Face::Sans, Weight::Regular);
    let sans = FontRef::new(&files[sans.sha256]).unwrap().charmap();
    assert!(('가'..='힣').all(|syllable| sans.map(syllable).is_some()));
}
