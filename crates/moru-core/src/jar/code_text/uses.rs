//! What the game, the loaders and the libraries everybody uses do with a text
//! they are given: show it, read it as a name, compare it, or give it back.
//!
//! The game's methods have three names each, by the loader a mod is for: the
//! ones Forge gives (`func_…` up to 1.16, `m_…` after it), Fabric's
//! (`method_…`) and Mojang's own, which NeoForge and everybody from 26.1 on
//! use. The first two are unique in the whole game; Mojang's need the class.

use std::collections::HashMap;
use std::sync::LazyLock;

/// Everything that can become of a text, one bit each: it can meet several.
pub type Uses = u8;
/// Somebody playing reads it.
pub const SHOWN: Uses = 1;
/// It is among the lines of F3.
pub const DEBUG: Uses = 1 << 1;
/// It explains a setting in its file.
pub const SETTING: Uses = 1 << 2;
/// The game looks it up in its language files, and shows it as it is when
/// there is nothing for it.
pub const KEY: Uses = 1 << 3;
/// A program reads it: the name of a command, an ID, a file, a save.
pub const READ: Uses = 1 << 4;
/// It is told apart from another text.
pub const COMPARED: Uses = 1 << 5;
/// Values are put where it has `%s`.
pub const FORMAT: Uses = 1 << 6;

