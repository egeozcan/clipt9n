//! Which languages can be read, in which order they are tried, and what to
//! install when something is missing. Languages are ISO 639-1 codes here; every
//! engine translates to its own.

use super::Install;

/// Writing systems that no engine reads with one another's language data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Script {
    Latin,
    Cyrillic,
    Greek,
    Arabic,
    Hebrew,
    Japanese,
    Chinese,
    Korean,
    Thai,
    Devanagari,
    Other,
}

struct Language {
    code: &'static str,
    name: &'static str,
    script: Script,
    /// Tesseract's names. Several where it splits a language by script.
    tesseract: &'static [&'static str],
    /// ISO 639-3 code the detector answers with; empty if it doesn't know the
    /// language.
    detected: &'static str,
}

macro_rules! languages {
    ($($code:literal $name:literal $script:ident [$($tesseract:literal)+] $detected:literal;)+) => {
        &[$(Language {
            code: $code,
            name: $name,
            script: Script::$script,
            tesseract: &[$($tesseract),+],
            detected: $detected,
        }),+]
    };
}

const LANGUAGES: &[Language] = languages! {
    "af" "Afrikaans" Latin ["afr"] "afr";
    "am" "Amharic" Other ["amh"] "amh";
    "ar" "Arabic" Arabic ["ara"] "ara";
    "az" "Azerbaijani" Latin ["aze" "aze_cyrl"] "aze";
    "be" "Belarusian" Cyrillic ["bel"] "bel";
    "bg" "Bulgarian" Cyrillic ["bul"] "bul";
    "bn" "Bengali" Other ["ben"] "ben";
    "bs" "Bosnian" Latin ["bos"] "";
    "ca" "Catalan" Latin ["cat"] "cat";
    "cs" "Czech" Latin ["ces"] "ces";
    "cy" "Welsh" Latin ["cym"] "cym";
    "da" "Danish" Latin ["dan"] "dan";
    "de" "German" Latin ["deu"] "deu";
    "el" "Greek" Greek ["ell"] "ell";
    "en" "English" Latin ["eng"] "eng";
    "eo" "Esperanto" Latin ["epo"] "epo";
    "es" "Spanish" Latin ["spa"] "spa";
    "et" "Estonian" Latin ["est"] "est";
    "eu" "Basque" Latin ["eus"] "";
    "fa" "Persian" Arabic ["fas"] "pes";
    "fi" "Finnish" Latin ["fin"] "fin";
    "fo" "Faroese" Latin ["fao"] "";
    "fr" "French" Latin ["fra"] "fra";
    "ga" "Irish" Latin ["gle"] "";
    "gl" "Galician" Latin ["glg"] "";
    "gu" "Gujarati" Other ["guj"] "guj";
    "he" "Hebrew" Hebrew ["heb"] "heb";
    "hi" "Hindi" Devanagari ["hin"] "hin";
    "hr" "Croatian" Latin ["hrv"] "hrv";
    "hu" "Hungarian" Latin ["hun"] "hun";
    "hy" "Armenian" Other ["hye"] "hye";
    "id" "Indonesian" Latin ["ind"] "ind";
    "is" "Icelandic" Latin ["isl"] "";
    "it" "Italian" Latin ["ita"] "ita";
    "ja" "Japanese" Japanese ["jpn"] "jpn";
    "jv" "Javanese" Latin ["jav"] "jav";
    "ka" "Georgian" Other ["kat"] "kat";
    "kk" "Kazakh" Cyrillic ["kaz"] "";
    "km" "Khmer" Other ["khm"] "khm";
    "kn" "Kannada" Other ["kan"] "kan";
    "ko" "Korean" Korean ["kor"] "kor";
    "ky" "Kyrgyz" Cyrillic ["kir"] "";
    "la" "Latin" Latin ["lat"] "lat";
    "lb" "Luxembourgish" Latin ["ltz"] "";
    "lo" "Lao" Other ["lao"] "";
    "lt" "Lithuanian" Latin ["lit"] "lit";
    "lv" "Latvian" Latin ["lav"] "lav";
    "mi" "Maori" Latin ["mri"] "";
    "mk" "Macedonian" Cyrillic ["mkd"] "mkd";
    "ml" "Malayalam" Other ["mal"] "mal";
    "mn" "Mongolian" Cyrillic ["mon"] "";
    "mr" "Marathi" Devanagari ["mar"] "mar";
    "ms" "Malay" Latin ["msa"] "";
    "mt" "Maltese" Latin ["mlt"] "";
    "my" "Burmese" Other ["mya"] "mya";
    "ne" "Nepali" Devanagari ["nep"] "nep";
    "nl" "Dutch" Latin ["nld"] "nld";
    "no" "Norwegian" Latin ["nor"] "nob";
    "oc" "Occitan" Latin ["oci"] "";
    "or" "Odia" Other ["ori"] "ori";
    "pa" "Punjabi" Other ["pan"] "pan";
    "pl" "Polish" Latin ["pol"] "pol";
    "ps" "Pashto" Arabic ["pus"] "";
    "pt" "Portuguese" Latin ["por"] "por";
    "ro" "Romanian" Latin ["ron"] "ron";
    "ru" "Russian" Cyrillic ["rus"] "rus";
    "sd" "Sindhi" Arabic ["snd"] "";
    "si" "Sinhala" Other ["sin"] "sin";
    "sk" "Slovak" Latin ["slk"] "slk";
    "sl" "Slovenian" Latin ["slv"] "slv";
    "sq" "Albanian" Latin ["sqi"] "";
    "sr" "Serbian" Cyrillic ["srp" "srp_latn"] "srp";
    "su" "Sundanese" Latin ["sun"] "";
    "sv" "Swedish" Latin ["swe"] "swe";
    "sw" "Swahili" Latin ["swa"] "";
    "ta" "Tamil" Other ["tam"] "tam";
    "te" "Telugu" Other ["tel"] "tel";
    "tg" "Tajik" Cyrillic ["tgk"] "";
    "th" "Thai" Thai ["tha"] "tha";
    "ti" "Tigrinya" Other ["tir"] "";
    "tl" "Tagalog" Latin ["fil" "tgl"] "tgl";
    "tr" "Turkish" Latin ["tur"] "tur";
    "tt" "Tatar" Cyrillic ["tat"] "";
    "ug" "Uyghur" Arabic ["uig"] "";
    "uk" "Ukrainian" Cyrillic ["ukr"] "ukr";
    "ur" "Urdu" Arabic ["urd"] "urd";
    "uz" "Uzbek" Latin ["uzb" "uzb_cyrl"] "uzb";
    "vi" "Vietnamese" Latin ["vie"] "vie";
    "yi" "Yiddish" Hebrew ["yid"] "yid";
    "yo" "Yoruba" Latin ["yor"] "";
    "zh" "Chinese" Chinese ["chi_sim" "chi_tra"] "cmn";
};

