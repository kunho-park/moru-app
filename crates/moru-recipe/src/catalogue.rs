//! Which font lettering is set in: for each look and language the one a
//! designer would pick for a sign in the game. All are under the SIL Open Font
//! License, so anyone may use them and share what is set in them;
//! `THIRD_PARTY_NOTICES` names their authors.
//!
//! moru.gg hands the same files to those who draw a [`Recipe`](crate::Recipe).
//! A font that is new here has to get into its `src/lib/server/modFonts.ts` as
//! well.

use std::sync::Arc;

use moru_picture::{Face, Fonts, Piece, Weight};

use Set::{Like, One, Two};

/// What decides the font of a piece of lettering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    pub face: Face,
    pub weight: Weight,
    /// Whether single pixels show in its picture, where small letters of any
    /// face are set in squares.
    pub coarse: bool,
}

impl Look {
    pub fn of(piece: &Piece, coarse: bool) -> Self {
        Look {
            face: piece.face,
            weight: piece.weight,
            coarse,
        }
    }
}

/// A font and what it is for: a face each, and the size to set it in when its
/// squares are to be pixels.
pub struct Wanted {
    pub font: &'static Font,
    pub uses: Vec<(Face, Option<f32>)>,
}

impl Wanted {
    /// All the fonts for lettering of these looks, each once.
    pub fn all(catalogue: &'static Catalogue, looks: impl IntoIterator<Item = Look>) -> Vec<Self> {
        let mut wanted: Vec<Wanted> = Vec::new();
        for (font, face, pixel) in looks.into_iter().flat_map(|look| catalogue.fonts(look)) {
            let known = wanted
                .iter_mut()
                .find(|other| other.font.sha256 == font.sha256);
            match known {
                Some(Wanted { uses, .. }) if uses.contains(&(face, pixel)) => {}
                Some(Wanted { uses, .. }) => uses.push((face, pixel)),
                None => wanted.push(Wanted {
                    font,
                    uses: vec![(face, pixel)],
                }),
            }
        }
        wanted
    }

    /// Put its `file` among `fonts` for all it is for.
    pub fn add_to(&self, fonts: &mut Fonts, file: &Arc<Vec<u8>>) {
        for (face, pixel) in &self.uses {
            fonts
                .add(file.clone(), *face, *pixel)
                .expect("what has the hash of a font is that font");
        }
    }
}

#[derive(Debug)]
pub struct Font {
    pub name: &'static str,
    #[cfg(feature = "addresses")]
    pub folders: [&'static str; 2],
    #[cfg(feature = "addresses")]
    pub file: &'static str,
    pub size: usize,
    pub sha256: &'static str,
}

#[cfg(feature = "addresses")]
impl Font {
    /// The same file at each, the better one first.
    pub fn addresses(&self) -> [String; 2] {
        self.folders.map(|folder| format!("{folder}{}", self.file))
    }
}

/// Folders of one commit or release, so what is in them stays as it is.
#[cfg(feature = "addresses")]
mod at {
    // jsDelivr sends files packed, which makes most fonts half as long and
    // fonts of squares a sixth. GitHub sends them as they are.
    macro_rules! github {
        ($repository:literal, $commit:literal, $folder:literal) => {
            [
                concat!(
                    "https://cdn.jsdelivr.net/gh/",
                    $repository,
                    "@",
                    $commit,
                    "/",
                    $folder
                ),
                concat!(
                    "https://raw.githubusercontent.com/",
                    $repository,
                    "/",
                    $commit,
                    "/",
                    $folder
                ),
            ]
        };
    }