/// What a call does with the texts it gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// It uses the first text so, the second so, and all further ones as the
    /// last.
    Uses(&'static [Uses]),
    /// The same, and it gives a component that says them.
    Component(&'static [Uses]),
    /// Shows what it is given behind what it is called on, and gives that.
    Append,
    /// Gives what it is called on.
    Itself,
    /// What goes in comes out: `trim`, `List.of`, `Optional.map`.
    Through,
    /// It goes into what it is called on, and that comes back.
    Into,
    /// A key and a value for a map.
    Put,
    /// `String.format`: the first text is a frame for the others.
    Format,
    /// What it is called on comes out, with one text in it for another.
    Replace,
    /// Asks something about what it is called on, by another text.
    Asks,
    /// Both are told apart from each other.
    Equals,
    /// Runs the function it is called on.
    Runs,
    /// Gives a list whose lines are used so.
    Lines(Uses),
    /// Uses the texts so, and shows an array of them as one text in lines.
    Cut(&'static [Uses]),
}

const SHOW: Rule = Rule::Uses(&[SHOWN]);
const NAME: Rule = Rule::Uses(&[READ]);

/// By the names Forge and Fabric give.
const BY_ID: &[(&str, Rule)] = &[
    // Component.literal, nullToEmpty, FormattedText.of
    ("m_237113_ method_43470", Rule::Component(&[SHOWN])),
    (
        "func_244388_a m_130674_ method_30163",
        Rule::Component(&[SHOWN]),
    ),
    (
        "func_240652_a_ func_240653_a_ m_130775_ m_130762_ method_29430 method_29431",
        Rule::Component(&[SHOWN]),
    ),
    // translatable, translatableEscape; translatableWithFallback; keybind
    (
        "m_237115_ m_237110_ method_43471 method_43469 method_54159",
        Rule::Component(&[KEY, SHOWN]),
    ),
    (
        "m_264568_ m_264642_ method_48321 method_48322",
        Rule::Component(&[READ, SHOWN]),
    ),
    ("m_237117_ method_43472", Rule::Component(&[READ])),
    ("m_237119_ method_43473", Rule::Component(&[])),
    // MutableComponent.append of a text and of a component, appendText before 1.13
    (
        "func_240702_b_ m_130946_ method_27693 func_150258_a",
        Rule::Append,
    ),
    (
        "func_230529_a_ m_7220_ method_10852 func_150257_a",
        Rule::Append,
    ),
    // setStyle, withStyle, withColor, copy, plainCopy
    (
        "func_230530_a_ m_6270_ method_10862 func_150255_a func_240699_a_ func_240700_a_ func_240701_a_ \
         func_240703_c_ m_130938_ m_130940_ m_130944_ m_130948_ method_27692 method_27694 method_27695 \
         method_27696 method_54663 func_230531_f_ m_6879_ method_27662 func_230532_e_ m_6881_ method_27661 \
         func_150259_f",
        Rule::Itself,
    ),
    // I18n.get, Language.getOrDefault, and what they were before
    (
        "func_135052_a m_118938_ method_4662 func_230503_a_ m_118919_ m_6834_ method_4679 method_48307 \
         func_74838_a func_74837_a func_150826_b",
        Rule::Uses(&[KEY, SHOWN]),
    ),
    (
        "func_188566_a m_118936_ method_4663 func_230506_b_ m_6722_ method_4678 func_94522_b",
        NAME,
    ),
    // Font.draw, drawShadow, drawInBatch
    (
        "func_238421_b_ m_92883_ method_1729 func_238405_a_ func_238406_a_ m_92750_ m_92756_ method_1720 \
         method_29342 func_228079_a_ func_238411_a_ m_271703_ m_272078_ m_92811_ m_92822_ method_27521 \
         method_27522",
        SHOW,
    ),
    // GuiGraphics.drawString, drawCenteredString, renderItemDecorations and what they were before
    (
        "func_238471_a_ m_280137_ m_93208_ method_25300 func_238476_c_ m_280056_ m_280488_ m_93236_ \
         method_25303 method_51433 m_280302_ method_51432 func_180453_a m_115174_ m_274364_ method_4022",
        SHOW,
    ),
    // The same before 1.13: FontRenderer, Gui, GuiScreen, GuiLabel
    (
        "func_78276_b func_175065_a func_175063_a func_78261_a func_85187_a func_78279_b func_73731_b \
         func_73732_a func_146279_a func_146283_a func_175202_a",
        SHOW,
    ),
    // GuiIngame's messages, a loading screen's, names given to an entity or a stack
    (
        "func_110326_a func_73833_a func_175178_a func_73719_c func_73720_a func_73721_b func_151001_c \
         func_96094_a func_94058_c",
        SHOW,
    ),
    // StringSplitter.splitLines, FormattedCharSequence.forward and backward: what the font is given to draw
    (
        "func_238365_g_ m_92432_ method_27498 func_242239_a m_13714_ method_30747 m_144717_ method_34908 \
         m_144723_ method_34910 func_242246_b m_13740_ method_30754",
        SHOW,
    ),
    // Before 1.13: Potion.setPotionName, ItemStack.setTranslatableName, a command that says what it did
    (
        "func_76390_b func_190924_f func_152373_a func_152374_a",
        Rule::Uses(&[KEY, SHOWN]),
    ),
    // EditBox.setSuggestion shows, setValue and insertText are somebody's to change
    ("func_195612_c m_94167_ method_1887", SHOW),
    (
        "func_146180_a m_94144_ method_1852 func_146191_b m_94164_ method_1867",
        NAME,
    ),
    // Font.plainSubstrByWidth, bidirectionalShaping, ChatFormatting.stripFormatting
    (
        "func_238412_a_ func_238413_a_ m_92834_ m_92837_ method_27523 method_27524 func_78269_a func_78262_a \
         func_238361_b_ m_92410_ method_27494 func_238364_c_ m_92423_ method_27497 func_147647_b m_92801_ method_1721 func_110646_a m_126649_ \
         method_539 func_78271_c",
        Rule::Through,
    ),
    // listFormattedStringToWidth
    ("func_78271_c", Rule::Through),
    // Component.Serializer.fromJson
    (
        "func_240643_a_ m_130701_ method_10877 func_240644_b_ m_130714_ method_10873 func_150699_a",
        NAME,
    ),
    // Names: commands and what runs them, what players say, block states, saves, packets, keys, settings
    (
        "func_197057_a m_82127_ method_9247 func_197056_a m_82129_ method_9244 func_197059_a m_242674_ \
         m_82117_ method_9249 m_230957_ method_44252 func_231159_b_ func_231161_c_ m_96612_ m_96615_ \
         method_25425 method_25427 func_71165_d m_108739_ method_3142 m_241797_ method_44056 m_242614_ \
         method_44099 m_234148_ method_44098 m_240966_ m_246175_ method_44097 method_45729 m_241110_ \
         m_246623_ method_43787 method_45730 m_246979_ method_45731",
        NAME,
    ),
    (
        "func_177716_a m_61465_ method_11825 func_229705_a_ m_129297_ method_23256 func_180714_a \
         func_211400_a m_130070_ m_130072_ method_10788 method_10814 func_234903_a_ m_46189_ method_8359",
        NAME,
    ),
];

static IDS: LazyLock<HashMap<&'static str, Rule>> = LazyLock::new(|| {
    let ids = BY_ID.iter();
    ids.flat_map(|(names, rule)| names.split_whitespace().map(move |name| (name, *rule)))
        .collect()
});