fn find(code: &str) -> Option<&'static Language> {
    LANGUAGES.iter().find(|l| l.code == code)
}

/// "de" → "German". An unknown code stays as it is.
pub fn name(code: &str) -> &str {
    find(code).map_or(code, |l| l.name)
}

pub fn script(code: &str) -> Script {
    find(code).map_or(Script::Other, |l| l.script)
}

/// The language of a tag or locale: `de-AT`, `de_DE.UTF-8`, `zh-Hant-TW`.
/// `None` for `C`, `POSIX` and languages no engine reads.
pub fn from_tag(tag: &str) -> Option<&'static str> {
    let code = tag.split(['-', '_', '.', '@']).next()?.to_ascii_lowercase();
    let code = match code.as_str() {
        // Written forms and old names that systems still report.
        "nb" | "nn" => "no",
        "iw" => "he",
        "in" => "id",
        "ji" => "yi",
        "fil" => "tl",
        "yue" => "zh",
        other => other,
    };
    find(code).map(|l| l.code)
}

/// The code the detector uses for a language, if it knows it.
pub fn detected_as(code: &str) -> Option<&'static str> {
    find(code).map(|l| l.detected).filter(|d| !d.is_empty())
}

/// Both ways to write Chinese are one language here. The user's comes first,
/// for the engines that read only one of them at a time or prefer the first.
pub fn put_users_chinese_first(tags: &mut [String], users: &[String]) {
    let is_traditional = |tag: &String| {
        let has = |names: &[&str]| {
            let mut parts = tag.split(['-', '_']);
            parts.any(|part| names.iter().any(|name| part.eq_ignore_ascii_case(name)))
        };
        has(&["Hant", "TW", "HK", "MO"]) && !has(&["Hans"])
    };
    let is_chinese = |tag: &&String| from_tag(tag) == Some("zh");
    if let Some(theirs) = users.iter().find(is_chinese) {
        let theirs = is_traditional(theirs);
        tags.sort_by_key(|tag| is_chinese(&tag) && is_traditional(tag) != theirs);
    }
}