    pub const GOOGLE: [&str; 2] = github!(
        "google/fonts",
        "ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9",
        "ofl/"
    );
    pub const GALMURI: [&str; 2] = github!(
        "quiple/galmuri",
        "71e1cacf1437a11220307120e63e30bc275312d4",
        "dist/"
    );
    pub const MISEKI: [&str; 2] = github!(
        "ItMarki/MisekiBitmap",
        "64b102ca30abe4de0733d9e80c0336a148297a2e",
        "fonts/"
    );
    pub const BOUTIQUE_7: [&str; 2] = github!(
        "scott0107000/BoutiqueBitmap7x7",
        "b174bc547dfaad118642316f279b4fec82ca7121",
        ""
    );
    pub const BOUTIQUE_9: [&str; 2] = github!(
        "scott0107000/BoutiqueBitmap9x9",
        "0f343adff9fbc63267d8bcdf2bb5dd32b4d7b701",
        ""
    );
    pub const CUBIC: [&str; 2] = github!(
        "ACh-K/Cubic-11",
        "4c566f7d6cc5c05ee360fe9cff56b5da1fcafd4d",
        "fonts/ttf/"
    );
    pub const FUSION: [&str; 2] = github!(
        "TakWolf/godot-pixel-font-localization-sample",
        "3dacf0fc9959f39ab3591226edccfcc5670d8a31",
        "assets/fonts/fusion-pixel/"
    );
    pub const ROOYIN: [&str; 2] = github!(
        "MohamadDarvishi/Rooyin",
        "34547205edfc77a11eebe1f9bd20de849870729f",
        "Fonts/Font%20Family/"
    );
    pub const UNIXEL: [&str; 2] = github!(
        "MDarvishi5124/Unixel",
        "8b826de3f93d5981df9bdf6d471fd694d909f5a5",
        "font/"
    );
    pub const PRETENDARD: [&str; 2] = github!(
        "orioncactus/pretendard",
        "5c41199ea0024a9e0b2cb31735265056e5472d76",
        "packages/pretendard/dist/public/variable/"
    );
    pub const NOTO_CJK: [&str; 2] = github!(
        "notofonts/noto-cjk",
        "f8d157532fbfaeda587e826d4cd5b21a49186f7c",
        "Serif/SubsetOTF/"
    );
    // GNU's own server is slow and sends it unpacked. The first is a copy
    // somebody keeps of the same file.
    pub const UNIFONT: [&str; 2] = [
        "https://cdn.jsdelivr.net/gh/gridaco/grida@acf2f0e7ad13398fdc43dca47d7bff0f0b4598f8/fixtures/fonts/Unifont/",
        "https://ftp.gnu.org/gnu/unifont/unifont-16.0.04/",
    ];
}

macro_rules! fonts {
    ($($id:ident = $name:literal, $folders:path, $file:literal, $size:literal, $sha256:literal;)+) => {$(
        const $id: Font = Font {
            name: $name,
            #[cfg(feature = "addresses")]
            folders: $folders,
            #[cfg(feature = "addresses")]
            file: $file,
            size: $size,
            sha256: $sha256,
        };
    )+};
}

fonts! {
    // Of squares.
    GALMURI_7 = "Galmuri7", at::GALMURI, "Galmuri7.ttf",
        3_702_440, "c845c6bf6f7236ed370aed4a8f8d9b4f25e6a18f63515777fe4153d287c32917";
    GALMURI_9 = "Galmuri9", at::GALMURI, "Galmuri9.ttf",
        4_649_144, "e84e821b18be15b9e3a907ceb83cfba25fabf51c80b7edf0d2921cf8f8e1a11d";
    GALMURI_11 = "Galmuri11", at::GALMURI, "Galmuri11.ttf",
        5_376_428, "e24256f42e43713d2ea086a1e1669d78b968f5b3cc547e5c157f0606ffa5def1";
    GALMURI_14 = "Galmuri14", at::GALMURI, "Galmuri14.ttf",
        5_636_376, "6fe6c3fe4369e3837ac348431e8670733d67aa4bd550982baa72cc93c81a1c68";
    UNIFONT = "Unifont", at::UNIFONT, "unifont-16.0.04.otf",
        5_320_880, "0e3981ab552231b5a2a870f2b61741903a4bf25c23ef5aeb05fdced1b3c7af4d";
    PRESS_START = "Press Start 2P", at::GOOGLE, "pressstart2p/PressStart2P-Regular.ttf",
        118_204, "034c77f1f05ec89421e4a63f0e3a4ca1ecf852cc6d2bf611f126f275728e017d";
    HANDJET = "Handjet", at::GOOGLE, "handjet/Handjet%5BELGR%2CELSH%2Cwght%5D.ttf",
        283_912, "9262749e8bb0b73ebcae0e20428689c3c59576eebeb6c4e1020300d2d41bdf4d";
    ROOYIN = "Rooyin", at::ROOYIN, "RooyinFree-Regular.ttf",
        56_476, "d983b95fd9f7492a1f51fc8e07fa9466928febffbd449db1528e8fbb704c2c9c";
    UNIXEL = "Unixel", at::UNIXEL, "unixel-Regular.ttf",
        74_376, "9790977667195b2cfe53f764d90438fd7c1f6542b5c4c0c28f2986ca83eaaa8b";
    MISEKI = "Miseki Bitmap", at::MISEKI, "MisekiBitmap.ttf",
        2_527_964, "f87164d114c98c5abd420bd0048c17710c5362d8a5478686005cd73e155d80e8";
    BOUTIQUE_7 = "Boutique Bitmap 7x7", at::BOUTIQUE_7, "BoutiqueBitmap7x7_1.71.ttf",
        2_496_388, "4448dfd8ff0401b09924522888d3c708bfe1937e8114f0a62abe312018581c31";
    BOUTIQUE_9 = "Boutique Bitmap 9x9", at::BOUTIQUE_9, "BoutiqueBitmap9x9_1.93.ttf",
        2_226_904, "7210391e4252471fbd9b62f65d86f1f7bcdc7f8beb4fc1feeb3ad8b65a0e85e8";
    CUBIC = "Cubic 11", at::CUBIC, "Cubic_11.ttf",
        2_773_732, "0193f5f033612496df6b45ee92ac3b335bc6a5a24ff95da55ca87b33e57dcf62";
    FUSION = "Fusion Pixel", at::FUSION, "fusion-pixel-12px-proportional-zh_hans.otf",
        5_125_076, "2972782f05d7dd5f8414bc0215f69c181561172286b1f9823b5c279d9e5e6674";
    // Korean.
    PRETENDARD = "Pretendard", at::PRETENDARD, "PretendardVariable.ttf",
        6_739_336, "3090ccde0442bb347aa7685d9ba8b17436a60682df6e8f92a9a670de14056e22";
    DO_HYEON = "Do Hyeon", at::GOOGLE, "dohyeon/DoHyeon-Regular.ttf",
        879_764, "35644be7f28e0a68a447b1f7af351dcde5674b870f24f7b5f43e26d00b4ab653";
    JUA = "Jua", at::GOOGLE, "jua/Jua-Regular.ttf",
        2_119_352, "769677aef240bfc3b9965f2b50748075bff885e6c6992fc591a3fb268279f898";
    NANUM_MYEONGJO = "Nanum Myeongjo", at::GOOGLE, "nanummyeongjo/NanumMyeongjo-Regular.ttf",
        3_058_408, "7ed9e8653a8ed04285d51dc343ffea6eb3d9c73afc27383ea8929ee4ffd03205";
    NANUM_MYEONGJO_BOLD = "Nanum Myeongjo", at::GOOGLE, "nanummyeongjo/NanumMyeongjo-Bold.ttf",
        3_074_720, "bc9ed8e60d93fe6db054b8fb988481b625f2eef8cb2317ad0e9834681b8fe3f3";
    NANUM_PEN = "Nanum Pen Script", at::GOOGLE, "nanumpenscript/NanumPenScript-Regular.ttf",
        3_201_664, "6f0d1ab29c7894010dc88831fb7a0a51edb79136e450344183de5b1a8b52bd43";
    EAST_SEA_DOKDO = "East Sea Dokdo", at::GOOGLE, "eastseadokdo/EastSeaDokdo-Regular.ttf",
        3_178_684, "8cebb39d375134fdbcedef9bf4ec4f6c3f02c39ed0aacd6e83f7a0f435e593b2";
    // Japanese.
    M_PLUS = "M PLUS 1", at::GOOGLE, "mplus1/MPLUS1%5Bwght%5D.ttf",
        4_196_856, "32dab296a06c3e87841ecd2bc9912434a964ad541e22ea19f764969dae93fced";
    LUBRIFONT_JP = "WDXL Lubrifont JP N", at::GOOGLE, "wdxllubrifontjpn/WDXLLubrifontJPN-Regular.ttf",
        10_344_400, "f7a95e761a2d2c2ee6a90f8536e42ea9e50bae8840695f01704986e2bce34869";
    ZEN_MARU = "Zen Maru Gothic", at::GOOGLE, "zenmarugothic/ZenMaruGothic-Regular.ttf",
        3_832_756, "a0c0b53543e0993ae2225e629c833f3d51495ad31720694ff112ce4ce11111ef";
    ZEN_MARU_BOLD = "Zen Maru Gothic", at::GOOGLE, "zenmarugothic/ZenMaruGothic-Bold.ttf",
        3_779_008, "fe24426b9c8b5523a0146a8235c8674eccf0493af354a53ec895c3596d9eb745";
    KAISEI = "Kaisei Tokumin", at::GOOGLE, "kaiseitokumin/KaiseiTokumin-Regular.ttf",
        4_581_732, "3fbdbec539369aed11bb1fa0cdda1d19ea246e795107357383dfa561848a427d";
    KAISEI_BOLD = "Kaisei Tokumin", at::GOOGLE, "kaiseitokumin/KaiseiTokumin-Bold.ttf",
        4_366_200, "4540f6b5c32724acc9c4ba77692195078de43a4ee762d436e39d32fa8d1a73c9";
    ZEN_KURENAIDO = "Zen Kurenaido", at::GOOGLE, "zenkurenaido/ZenKurenaido-Regular.ttf",
        4_303_112, "58b8d930d9fc10c8a5810c085bae378dacb98d0779073ee6d53d919f19ee6a4f";
    POTTA = "Potta One", at::GOOGLE, "pottaone/PottaOne-Regular.ttf",
        4_918_516, "bde843868b56e429e1c863da2efa76df533162b226d990efcb96d533b0ca2a93";
    MOCHIY = "Mochiy Pop One", at::GOOGLE, "mochiypopone/MochiyPopOne-Regular.ttf",
        5_163_948, "9e009430e1316c271a5f34759c6b65fc343c4e806f193042528887e7235a92c6";
    // Simplified Chinese.
    NOTO_SC = "Noto Sans SC", at::GOOGLE, "notosanssc/NotoSansSC%5Bwght%5D.ttf",
        17_772_300, "a3041811a78c361b1de50f953c805e0244951c21c5bd412f7232ef0d899af0da";
    LUBRIFONT_SC = "WDXL Lubrifont SC", at::GOOGLE, "wdxllubrifontsc/WDXLLubrifontSC-Regular.ttf",
        10_344_488, "0134ed261d56aab8fa1860df677858c5d0d3ca899b2aa5430581c458a752e914";
    KUAI_LE = "ZCOOL KuaiLe", at::GOOGLE, "zcoolkuaile/ZCOOLKuaiLe-Regular.ttf",
        1_514_968, "812a6fc1fe54b6d73a419245c32dfeba8aa33104d5be90d1cf6af082007cb71d";
    NOTO_SERIF_SC = "Noto Serif SC", at::NOTO_CJK, "SC/NotoSerifSC-Bold.otf",
        12_094_336, "24693d48bdb9152f0a06b02af625638a1097abd6de4010ebba027f6e82710527";
    LONG_CANG = "Long Cang", at::GOOGLE, "longcang/LongCang-Regular.ttf",
        5_162_508, "e5bf2c3f24ef2327c6f136d8f73e2f9dfdf44896fdbeb35a9515f44777bb91bc";
    MA_SHAN_ZHENG = "Ma Shan Zheng", at::GOOGLE, "mashanzheng/MaShanZheng-Regular.ttf",
        5_857_936, "6d2546bb189c732a8ca29af9e22457b152387d158aa459e4ac2ce1e51788b7fb";
    // Traditional Chinese.
    NOTO_TC = "Noto Sans TC", at::GOOGLE, "notosanstc/NotoSansTC%5Bwght%5D.ttf",
        11_941_968, "864727d210d54f2537bbe23b3a839436c3992af72de9322af5270897246bd44f";
    LUBRIFONT_TC = "WDXL Lubrifont TC", at::GOOGLE, "wdxllubrifonttc/WDXLLubrifontTC-Regular.ttf",
        10_345_168, "acae31588d34ba66a51a6271209bdcbb6105962f0f77a74729e69e3938f96775";
    HUNINN = "Huninn", at::GOOGLE, "huninn/Huninn-Regular.ttf",
        4_683_972, "1bd770a5ffc0c06723b567686f8b5db5abf9ab54227f3bbc4e6fd648f4698805";
    NOTO_SERIF_TC = "Noto Serif TC", at::NOTO_CJK, "TC/NotoSerifTC-Bold.otf",
        8_253_304, "3ca2b3294ec84b795d0a45695e78e3612a44dce50f9fc776cd40206340a5768d";
    IANSUI = "Iansui", at::GOOGLE, "iansui/Iansui-Regular.ttf",
        9_420_560, "6e6340d80d618a42b48ade9370c34fa37a8210750c6fbc8efe65f23716538a2b";
    MARKER_GOTHIC = "LXGW Marker Gothic", at::GOOGLE, "lxgwmarkergothic/LXGWMarkerGothic-Regular.ttf",
        3_187_360, "e6a55cfd5f18dc393f92670a164397a69242cb4eabe1d3feb5dc22fc4947a8ba";
    // Latin, Cyrillic and Greek.
    SOURCE_SANS = "Source Sans 3", at::GOOGLE, "sourcesans3/SourceSans3%5Bwght%5D.ttf",
        646_340, "042fe2cc0b933e328410d7acbd0aa6a1873dca5aef81875f4bc214b08825c7b9";
    OSWALD = "Oswald", at::GOOGLE, "oswald/Oswald%5Bwght%5D.ttf",
        172_088, "5b38c246e255a12f5712d640d56bcced0472466fc68983d2d0410ec0457c2817";
    BALOO = "Baloo 2", at::GOOGLE, "baloo2/Baloo2%5Bwght%5D.ttf",
        683_200, "d47a6852548059b1db49a1319d06d499d546c3fa2237cf9eee9c43c8abb025c2";
    ALEGREYA = "Alegreya", at::GOOGLE, "alegreya/Alegreya%5Bwght%5D.ttf",
        425_288, "ba5564634b93a8f8ba57b48cd4f1ae7417d2b4656fbac779028679b00de3cf12";
    GRENZE_GOTISCH = "Grenze Gotisch", at::GOOGLE, "grenzegotisch/GrenzeGotisch%5Bwght%5D.ttf",
        193_492, "701b299d8dc002a2b4bea2ff0f1272c0e4081a2835914354804565c410d0c637";
    CAVEAT = "Caveat", at::GOOGLE, "caveat/Caveat%5Bwght%5D.ttf",
        403_648, "0bdb6b660482d31531b3945849fba5916b3ef8695da7024a9e6b9ee3c4157988";
    CAVEAT_BRUSH = "Caveat Brush", at::GOOGLE, "caveatbrush/CaveatBrush-Regular.ttf",
        295_568, "e565bd7bffd895ca64f8d1cb77c816b9b38d9c010246386a07c9648592f6f282";
    BUNGEE = "Bungee", at::GOOGLE, "bungee/Bungee-Regular.ttf",
        118_996, "c4f5361ce120af3e6b9156d0bf379fa19cda2ea0cd18ac01fd99596c6bf66e3f";
    PATRICK_HAND = "Patrick Hand", at::GOOGLE, "patrickhand/PatrickHand-Regular.ttf",
        214_772, "0f173b3e6cb6d1af25babf7f0057c5ac4ee11f9992b0469bb817e967ef4ad0fc";
    SEDGWICK_AVE = "Sedgwick Ave Display", at::GOOGLE, "sedgwickavedisplay/SedgwickAveDisplay-Regular.ttf",
        140_148, "3b9c295a146bafb93c8a12c1dde38a2fe47512777daf1458825e291752469a38";
    NUNITO = "Nunito", at::GOOGLE, "nunito/Nunito%5Bwght%5D.ttf",
        276_932, "bb55a5ca5c2042335b3991af27c4d0705d0ef41cac6164ac737fd8f2a1e85207";
    MONOMAKH = "Monomakh", at::GOOGLE, "monomakh/Monomakh-Regular.ttf",
        230_236, "c0d38d79252b758a61adb31101f202450ff11305a675481525ecdcc294b800bf";
    LOBSTER = "Lobster", at::GOOGLE, "lobster/Lobster-Regular.ttf",
        406_076, "d6568e697fd50cedc0be04d8aae4127fe95add607e7bff954ca88604be80c205";
    RUSSO = "Russo One", at::GOOGLE, "russoone/RussoOne-Regular.ttf",
        39_124, "bc0abcc660bd8b7ad3000ecb2898a27c58a29a50f7ec81652fa12e75148d09df";
    RUBIK_MONO = "Rubik Mono One", at::GOOGLE, "rubikmonoone/RubikMonoOne-Regular.ttf",
        141_088, "b22624b6a36e543e942106edfccd198c50b57b65b924bfe02a6f0a5699429e6b";
    ROBOTO_CONDENSED = "Roboto Condensed", at::GOOGLE, "robotocondensed/RobotoCondensed%5Bwght%5D.ttf",
        371_616, "dace262afcee68a5276f200d8026c57221735c0118ab5fda8c2c0d3dc409a8d0";
    COMFORTAA = "Comfortaa", at::GOOGLE, "comfortaa/Comfortaa%5Bwght%5D.ttf",
        201_756, "0fc3f45dc48b614db9c39181502544b37217ecbf8bee2fb35886992bc96c5bd3";
    MYNERVE = "Mynerve", at::GOOGLE, "mynerve/Mynerve-Regular.ttf",
        279_224, "1844706b0020e74f1cc38810266f8c45741bd0d9b7beeb05a584caee11dbc63e";
    MANSALVA = "Mansalva", at::GOOGLE, "mansalva/Mansalva-Regular.ttf",
        355_776, "613ca294f0a364fd282a06d5e8a65db5d8f2bb8b834f8b21437a53cf70dafb8a";
    DELA_GOTHIC = "Dela Gothic One", at::GOOGLE, "delagothicone/DelaGothicOne-Regular.ttf",
        2_508_848, "4ff87a0965f1b0505e5a2c58424bc6ad3cff27e56a82f21c2fc9d6b0e3857ee2";
    // Thai.
    NOTO_THAI = "Noto Sans Thai", at::GOOGLE, "notosansthai/NotoSansThai%5Bwdth%2Cwght%5D.ttf",
        218_652, "5a1c559bb539583c8a1fd99d1c5b9491e5e14478c9cd2bd0970d5c3096cc9ef8";
    MITR = "Mitr", at::GOOGLE, "mitr/Mitr-Regular.ttf",
        222_416, "3763923ca8d860f9c06f483f663cd3d8d94e9ed8c2f35a7ce35bb6b13e1219fd";
    MITR_BOLD = "Mitr", at::GOOGLE, "mitr/Mitr-Bold.ttf",
        224_432, "92349c05cd6a35549d0fb3e9b0d7d73059717e212cbda182ee28e5917150bc34";
    NOTO_SERIF_THAI = "Noto Serif Thai", at::GOOGLE, "notoserifthai/NotoSerifThai%5Bwdth%2Cwght%5D.ttf",
        292_188, "34a7ad11647c845303aabdde639059806c56b84719e5d2ceb28eb038711bdf53";
    MALI = "Mali", at::GOOGLE, "mali/Mali-Regular.ttf",
        112_756, "e3212f0f9be130743d32a4f174b7d79628daa5db0d72ca4c63c799ae465597bb";
    MALI_BOLD = "Mali", at::GOOGLE, "mali/Mali-Bold.ttf",
        112_176, "3e2f421036c3f91eb5ef34650a5cd2116c737a542147769437a9856a455d4462";
    PATTAYA = "Pattaya", at::GOOGLE, "pattaya/Pattaya-Regular.ttf",
        420_092, "02b77f7f5b52e718a91230c8ea153bfe746e1d748dabded4e41d7e6765fa9889";
    KANIT = "Kanit", at::GOOGLE, "kanit/Kanit-ExtraBold.ttf",
        177_836, "70082870d1f5bb6ae9faa708572b2c36de3c076caae187edae753f709d0de984";
    // Arabic and Persian.
    CAIRO = "Cairo", at::GOOGLE, "cairo/Cairo%5Bslnt%2Cwght%5D.ttf",
        599_548, "667c987182391c91f4e57a2f455b1794fb5e3ee6ca4ef3383e86bb690fa9c964";
    BALOO_BHAIJAAN = "Baloo Bhaijaan 2", at::GOOGLE, "baloobhaijaan2/BalooBhaijaan2%5Bwght%5D.ttf",
        285_508, "3e9f07fbc796c0ddcb3e6e0aa26f9c86741d9f5b7f5cb72f4ed3c06e55a19336";
    NOTO_NASKH = "Noto Naskh Arabic", at::GOOGLE, "notonaskharabic/NotoNaskhArabic%5Bwght%5D.ttf",
        307_592, "67b5a525a661b607971fbd3f96a81b89d3a768e74534fca84f18ac97e6fab72f";
    REEM_KUFI = "Reem Kufi", at::GOOGLE, "reemkufi/ReemKufi%5Bwght%5D.ttf",
        127_152, "33ead1986cd48c138c4d906c9e5a6341877268461f97623409a2014de1cd4aa4";
    PLAYPEN_ARABIC = "Playpen Sans Arabic", at::GOOGLE, "playpensansarabic/PlaypenSansArabic%5Bwght%5D.ttf",
        758_132, "31122f11b6aa8a36a283f95797663a575afffbe2d52b69e496f3a2440942a226";
    RAKKAS = "Rakkas", at::GOOGLE, "rakkas/Rakkas-Regular.ttf",
        146_824, "54278882e4774c14d50c3b555f127d0fe586366d5b787316ebbcbd8108829e60";
    LALEZAR = "Lalezar", at::GOOGLE, "lalezar/Lalezar-Regular.ttf",
        290_016, "7b80807bc831f141de0f7dcf6816412bf0c548968d548c5156ca388733390ea9";
    // Hebrew.
    HEEBO = "Heebo", at::GOOGLE, "heebo/Heebo%5Bwght%5D.ttf",
        122_012, "18f930b583fa8fe6b40b2f8263b7ac6afbac07adc91a12467874e7467d3ace30";
    KARANTINA = "Karantina", at::GOOGLE, "karantina/Karantina-Regular.ttf",
        51_480, "a1ef8ee51724f0182f07d060b63047540a0bca96db10d33fa6a0b539f99019bf";
    KARANTINA_BOLD = "Karantina", at::GOOGLE, "karantina/Karantina-Bold.ttf",
        48_868, "fc099ee72a843fb5b4d574abd099e047eec4cf476a1a2c65fe520e1cdcc897be";
    FREDOKA = "Fredoka", at::GOOGLE, "fredoka/Fredoka%5Bwdth%2Cwght%5D.ttf",
        159_184, "2ba02e68b152868aef9ba28e24b3648c7d457fe6f25c761f2c2c53fb61a73fc8";
    FRANK_RUHL = "Frank Ruhl Libre", at::GOOGLE, "frankruhllibre/FrankRuhlLibre%5Bwght%5D.ttf",
        178_468, "f9bf26966681037aae894b031bd0dcf2c1bfdfa128dd0640cf276fe62a338a43";
    PLAYPEN_HEBREW = "Playpen Sans Hebrew", at::GOOGLE, "playpensanshebrew/PlaypenSansHebrew%5Bwght%5D.ttf",
        648_604, "0ec8a95033c5a01e1799c60b49ab76d9922a68f715a081fc1f5587e4d2bb5b69";
    GVERET_LEVIN = "Gveret Levin", at::GOOGLE, "gveretlevin/GveretLevin-Regular.ttf",
        59_788, "05c443395d48b97f43469da4fb08772a4c612fda306348577dbc40a1267912b1";
    SECULAR = "Secular One", at::GOOGLE, "secularone/SecularOne-Regular.ttf",
        83_916, "2f45092a521db5042887941edfef73178ed7c5ba7fdfc5b6f581d44aab7b0234";
    // Others.
    NOTO = "Noto Sans", at::GOOGLE, "notosans/NotoSans%5Bwdth%2Cwght%5D.ttf",
        2_049_096, "bfb7bb691513f12e734dc346c03a03f784912432d7e3fa8e56efcf906fe86b3d";
    NOTO_ARMENIAN = "Noto Sans Armenian", at::GOOGLE, "notosansarmenian/NotoSansArmenian%5Bwdth%2Cwght%5D.ttf",
        221_936, "0870908d8318435a5daf1cd280ae15063f990cd9ad60f3e94c734ce9e1ffef71";
    NOTO_GEORGIAN = "Noto Sans Georgian", at::GOOGLE, "notosansgeorgian/NotoSansGeorgian%5Bwdth%2Cwght%5D.ttf",
        231_988, "dc591156f36842d38996c4a7a17fee9bb58e45da3e2cac7a31b7d33de700adb9";
    NOTO_TAMIL = "Noto Sans Tamil", at::GOOGLE, "notosanstamil/NotoSansTamil%5Bwdth%2Cwght%5D.ttf",
        340_668, "aa3a9b321f4b0bb2c40203ffbde9af89713227866e0e13f76e5b9eeea727cf88";
    NOTO_KANNADA = "Noto Sans Kannada", at::GOOGLE, "notosanskannada/NotoSansKannada%5Bwdth%2Cwght%5D.ttf",
        641_372, "cca4f3b3a8cb12fb261f1b43baf5d2f7f59d90fe123d41f0065ed3a183997ec9";
}

/// What a face has.
enum Set {
    One(Font),
    /// One for regular lettering and one for bold.
    Two(Font, Font),
    /// Nothing of its own; the face closest to it.
    Like(Face),
}

/// The fonts of a language.
pub struct Catalogue {
    /// Fonts of squares from small to large, each with the size at which its
    /// squares are pixels.
    pixel: &'static [(f32, Font)],
    sans: Set,
    condensed: Set,
    rounded: Set,
    serif: Set,
    blackletter: Set,
    hand: Set,
    brush: Set,
    block: Set,
}

const GALMURI: [(f32, Font); 4] = [
    (8.0, GALMURI_7),
    (10.0, GALMURI_9),
    (12.0, GALMURI_11),
    (15.0, GALMURI_14),
];

/// Do Hyeon, Jua and East Sea Dokdo have the 2,350 syllables in everyday use
/// and few others; the rest come from Pretendard behind them.
const KOREAN: Catalogue = Catalogue {
    pixel: &GALMURI,
    sans: One(PRETENDARD),
    condensed: One(DO_HYEON),
    rounded: One(JUA),
    serif: Two(NANUM_MYEONGJO, NANUM_MYEONGJO_BOLD),
    blackletter: Like(Face::Serif),
    hand: One(NANUM_PEN),
    brush: One(EAST_SEA_DOKDO),
    block: One(DO_HYEON),
};

const JAPANESE: Catalogue = Catalogue {
    pixel: &GALMURI,
    sans: One(M_PLUS),
    condensed: One(LUBRIFONT_JP),
    rounded: Two(ZEN_MARU, ZEN_MARU_BOLD),
    serif: Two(KAISEI, KAISEI_BOLD),
    blackletter: Like(Face::Serif),
    hand: One(ZEN_KURENAIDO),
    brush: One(POTTA),
    block: One(MOCHIY),
};

// The thin strokes of a lighter Noto Serif are lost at the size of a sign, so
// both ways to write Chinese only have the bold one.
const SIMPLIFIED: Catalogue = Catalogue {
    pixel: &[
        (8.0, MISEKI),
        (10.0, BOUTIQUE_9),
        (12.0, FUSION),
        (16.0, UNIFONT),
    ],
    sans: One(NOTO_SC),
    condensed: One(LUBRIFONT_SC),
    rounded: One(KUAI_LE),
    serif: One(NOTO_SERIF_SC),
    blackletter: Like(Face::Serif),
    hand: One(LONG_CANG),
    brush: One(MA_SHAN_ZHENG),
    block: One(KUAI_LE),
};

const TRADITIONAL: Catalogue = Catalogue {
    pixel: &[
        (8.0, BOUTIQUE_7),
        (10.0, BOUTIQUE_9),
        (12.0, CUBIC),
        (16.0, UNIFONT),
    ],
    sans: One(NOTO_TC),
    condensed: One(LUBRIFONT_TC),
    rounded: One(HUNINN),
    serif: One(NOTO_SERIF_TC),
    blackletter: Like(Face::Serif),
    hand: One(IANSUI),
    brush: One(MARKER_GOTHIC),
    block: Like(Face::Sans),
};

const LATIN: Catalogue = Catalogue {
    pixel: &GALMURI,
    sans: One(SOURCE_SANS),
    condensed: One(OSWALD),
    rounded: One(BALOO),
    serif: One(ALEGREYA),
    blackletter: One(GRENZE_GOTISCH),
    hand: One(CAVEAT),
    brush: One(CAVEAT_BRUSH),
    block: One(BUNGEE),
};

/// For the languages with letters Galmuri14 lacks.
const FURTHER_LATIN: Catalogue = Catalogue {
    pixel: &[
        (8.0, GALMURI_7),
        (10.0, GALMURI_9),
        (12.0, GALMURI_11),
        (16.0, UNIFONT),
    ],
    ..LATIN
};

const VIETNAMESE: Catalogue = Catalogue {
    hand: One(PATRICK_HAND),
    brush: One(SEDGWICK_AVE),
    ..FURTHER_LATIN
};

const CYRILLIC: Catalogue = Catalogue {
    pixel: &[
        (8.0, PRESS_START),
        (10.0, GALMURI_9),
        (12.0, GALMURI_11),
        (16.0, UNIFONT),
    ],
    rounded: One(NUNITO),
    blackletter: One(MONOMAKH),
    brush: One(LOBSTER),
    block: One(RUSSO),
    ..LATIN
};

/// For the languages with letters Russian and its neighbours don't have.
const FURTHER_CYRILLIC: Catalogue = Catalogue {
    pixel: &[(8.0, PRESS_START), (16.0, UNIFONT)],
    blackletter: Like(Face::Serif),
    block: One(RUBIK_MONO),
    ..CYRILLIC
};

const GREEK: Catalogue = Catalogue {
    condensed: One(ROBOTO_CONDENSED),
    rounded: One(COMFORTAA),
    blackletter: Like(Face::Serif),
    hand: One(MYNERVE),
    brush: One(MANSALVA),
    block: One(DELA_GOTHIC),
    ..CYRILLIC
};

const THAI: Catalogue = Catalogue {
    pixel: &[(16.0, UNIFONT)],
    sans: One(NOTO_THAI),
    condensed: Like(Face::Sans),
    rounded: Two(MITR, MITR_BOLD),
    serif: One(NOTO_SERIF_THAI),
    blackletter: Like(Face::Serif),
    hand: Two(MALI, MALI_BOLD),
    brush: One(PATTAYA),
    block: One(KANIT),
};

const ARABIC: Catalogue = Catalogue {
    pixel: &[(10.0, ROOYIN), (12.5, UNIXEL), (17.0, HANDJET)],
    sans: One(CAIRO),
    condensed: Like(Face::Sans),
    rounded: One(BALOO_BHAIJAAN),
    serif: One(NOTO_NASKH),
    // What Kufic is to Arabic is what blackletter is to Latin.
    blackletter: One(REEM_KUFI),
    hand: One(PLAYPEN_ARABIC),
    brush: One(RAKKAS),
    block: One(LALEZAR),
};

const HEBREW: Catalogue = Catalogue {
    pixel: &[(17.0, HANDJET)],
    sans: One(HEEBO),
    condensed: Two(KARANTINA, KARANTINA_BOLD),
    rounded: One(FREDOKA),
    serif: One(FRANK_RUHL),
    blackletter: Like(Face::Serif),
    hand: One(PLAYPEN_HEBREW),
    brush: One(GVERET_LEVIN),
    block: One(SECULAR),
};

/// One font for every face, for any other language.
const OTHER: Catalogue = Catalogue {
    pixel: &[(16.0, UNIFONT)],
    sans: One(NOTO),
    condensed: Like(Face::Sans),
    rounded: Like(Face::Sans),
    serif: Like(Face::Sans),
    blackletter: Like(Face::Sans),
    hand: Like(Face::Sans),
    brush: Like(Face::Sans),
    block: Like(Face::Sans),
};

// Unifont doesn't join the letters of Indian scripts.
const HINDI: Catalogue = Catalogue {
    pixel: &[],
    ..OTHER
};

const TAMIL: Catalogue = Catalogue {
    sans: One(NOTO_TAMIL),
    ..HINDI
};

const KANNADA: Catalogue = Catalogue {
    sans: One(NOTO_KANNADA),
    ..HINDI
};

const ARMENIAN: Catalogue = Catalogue {
    pixel: &[(17.0, HANDJET)],
    sans: One(NOTO_ARMENIAN),
    ..OTHER
};

const GEORGIAN: Catalogue = Catalogue {
    sans: One(NOTO_GEORGIAN),
    ..OTHER
};

impl Catalogue {
    /// The fonts for the language of a Minecraft locale.
    pub fn of(locale: &str) -> &'static Self {
        let locale = locale.to_ascii_lowercase();
        match locale.split('_').next().unwrap_or_default() {
            "ko" => &KOREAN,
            "ja" => &JAPANESE,
            "zh" if locale == "zh_cn" => &SIMPLIFIED,
            "zh" | "lzh" => &TRADITIONAL,
            "sr" if locale == "sr_sp" => &CYRILLIC,
            "ru" | "uk" | "be" | "bg" | "mk" => &CYRILLIC,
            "kk" | "ba" | "tt" | "cv" | "mn" | "rpr" => &FURTHER_CYRILLIC,
            "el" => &GREEK,
            "th" => &THAI,
            "ar" | "fa" => &ARABIC,
            "he" | "yi" => &HEBREW,
            "hi" => &HINDI,
            "ta" => &TAMIL,
            "kn" => &KANNADA,
            "hy" => &ARMENIAN,
            "ka" => &GEORGIAN,
            "vi" => &VIETNAMESE,
            "az" | "cy" | "ro" | "uz" => &FURTHER_LATIN,
            "af" | "bs" | "ca" | "cs" | "da" | "de" | "en" | "eo" | "es" | "et" | "eu" | "fi"
            | "fil" | "fr" | "ga" | "gl" | "hr" | "hu" | "id" | "is" | "it" | "la" | "lt"
            | "lv" | "ms" | "mt" | "nb" | "nl" | "nn" | "no" | "pl" | "pt" | "sk" | "sl" | "sq"
            | "sr" | "sv" | "tr" => &LATIN,
            _ => &OTHER,
        }
    }