/// What a call to a method outside the jar does, `None` when that is not
/// known here.
pub fn rule(owner: &str, name: &str, desc: &str) -> Option<Rule> {
    if let Some(rule) = java(owner, name, desc).or_else(|| library(owner, name, desc)) {
        return Some(rule);
    }
    if name.starts_with("func_") || name.starts_with("m_") || name.starts_with("method_") {
        return IDS.get(name).copied();
    }
    if let Some(class) = owner.strip_prefix("net/minecraft/") {
        return game(class, name);
    }
    None
}

/// The game's methods by Mojang's names, and the classes whose names the
/// loaders keep in some version.
fn game(class: &str, name: &str) -> Option<Rule> {
    let simple = class.rsplit(['/', '$']).next().unwrap_or(class);
    Some(match (class, name) {
        // What a text was wrapped in up to 1.18.
        ("class_2585", "<init>") => Rule::Component(&[SHOWN]),
        ("class_2588", "<init>") => Rule::Component(&[KEY, SHOWN]),
        ("class_2960" | "class_2487" | "class_2558" | "class_304" | "class_1322", _) => NAME,
        ("class_128" | "class_129", _) => Rule::Uses(&[]),
        _ => match (simple, name) {
            (
                "TextComponentString"
                | "StringTextComponent"
                | "ChatComponentText"
                | "TextComponent"
                | "LiteralContents",
                "<init>",
            ) => Rule::Component(&[SHOWN]),
            (
                "TextComponentTranslation"
                | "TranslationTextComponent"
                | "ChatComponentTranslation"
                | "TranslatableComponent"
                | "TranslatableContents",
                "<init>",
            ) => Rule::Component(&[KEY, SHOWN]),
            (
                "Component" | "MutableComponent" | "FormattedText",
                "literal" | "nullToEmpty" | "of",
            ) => Rule::Component(&[SHOWN]),
            ("Component" | "MutableComponent", "translatableWithFallback") => {
                Rule::Component(&[READ, SHOWN])
            }
            ("Component" | "MutableComponent", "translatable" | "translatableEscape") => {
                Rule::Component(&[KEY, SHOWN])
            }
            ("Component" | "MutableComponent", "keybind") => Rule::Component(&[READ]),
            ("Component" | "MutableComponent", "empty") => Rule::Component(&[]),
            ("MutableComponent", "append") => Rule::Append,
            (
                "Component" | "MutableComponent",
                "withStyle" | "setStyle" | "withColor" | "copy" | "plainCopy",
            ) => Rule::Itself,
            ("I18n", "get" | "format") | ("Language", "getOrDefault" | "getElement") => {
                Rule::Uses(&[KEY, SHOWN])
            }
            ("I18n", "exists") | ("Language", "has") => NAME,
            // A command that fails says why.
            (
                "CommandException"
                | "WrongUsageException"
                | "SyntaxErrorException"
                | "NumberInvalidException"
                | "PlayerNotFoundException"
                | "EntityNotFoundException",
                "<init>",
            ) => Rule::Uses(&[KEY, SHOWN]),
            ("GuiButton" | "GuiOptionButton" | "GuiLockIconButton", "<init>") => SHOW,
            ("SplashRenderer", "<init>") => SHOW,
            // The name of a biome until 1.12, and of a chest whose third argument tells whether it is a key.
            ("BiomeProperties", "<init>") => SHOW,
            ("InventoryBasic" | "InventoryLargeChest", "<init>") => Rule::Uses(&[KEY, SHOWN]),
            (_, "setSuggestion") => SHOW,
            (
                "Font" | "StringSplitter",
                "plainSubstrByWidth"
                | "bidirectionalShaping"
                | "plainHeadByWidth"
                | "plainTailByWidth",
            )
            | ("ChatFormatting", "stripFormatting") => Rule::Through,
            ("Font" | "StringSplitter", "width" | "stringWidth" | "wordWrapHeight") => {
                Rule::Uses(&[])
            }
            ("StringSplitter", "splitLines")
            | ("FormattedCharSequence", "forward" | "backward") => SHOW,
            (_, "setValue" | "insertText") if simple.ends_with("Box") => NAME,
            _ if class.starts_with("client/gui/")
                && (name.starts_with("draw")
                    || matches!(
                        name,
                        "text" | "centeredText" | "textWithBackdrop" | "itemDecorations"
                    )
                    || name == "renderItemDecorations") =>
            {
                SHOW
            }
            ("DebugScreenDisplayer", "addLine" | "addPriorityLine" | "addToGroup" | "addLines") => {
                Rule::Uses(&[DEBUG])
            }
            (
                "ResourceLocation" | "Identifier" | "ResourceKey" | "TagKey" | "CompoundTag"
                | "CompoundNBT" | "NBTTagCompound" | "StringTag" | "ClickEvent" | "KeyMapping"
                | "KeyBinding" | "AttributeModifier" | "Commands" | "BooleanProperty"
                | "IntegerProperty" | "EnumProperty" | "DirectionProperty" | "PropertyBool"
                | "PropertyInteger" | "PropertyEnum",
                _,
            ) => NAME,
            // Read by whoever gets the report, in English.
            _ if simple.starts_with("CrashReport") || simple == "SystemReport" => Rule::Uses(&[]),
            _ if class.starts_with("nbt/") || class.starts_with("network/FriendlyByteBuf") => NAME,
            _ => return None,
        },
    })
}