/// The language of an ISO 639-3 code from the detector.
pub fn from_detected(iso3: &str) -> Option<&'static str> {
    LANGUAGES
        .iter()
        .find(|l| !l.detected.is_empty() && l.detected == iso3)
        .map(|l| l.code)
}

/// `tesseract --list-langs` → codes. Orientation data (`osd`), vertical models
/// (`jpn_vert`) and script models (`script/Latin`) aren't languages.
pub fn from_tesseract(listed: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in listed.lines().map(str::trim) {
        let language = LANGUAGES.iter().find(|l| l.tesseract.contains(&line));
        if let Some(language) = language {
            if !out.iter().any(|c| c == language.code) {
                out.push(language.code.to_string());
            }
        }
    }
    out
}

/// Codes → the value of Tesseract's `-l`, with only what `listed` contains.
pub fn to_tesseract(codes: &[String], listed: &str) -> String {
    let installed: Vec<&str> = listed.lines().map(str::trim).collect();
    codes
        .iter()
        .filter_map(|code| find(code))
        .flat_map(|l| l.tesseract.iter().copied())
        .filter(|name| installed.contains(name))
        .collect::<Vec<_>>()
        .join("+")
}

/// Installed languages in the order they are tried: the user's own first, then
/// English, then the others.
pub fn ranked(preferred: &[String], installed: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let english = "en".to_string();
    for code in preferred.iter().chain([&english]).chain(installed) {
        if installed.contains(code) && !out.contains(code) {
            out.push(code.clone());
        }
    }
    out
}

/// The best-ranked language of each script.
pub fn one_per_script(ranked: &[String]) -> Vec<String> {
    let mut scripts = Vec::new();
    ranked
        .iter()
        .filter(|code| {
            let script = script(code);
            let new = !scripts.contains(&script);
            scripts.push(script);
            new
        })
        .cloned()
        .collect()
}

/// `code` first, then those of `languages` that `text` can also contain.
/// Tesseract finds letters of every script it is told to look for: arrows and
/// check marks become く and を. So a script counts from a word on that has two
/// characters, or three letters.
pub fn together_with(code: &str, languages: &[String], text: &str) -> Vec<String> {
    let is_there = |other: &str| text.split_whitespace().any(|w| letters_of(other, w) > 2);
    let fits = |other: &&String| {
        let other = other.as_str();
        other != code && ([Script::Latin, script(code)].contains(&script(other)) || is_there(other))
    };
    let others = languages.iter().filter(fits).cloned();
    std::iter::once(code.to_string()).chain(others).collect()
}