    /// Every font lettering of a look can need, its own first: each with the
    /// face it is for, and the size to set it in when its squares are to be
    /// pixels.
    pub fn fonts(
        &'static self,
        look: Look,
    ) -> impl Iterator<Item = (&'static Font, Face, Option<f32>)> {
        let squares = match look {
            Look { coarse: false, .. } => &[],
            Look {
                face: Face::Pixel, ..
            } => self.pixel,
            _ => self.small(),
        };
        let squares = squares
            .iter()
            .map(|(size, font)| (font, Face::Pixel, Some(*size)));
        // What somebody took for squares may turn out to be only fat, and the
        // sans stands behind every other font, for letters it lacks.
        let fat = (look.face == Face::Pixel).then(|| self.smooth(Face::Block, look.weight));
        let fat = fat.filter(|(face, _)| *face == Face::Block);
        [look.face, Face::Sans]
            .map(|face| self.smooth(face, look.weight))
            .into_iter()
            .chain(fat)
            .map(|(face, font)| (font, face, None))
            .chain(squares)
    }

    /// The fonts of squares for small lettering. What is as high as a larger
    /// one stays smooth.
    fn small(&self) -> &'static [(f32, Font)] {
        let small = self.pixel.iter().take_while(|(size, _)| *size < 13.0);
        &self.pixel[..small.count().max(1).min(self.pixel.len())]
    }

    /// The font for smooth lettering, and the face it is made for.
    pub fn smooth(&'static self, face: Face, weight: Weight) -> (Face, &'static Font) {
        let set = match face {
            Face::Pixel => match self.pixel.last() {
                Some((_, font)) => return (face, font),
                None => &Like(Face::Sans),
            },
            Face::Sans => &self.sans,
            Face::Condensed => &self.condensed,
            Face::Rounded => &self.rounded,
            Face::Serif => &self.serif,
            Face::Blackletter => &self.blackletter,
            Face::Hand => &self.hand,
            Face::Brush => &self.brush,
            Face::Block => &self.block,
        };
        match set {
            One(font) => (face, font),
            Two(font, _) if weight == Weight::Regular => (face, font),
            Two(_, font) => (face, font),
            Like(closest) => self.smooth(*closest, weight),
        }
    }
}