fn java(owner: &str, name: &str, desc: &str) -> Option<Rule> {
    let rest = owner.strip_prefix("java/")?;
    Some(match rest {
        "lang/String" | "lang/CharSequence" => match name {
            "equals"
            | "equalsIgnoreCase"
            | "contentEquals"
            | "compareTo"
            | "compareToIgnoreCase"
            | "hashCode" => Rule::Equals,
            "startsWith" | "endsWith" | "contains" | "indexOf" | "lastIndexOf" | "matches"
            | "regionMatches" => Rule::Asks,
            "replace" | "replaceAll" | "replaceFirst" | "split" => Rule::Replace,
            "format" | "formatted" => Rule::Format,
            "getBytes" => NAME,
            // Asks for a number or a character.
            _ if desc.ends_with(['I', 'Z', 'C']) => Rule::Uses(&[]),
            _ => Rule::Through,
        },
        "lang/StringBuilder" | "lang/StringBuffer" | "util/StringJoiner" => match name {
            "<init>" | "append" | "insert" | "add" | "appendCodePoint" | "replace" => Rule::Into,
            "toString" | "substring" | "subSequence" => Rule::Through,
            "delete" | "deleteCharAt" | "reverse" | "setEmptyValue" => Rule::Itself,
            "indexOf" | "lastIndexOf" => Rule::Asks,
            _ => Rule::Uses(&[]),
        },
        "lang/Object" => match name {
            "equals" => Rule::Equals,
            "toString" | "clone" => Rule::Through,
            _ => Rule::Uses(&[]),
        },
        "util/Objects" => match name {
            "equals" | "hash" | "hashCode" => Rule::Equals,
            "requireNonNull" => Rule::Itself,
            _ => Rule::Through,
        },
        // Of no use to anybody but the log.
        "lang/System" | "lang/Thread" => NAME,
        "lang/Throwable" | "util/logging/Logger" | "io/PrintStream" => Rule::Uses(&[]),
        _ if rest.ends_with("Exception") || rest.ends_with("Error") => Rule::Uses(&[]),
        "lang/Runnable" => Rule::Runs,
        _ if rest.starts_with("util/function/") => match name {
            "andThen" | "compose" | "negate" | "and" | "or" | "identity" => Rule::Through,
            _ => Rule::Runs,
        },
        "util/concurrent/Callable" | "util/Comparator" => Rule::Runs,
        _ if rest.starts_with("util/regex/") || rest == "util/ResourceBundle" => NAME,
        _ if rest.starts_with("util/") || rest == "lang/Iterable" || rest == "lang/ThreadLocal" => {
            match name {
                "<init>" | "add" | "addAll" | "addFirst" | "addLast" | "offer" | "push" | "set"
                | "fill" => Rule::Into,
                "put" | "putIfAbsent" | "replace" => Rule::Put,
                "contains" | "containsKey" | "containsValue" | "indexOf" | "remove"
                | "getProperty" => Rule::Asks,
                _ if name.starts_with("compute") || name == "merge" => Rule::Put,
                _ => Rule::Through,
            }
        }
        "text/MessageFormat" => Rule::Format,
        _ if rest.starts_with("text/") => Rule::Through,
        _ if rest.starts_with("awt/") => Rule::Uses(&[]),
        "lang/Enum" if name == "<init>" => Rule::Uses(&[]),
        "lang/Record" => Rule::Uses(&[]),
        _ => NAME,
    })
}