/// How much of `text` is written in the script of `code`. A Chinese or
/// Japanese character counts double, because it says as much as two letters.
pub fn letters_of(code: &str, text: &str) -> usize {
    let own = |c: char| -> usize {
        let is_kana = matches!(c, '\u{3040}'..='\u{30FF}');
        let is_han = matches!(c, '\u{3400}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}'
            | '\u{20000}'..='\u{3FFFF}');
        match script(code) {
            Script::Latin => usize::from(matches!(c, 'A'..='Z' | 'a'..='z'
                | '\u{00C0}'..='\u{024F}' | '\u{1E00}'..='\u{1EFF}')),
            Script::Cyrillic => usize::from(matches!(c, '\u{0400}'..='\u{052F}')),
            Script::Greek => {
                usize::from(matches!(c, '\u{0370}'..='\u{03FF}' | '\u{1F00}'..='\u{1FFF}'))
            }
            Script::Arabic => {
                usize::from(matches!(c, '\u{0600}'..='\u{08FF}' | '\u{FB50}'..='\u{FEFF}'))
            }
            Script::Hebrew => usize::from(matches!(c, '\u{0590}'..='\u{05FF}')),
            Script::Japanese => 2 * usize::from(is_kana || is_han),
            Script::Chinese => 2 * usize::from(is_han),
            Script::Korean => {
                2 * usize::from(matches!(c, '\u{AC00}'..='\u{D7AF}' | '\u{1100}'..='\u{11FF}'))
            }
            Script::Thai => usize::from(matches!(c, '\u{0E00}'..='\u{0E7F}')),
            Script::Devanagari => usize::from(matches!(c, '\u{0900}'..='\u{097F}')),
            Script::Other => usize::from(!c.is_ascii() && c.is_alphabetic()),
        }
    };
    text.chars().map(own).sum()
}

/// "English", "English and German", "English, German and Turkish". More than
/// six end in "and 12 more".
pub fn listed(codes: &[String]) -> String {
    const MOST: usize = 6;
    let mut names: Vec<String> = codes.iter().map(|c| name(c).to_string()).collect();
    if names.len() > MOST {
        let more = names.len() - (MOST - 1);
        names.truncate(MOST - 1);
        names.push(format!("{more} more"));
    }
    match names.pop() {
        None => String::new(),
        Some(last) if names.is_empty() => last,
        Some(last) => format!("{} and {last}", names.join(", ")),
    }
}

// ---------------------------------------------------------------- packages

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Debian,
    Fedora,
    Arch,
    Suse,
}

/// From the text of `/etc/os-release`.
fn family(os_release: &str) -> Option<Family> {
    let value = |key: &str| {
        os_release
            .lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(|v| v.trim_matches(['"', '\'']).to_ascii_lowercase())
            .unwrap_or_default()
    };
    let ids = format!("{} {}", value("ID"), value("ID_LIKE"));
    ids.split_whitespace().find_map(|id| match id {
        "debian" | "ubuntu" => Some(Family::Debian),
        "fedora" | "rhel" | "centos" => Some(Family::Fedora),
        "arch" => Some(Family::Arch),
        "suse" | "opensuse" => Some(Family::Suse),
        _ => None,
    })
}

/// What to install, and the command for it if the distribution is known.
fn install(what: &str, os_release: &str, packages: impl Fn(Family) -> String) -> Install {
    let command = family(os_release).map(|family| {
        let install = match family {
            Family::Debian => "sudo apt install",
            Family::Fedora => "sudo dnf install",
            Family::Arch => "sudo pacman -S",
            Family::Suse => "sudo zypper install",
        };
        format!("{install} {}", packages(family))
    });
    Install {
        what: what.to_string(),
        command,
    }
}

/// `tools` are the programs that take the picture, by their names.
pub fn install_capture_tool(tools: &[&str], os_release: &str) -> Install {
    install(&tools.join(" and "), os_release, |family| {
        let package = |tool: &&str| {
            match (*tool, family) {
                ("spectacle", Family::Debian) => "kde-spectacle",
                (other, _) => other,
            }
            .to_string()
        };
        tools.iter().map(package).collect::<Vec<_>>().join(" ")
    })
}

pub fn install_tesseract(os_release: &str) -> Install {
    install("Tesseract", os_release, |family| {
        match family {
            Family::Debian | Family::Suse => "tesseract-ocr",
            Family::Fedora => "tesseract",
            // The program alone asks which of 100 languages to install.
            Family::Arch => "tesseract tesseract-data-eng",
        }
        .to_string()
    })
}