/// Libraries that are in nearly every pack, by names they keep even where a
/// mod has them in its own folder.
fn library(owner: &str, name: &str, desc: &str) -> Option<Rule> {
    if let Some(at) = owner.find("adventure/text/") {
        return Some(match (&owner[at + 15..], name) {
            ("Component", "text") => Rule::Component(&[SHOWN]),
            ("Component", "translatable") => Rule::Component(&[KEY, SHOWN]),
            ("TextComponent$Builder", "content") => Rule::Append,
            (_, "append") => Rule::Append,
            (class, "deserialize")
                if class.starts_with("minimessage/") || class.contains("legacy") =>
            {
                Rule::Component(&[SHOWN])
            }
            (
                _,
                "color" | "decorate" | "decoration" | "style" | "build" | "asComponent"
                | "toBuilder",
            ) => Rule::Itself,
            _ => return None,
        });
    }
    let first = owner.split('/').next().unwrap_or(owner);
    Some(match first {
        "kotlin" | "scala" => match name {
            "areEqual" | "equals" => Rule::Equals,
            _ if owner.starts_with("kotlin/jvm/internal/Intrinsics") && name != "stringPlus" => {
                Rule::Uses(&[])
            }
            "invoke" | "apply"
                if owner.contains("/Function") || owner.starts_with("scala/Function") =>
            {
                Rule::Runs
            }
            "to" if owner.starts_with("kotlin/Tuples") => Rule::Through,
            _ => Rule::Through,
        },
        "it" if owner.starts_with("it/unimi/dsi/fastutil/") => match name {
            "add" | "<init>" | "set" | "push" => Rule::Into,
            "put" => Rule::Put,
            "contains" | "containsKey" => Rule::Asks,
            _ => Rule::Through,
        },
        "imgui" => NAME,
        "com" if owner.starts_with("com/simibubi/create/") && owner.ends_with("/Components") => {
            return game("network/chat/Component", name);
        }
        "mcjty" => return mcjty(owner, name, desc),
        "javax" if owner == "javax/swing/JOptionPane" && name.starts_with("show") => SHOW,
        "org" if owner == "org/lwjgl/util/tinyfd/TinyFileDialogs" => SHOW,
        "org" if owner.starts_with("org/apache/commons/lang") => Rule::Through,
        "org"
            if owner.starts_with("org/slf4j/")
                || owner.starts_with("org/apache/logging/")
                || owner.starts_with("org/apache/commons/logging/") =>
        {
            Rule::Uses(&[])
        }
        "com" if owner.starts_with("com/google/common/") => match name {
            "add" | "addAll" => Rule::Into,
            "put" => Rule::Put,
            "equal" => Rule::Equals,
            _ if owner.starts_with("com/google/common/base/Preconditions") => Rule::Uses(&[]),
            _ => Rule::Through,
        },
        "com" if owner == "com/mojang/brigadier/LiteralMessage" => SHOW,
        "com" if owner.starts_with("com/mojang/logging/") => Rule::Uses(&[]),
        "com" if owner.starts_with("com/mojang/") || owner.starts_with("com/google/gson/") => NAME,
        "cpw" | "net" => return loader(owner, name, desc),
        _ => return None,
    })
}