/// The language of the user, if Tesseract can read it, else English.
pub fn install_language(wanted: &[String], os_release: &str) -> Install {
    let names = wanted.iter().find_map(|code| find(code));
    let names = names.map_or(&["eng"][..], |language| language.tesseract);
    let what = "a language for Tesseract";
    if family(os_release) == Some(Family::Suse) {
        // The packages have other names in every version.
        return install(what, "", |_| String::new());
    }
    install(what, os_release, |family| {
        let package = |name: &&str| match family {
            Family::Debian | Family::Suse => format!("tesseract-ocr-{}", name.replace('_', "-")),
            Family::Fedora => format!("tesseract-langpack-{name}"),
            Family::Arch => format!("tesseract-data-{name}"),
        };
        names.iter().map(package).collect::<Vec<_>>().join(" ")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(list: &str) -> Vec<String> {
        list.split_whitespace().map(ToString::to_string).collect()
    }

    #[test]
    fn every_language_is_listed_once_with_codes_of_the_right_form() {
        let mut names: Vec<&str> = LANGUAGES
            .iter()
            .flat_map(|l| l.tesseract)
            .copied()
            .collect();
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count);
        for (i, language) in LANGUAGES.iter().enumerate() {
            assert_eq!(language.code.len(), 2, "{}", language.code);
            assert!(LANGUAGES[..i].iter().all(|l| l.code < language.code));
        }
    }

    #[test]
    fn tesseract_names_map_both_ways() {
        let listed = "List of available languages in \"/usr/share/tessdata/\" (4):\n\
                      chi_sim\nchi_tra\ndeu\neng\nenm\njpn\njpn_vert\nosd\nscript/Latin\n";
        let installed = from_tesseract(listed);
        assert_eq!(installed, codes("zh de en ja"));
        assert_eq!(
            to_tesseract(&codes("ja zh fr de"), listed),
            "jpn+chi_sim+chi_tra+deu",
            "what isn't installed is left out"
        );
        for language in LANGUAGES {
            let listed = language.tesseract.join("\n");
            assert_eq!(from_tesseract(&listed), [language.code]);
            assert_eq!(
                to_tesseract(&[language.code.to_string()], &listed),
                language.tesseract.join("+")
            );
        }
    }

    #[test]
    fn every_language_the_detector_knows_has_a_code() {
        // Turkmen, Akan, Zulu and Shona: no engine reads them, so nothing is
        // said about them either.
        let unknown = ["tuk", "aka", "zul", "sna"];
        for lang in whatlang::Lang::all() {
            let known = from_detected(lang.code()).is_some();
            assert_eq!(known, !unknown.contains(&lang.code()), "{}", lang.code());
        }
        assert_eq!(from_detected("cmn"), Some("zh"));
        assert_eq!(from_detected(""), None);
    }

    #[test]
    fn tags_and_locales() {
        for (tag, code) in [
            ("de", Some("de")),
            ("de-AT", Some("de")),
            ("tr_TR.UTF-8", Some("tr")),
            ("sr_RS@latin", Some("sr")),
            ("zh-Hant-TW", Some("zh")),
            ("nb-NO", Some("no")),
            ("EN_us", Some("en")),
            ("C", None),
            ("C.UTF-8", None),
            ("POSIX", None),
            ("", None),
        ] {
            assert_eq!(from_tag(tag), code, "{tag}");
        }
    }

    #[test]
    fn the_users_way_to_write_chinese_comes_first() {
        let first = |users: &str| {
            let mut tags = codes("en-US zh-Hans-CN zh-Hant-TW ja");
            put_users_chinese_first(&mut tags, &codes(users));
            tags.into_iter().find(|tag| tag.starts_with("zh")).unwrap()
        };
        for (users, tag) in [
            ("de-DE zh-Hant-HK en-US", "zh-Hant-TW"),
            ("zh-TW", "zh-Hant-TW"),
            ("zh-Hans-HK zh-Hant-TW", "zh-Hans-CN"),
            ("zh-CN", "zh-Hans-CN"),
            ("de-DE", "zh-Hans-CN"),
        ] {
            assert_eq!(first(users), tag, "{users}");
        }
    }

    #[test]
    fn the_users_languages_come_first_then_english() {
        let installed = codes("de en fr ja tr");
        assert_eq!(
            ranked(&codes("tr es ja tr"), &installed),
            codes("tr ja en de fr")
        );
        assert_eq!(ranked(&[], &installed), codes("en de fr ja tr"));
        assert_eq!(ranked(&codes("de"), &codes("fr de")), codes("de fr"));
    }

    #[test]
    fn one_language_per_script() {
        let ranked = codes("de en ja zh ru uk");
        assert_eq!(one_per_script(&ranked), codes("de ja zh ru"));
    }

    #[test]
    fn letters_count_for_their_own_script() {
        assert_eq!(letters_of("de", "Über 日本 да"), 4);
        assert_eq!(letters_of("ja", "日本の abc"), 6);
        assert_eq!(letters_of("ru", "да abc"), 2);
        assert_eq!(letters_of("ko", "한국 abc"), 4);
        assert_eq!(letters_of("ta", "abc த"), 1);
    }

    #[test]
    fn lists_of_names() {
        assert_eq!(listed(&codes("en")), "English");
        assert_eq!(listed(&codes("en de")), "English and German");
        assert_eq!(listed(&codes("en de tr")), "English, German and Turkish");
        assert_eq!(
            listed(&codes("en de tr ja fr es it")),
            "English, German, Turkish, Japanese, French and 2 more"
        );
        assert_eq!(listed(&codes("xx")), "xx");
    }

    #[test]
    fn install_commands_for_the_known_distributions() {
        let ubuntu = "NAME=\"Ubuntu\"\nID=ubuntu\nID_LIKE=debian\n";
        let mint = "ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n";
        let fedora = "ID=fedora\n";
        let manjaro = "ID=manjaro\nID_LIKE=arch\n";
        let suse = "ID=\"opensuse-leap\"\nID_LIKE=\"suse opensuse\"\n";
        let command = |tools: &[&str], os| install_capture_tool(tools, os).command;
        assert_eq!(command(&["maim"], ubuntu).unwrap(), "sudo apt install maim");
        assert_eq!(command(&["maim"], fedora).unwrap(), "sudo dnf install maim");
        assert_eq!(
            command(&["slurp", "grim"], manjaro).unwrap(),
            "sudo pacman -S slurp grim"
        );
        assert_eq!(
            command(&["spectacle"], mint).unwrap(),
            "sudo apt install kde-spectacle"
        );
        assert_eq!(
            command(&["maim"], suse).unwrap(),
            "sudo zypper install maim"
        );
        let tesseract = |os| install_tesseract(os).command;
        assert_eq!(tesseract(ubuntu).unwrap(), "sudo apt install tesseract-ocr");
        assert_eq!(tesseract(fedora).unwrap(), "sudo dnf install tesseract");
        assert_eq!(
            tesseract(manjaro).unwrap(),
            "sudo pacman -S tesseract tesseract-data-eng"
        );
        for unknown in ["", "ID=nixos\n", "ID_LIKE=\n"] {
            let install = install_capture_tool(&["slurp", "grim"], unknown);
            assert_eq!(install.what, "slurp and grim");
            assert_eq!(install.command, None);
        }
        let language = |wanted, os| install_language(&codes(wanted), os).command;
        assert_eq!(
            language("zh en", ubuntu).unwrap(),
            "sudo apt install tesseract-ocr-chi-sim tesseract-ocr-chi-tra"
        );
        assert_eq!(
            language("de", fedora).unwrap(),
            "sudo dnf install tesseract-langpack-deu"
        );
        assert_eq!(
            language("", manjaro).unwrap(),
            "sudo pacman -S tesseract-data-eng"
        );
        assert_eq!(language("de", suse), None);
    }
}