/// McJtyLib, which RFTools, XNet and their kin make their screens with, and
/// the interfaces by which other mods add to those. The methods of its widgets
/// began with `set` and `add` until 1.12.
fn mcjty(owner: &str, name: &str, desc: &str) -> Option<Rule> {
    let (_, class) = owner.rsplit_once('/')?;
    // Since 1.21 a module gives two functions where it had a name to save by.
    let has_functions = desc.contains("Ljava/util/function/");
    Some(match (class, name) {
        ("ComponentFactory", "literal") => Rule::Component(&[SHOWN]),
        ("ComponentFactory", "translatable") => Rule::Component(&[KEY, SHOWN]),
        ("ComponentFactory", "keybind") => Rule::Component(&[READ]),
        ("ComponentFactory", "empty") => Rule::Component(&[]),
        ("Logging", "message" | "warn") => SHOW,
        // The title of a machine's screen.
        ("DefaultContainerProvider", "<init>") => SHOW,
        // The One Probe, with strings until 1.13.
        ("IProbeInfo" | "CompoundText", "text") => SHOW,
        ("CompoundText", "createLabelInfo") => Rule::Uses(&[SHOWN, SHOWN]),
        ("IProgressStyle" | "ProgressStyle", "prefix" | "suffix") => SHOW,
        ("Logging", _) => Rule::Uses(&[]),
        ("RenderHelper" | "HudRenderHelper", _) if name.starts_with("render") => SHOW,
        // A title, and what the box has in it.
        ("GuiPopupTools", _) => Rule::Uses(&[SHOWN, 0]),
        // The end of a key, and a function that says the value behind it.
        ("TooltipBuilder", "parameter" | "repeatingParameter") => Rule::Uses(&[READ, SHOWN]),
        ("TooltipBuilder", "key" | "general") => NAME,
        ("IEditorGui", "label") => SHOW,
        ("IEditorGui", "text") => Rule::Uses(&[READ, SHOWN, 0]),
        ("IEditorGui", "integer" | "real" | "toggle" | "toggleText" | "colors" | "choices") => {
            Rule::Uses(&[READ, SHOWN])
        }
        ("IModuleGuiBuilder", "label" | "leftLabel" | "mode") => SHOW,
        ("IModuleGuiBuilder", "choices") if has_functions => Rule::Uses(&[0, 0, SHOWN]),
        ("IModuleGuiBuilder", "choices") => Rule::Uses(&[READ, SHOWN]),
        ("IModuleGuiBuilder", _) if has_functions => Rule::Cut(&[0, 0, SHOWN]),
        ("IModuleGuiBuilder", _) => Rule::Cut(&[READ, SHOWN]),
        ("IModuleGuiBuilder$Choice", "<init>") => Rule::Cut(&[SHOWN]),
        _ if owner.contains("/lib/gui/widgets/") => match name {
            "text" | "setText" if class == "TextField" => NAME,
            "text" | "setText" | "label" | "button" | "suffix" | "setSuffix" | "choices"
            | "addChoices" => SHOW,
            "tooltips" | "setTooltips" | "choiceTooltip" | "setChoiceTooltip" => Rule::Cut(&[0]),
            "choice" | "addChoice" if class == "ImageChoiceLabel" => Rule::Uses(&[0, SHOWN]),
            _ => return None,
        },
        _ => return None,
    })
}

/// The loaders' own calls.
fn loader(owner: &str, name: &str, desc: &str) -> Option<Rule> {
    let rest = [
        "net/minecraftforge/",
        "net/neoforged/",
        "cpw/mods/",
        "net/fabricmc/",
    ]
    .iter()
    .find_map(|prefix| owner.strip_prefix(prefix))?;
    let simple = rest.rsplit(['/', '$']).next().unwrap_or(rest);
    let outer = rest.rsplit('/').next().unwrap_or(rest);
    Some(match (simple, name) {
        (_, "comment") => Rule::Uses(&[SETTING]),
        ("Configuration", "addCustomCategoryComment" | "setCategoryComment") => {
            Rule::Uses(&[READ, SETTING])
        }
        // A name, a group, perhaps a value, and what it is for at the end.
        ("Configuration", _) => match desc.matches("Ljava/lang/String;").count() {
            0..=2 => NAME,
            3 => Rule::Uses(&[READ, READ, SETTING]),
            _ => Rule::Uses(&[READ, READ, READ, SETTING]),
        },
        ("LanguageRegistry", "addName") => SHOW,
        ("LanguageRegistry", _) => Rule::Uses(&[READ, READ, SHOWN]),
        ("ItemTooltipEvent", "getToolTip") => Rule::Lines(SHOWN),
        (_, "getLeft" | "getRight") if outer.starts_with("RenderGameOverlayEvent$Text") => {
            Rule::Lines(SHOWN)
        }
        (_, "getLeft" | "getRight") if outer.ends_with("$DebugText") => Rule::Lines(DEBUG),
        (
            "GuiButtonExt" | "GuiCheckBox" | "GuiSlider" | "GuiConfig" | "GuiUnicodeGlyphButton",
            "<init>",
        ) => SHOW,
        _ => NAME,
    })
}

/// What a method of an unknown library most likely does with a text.
pub fn guess(name: &str) -> Option<Rule> {
    match name {
        "setTooltip" | "setToolTip" | "addTooltip" | "addToolTip" | "sendMessage" => Some(SHOW),
        _ if name.starts_with("draw") => Some(SHOW),
        _ if name.starts_with("register") => Some(NAME),
        _ => None,
    }
}

/// What becomes of what the game puts into a field of its own.
pub fn field(owner: &str, name: &str) -> Option<Uses> {
    match name {
        // GuiButton.displayString
        "field_146126_j" | "displayString" => Some(SHOWN),
        // ItemTooltipEvent.toolTip and the lines of the overlay, before 1.8
        "toolTip" if owner.ends_with("ItemTooltipEvent") => Some(SHOWN),
        "left" | "right" if owner.ends_with("RenderGameOverlayEvent$Text") => Some(SHOWN),
        _ => None,
    }
}

/// What the game does with what a mod's own method gives it, for methods it
/// calls by a name everybody overrides.
pub fn given(name: &str) -> Option<Uses> {
    match name {
        // getCommandUsage, getItemStackDisplayName, getLocalizedName, getInventoryName, getName
        "func_71518_a" | "func_77653_i" | "func_149732_F" | "func_145825_b" | "func_70005_c_" => {
            Some(SHOWN)
        }
        // StringRepresentable.getSerializedName: the name of a value in a block state or a save
        "func_176610_l" | "m_7912_" | "method_15434" | "getSerializedName" => Some(READ),
        // DebugScreenOverlay.getGameInformation, getSystemInformation
        "func_209011_c"
        | "m_94075_"
        | "method_1835"
        | "getGameInformation"
        | "func_175238_c"
        | "m_94078_"
        | "method_1839"
        | "getSystemInformation" => Some(DEBUG),
        _ => None,
    }
}

/// What the value in a joined text can be, where a mod makes it of the names of
/// something in its code. Whoever translates needs it whole: `Common Bounty `.
pub fn values(class: &str, recipe: &str) -> &'static [&'static str] {
    match recipe {
        "\u{1} Bounty " if class.starts_with("io/ejekta/bountiful/") => {
            &["Common", "Uncommon", "Rare", "Epic", "Legendary"]
        }
        _ => &[],
    }
}

/// Whether a mod's own method takes what explains a setting. Many mods have a
/// way of their own to write their settings, and all call this the same.
pub fn is_comment(name: &str) -> bool {
    matches!(
        name,
        "comment" | "comments" | "setComment" | "withComment" | "addComment"
    )
}

/// Which argument of a mod's own method the game shows the lines of.
pub fn filled(name: &str) -> Option<(usize, Uses)> {
    match name {
        // Item.addInformation, Block.addInformation
        "func_77624_a" | "func_190948_a" => Some((2, SHOWN)),
        _ => None,
    }
}

/// Whether a value of this class can have texts put into it or taken out of
/// it: a list, a builder, a function.
pub fn holds(class: &str) -> bool {
    class.starts_with('[')
        || class.starts_with("java/util/")
        || class.starts_with("java/lang/StringBu")
        || class.starts_with("kotlin/")
        || class.starts_with("scala/")
        || class.starts_with("com/google/common/")
        || class.starts_with("it/unimi/dsi/fastutil/")
        || matches!(
            class,
            "java/lang/Object"
                | "java/lang/Iterable"
                | "java/lang/Runnable"
                | "java/lang/CharSequence"
        )
}

/// Whether a class of the game shows the lines a mixin adds to it in F3.
pub fn is_debug_screen(class: &str) -> bool {
    let name = class.rsplit(['/', '.']).next().unwrap_or(class);
    matches!(
        name,
        "class_340" | "DebugScreenOverlay" | "DebugOverlayGui" | "GuiOverlayDebug" | "DebugHud"
    )
}
