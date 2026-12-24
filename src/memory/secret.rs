//! Texts that are not kept: passwords, codes, keys, numbers of cards,
//! accounts and people, addresses.
//!
//! The rules look for words and for the shape of numbers. They skip some
//! harmless texts, because a password that is kept is worse. They can't
//! recognize a diagnosis or a salary.

use std::ops::Range;

use super::words::{is_block, plain, push_folded};

/// Whether a text holds a password, a code or something else that lets
/// someone in: then nothing of it is kept, not even another sentence. A
/// password can stand anywhere near the word for it, so that word is
/// enough; a weaker word needs a value close to it.
pub fn has_credential(text: &str) -> bool {
    let text = plain(text);
    let mut words = text.split_whitespace();
    let is_open = |word: &str| lets_in(word) || word.split(is_block).any(is_password);
    if text.contains("-----BEGIN") || words.any(is_open) {
        return true;
    }
    let text = Text::read(&text);
    text.has_any(STRONG)
        || text.speaks_of_a_turkish_password()
        || text.has_a_capital_code
        || text.has_beside_a_value(WEAK, NEAR)
        || text.has_beside_a_value(DOORS, NEAR_A_DOOR)
        || text
            .capitals
            .iter()
            .any(|at| text.has_value_near(*at, NEAR))
        || text.weak_labels()
}

/// Words that are enough, as [`Text::words`] has them: `_` is the start or
/// the end of a word. `|` parts them.
const STRONG: &[&str] = &[
    // English, and words other languages took from it
    "passwor|passphrase|passcode|_pass_code_|pwd|_pw_|_pin_code|_pin_number|_your_pin_",
    "_my_pin_|_the_pin_is_|_otp_|_2fa_|_cvv|_cvc_|credential|_private_key|_secret_key",
    "_api_key|_apikey|_access_key|_access_token|_auth_token|_bearer_token|_seed_phrase",
    "_recovery_phrase|_recovery_key|_recovery_code|_backup_code|_login_details",
    "_log_in_details|_one_time_code|_master_key",
    // German
    "kennwort|kennwoert|losungswort|zugangsdaten|anmeldedaten|geheimzahl|geheimnummer",
    "geheimcode|_mtan_|pushtan",
    // Turkish
    "_sifre|_wifisifre|_pin_kodu",
    // French
    "_mot_de_passe|_mots_de_passe|_mdp_|_identifiants_|_code_secret|_code_confidentiel",
    "_code_pin",
    // Spanish, Portuguese, Italian
    "contrasena|_clave_de_acceso|_clave_secreta|credencia|_senha|_palavra_passe",
    "_palavras_passe|credenzial|_codice_segreto|_parola_chiave_|_parola_d_ordine",
    "_codigo_secreto|_chave_de_acesso",
    // Dutch, Danish, Norwegian, Swedish, Finnish
    "wachtwoord|pincode|inloggegevens|adgangskode|kodeord|passord|losenord|salasana",
    "tunnusluku",
    // Polish, Czech, Slovak, Hungarian, Romanian, Croatian, Serbian
    "_haslo_|_hasla_|_haslem_|_hasle_|_haslu_|_hasel_|_heslo|_hesla_|_heslem_|_hesel_",
    "jelszo|_lozink|_zapork",
    // Russian, Ukrainian, Bulgarian, Greek
    "_парол|_пин_код|_пинкод|_κωδικο_προσβαση|_κωδικοσ_προσβαση|_κωδικου_προσβαση",
    "_κωδικουσ_προσβαση|συνθηματικ",
    // Hebrew, Arabic, Persian
    "סיסמ|كلمة_المرور|كلمة_مرور|كلمة_السر|_كلمة_سر_|كلمه_السر|الرقم_السري|رمز_التحقق",
    "رمز_المرور|رمز_عبور|گذرواژه",
    // Hindi, Bengali, Thai, Vietnamese, Indonesian
    "पासवर्ड|পাসওয়ার্ড|รหัสผ่าน|_mat_khau|_kata_sandi",
    // Chinese, Japanese, Korean
    "密码|密碼|口令|验证码|驗證碼|校验码|校驗碼|パスワード|パスコード|暗証|認証コード",
    "認証番号|確認コード|確認用の番号|合言葉|비밀번호|비번|암호|패스워드|인증_번호",
    "인증번호|인증_코드|인증코드",
];

/// Words that need a value close to them.
const WEAK: &[&str] = &[
    // A code, in Latin letters
    "code_|codes_|_codice|_codici_|_codigo|_codul|_kod_|_kodu|_kodun|_kody_|_kodem_",
    "_koda_|_kode_|koden_|_zugang_|_koodi|kod_",
    // To sign in
    "_login|_log_in_|_logon|_sign_in_|_signin_|_username|_user_name_|_userid_|_user_id_",
    "benutzername|_benutzer_|anmeldung|anmelden|_einloggen|_kullanici_adi|_giris_",
    "_girisi_|_girisiniz|_girisin_|_oturum_ac|_utilisateur|_connexion|_identifiant_",
    "_usuario|_utente_|_nome_utente|_accesso_|_acceso_|_acesso_|gebruikersnaam|_inloggen",
    "_inlog_|_anvandarnamn|_brugernavn|_brukernavn|_uzytkownik|_logowani|_uzivatel",
    "_prihlas|_kayttaja|_логин|_вход_|_входа_|_имя_пользователя|_код_|_кода_|_кодом_",
    "_коду_|_коды_|_пин_|_pin_|_pass_|_admin_|_root_|_token_|_tokens_|_secret_|_secrets_",
    "_token_secret",
    // A key or a lock
    "_key_|_keys_|schlussel|_anahtar|_cle_|_cles_|_llave|_clave_|_claves_|_chiave_",
    "_chiavi_|_chave_|_chaves_|sleutel|_klucz|_klic|_nyckel|_nogle|_nokkel|_ключ",
    "_combination_|_kombination_|_combinaison_|_combinazione_|_combinacion_|_combinacao_",
    "_combinatie_|_the_safe_opens|_safe_combination|_tresor_|_coffre_|_caja_fuerte",
    "_cassaforte|_cofre_|_kluis_|_sejf|_сейф|_kasa_|_kasanin_|_alarm|_unlock_|_override_",
    "_opens_with_|schloss_|_kilit|_lucchetto_|_candado_|_cadenas_",
    // A network
    "_wifi_|_wi_fi_|_wlan_|_вайфай",
    // An account
    "_account_number|_account_no_|_sort_code|_routing_number|kontonummer|_konto_nr_",
    "_hesap_no|_hesap_numara|_numero_de_compte|_numero_de_cuenta|_numero_di_conto",
    "_numero_da_conta|rekeningnummer|_numer_konta|_numeru_konta|_numer_rachunku",
    "_номер_счета|_cislo_uctu|_confirmation_number|_customer_number_|_kundennummer_",
    "_musteri_no",
    // A person
    "_passport|reisepass|ausweis|_kimlik|_pasaport|_passeport|_passaport|_paspoort",
    "_paszport|_паспорт|_driving_licence|_driver_s_license|_drivers_license|fuhrerschein",
    "_ehliyet|_permis_de_conduire|_social_security|_national_insurance|_tax_id|_steuer_id",
    "_steuernummer|sozialversicherung|_securite_sociale|_numero_fiscal|_vergi_no",
    "burgerservicenummer|_pesel|_снилс_|_инн_|_rodne_cislo|_personnummer|_cpr_nummer",
    "_identity_|_carte_d_identite|_documento_de_identidad|_carnet_de_conducir",
    "_carnet_de_identidad|_carta_d_identita|_patente_di_guida|_carta_de_conducao",
    "_cartao_de_cidadao|_identiteitskaart|_rijbewijs|_dowod_|_dowodu_|_prawo_jazdy",
    "_prawa_jazdy|_водительск|versichertennummer|versicherungsnummer|_obcansk",
    "_license_number|_licence_number|_numero_de_permis|_id_number|_id_card_",
    "_insurance_number",
    // Other scripts
    "_κωδικ|_κλειδι|_קוד|_הקוד|_בקוד|_לקוד|_שקוד|_מפתח|_המפתח|דרכון|תעודת_זהות|رمز|كود",
    "مفتاح|جواز|الهوية|कोड|कुंजी|आधार|রหัส|รหัส|กุญแจ|_ma_so_|_ma_xac|_chia_khoa_",
    "_ho_chieu|码|碼|门锁|門鎖|無線|无线网|登录|登入|登錄|账号|帳號|賬號|帐号|密钥|密鑰",
    "钥匙|鑰匙|护照|護照|身份证|身分證|コード|ログイン|カードキー|ルームキー",
    "ライセンスキー|プロダクトキー|シリアルキー|_キー_|金庫|ロッカー|のパスは|口座番号",
    "パスポート|旅券|免許証|マイナンバー|保険証|코드|로그인|아이디|열쇠|와이파이|키는",
    "키가|여권|주민등록|주민번호|계좌번호|운전면허",
];

/// What a code opens, and what is done with it. A bus gate and a room door
/// have numbers too, so the value has to be closer.
const DOORS: &[&str] = &[
    "_the_door_|_our_door_|front_door_|back_door_|_side_door_|garage_door_|_gate_",
    "_lockbox_|_padlock_|_entrance_|_elevator_|_locker_|_tur_|haustur|eingang_|_tor_",
    "_spind|_kapi|_asansor|_dolab|_compose_le_|_composez_le_|_porte_|_portail_",
    "_portillon_|_immeuble_|_puerta_|_portal_|_porton_|_taquilla_|_portone_|_cancello_",
    "_armadietto_|_porta_|_portao_|_cacifo_|_deur_|_voordeur_|_poort_|_garage_|_garaj",
    "_garaz|_type_in_|_key_in_|_enter_|_tippe|_eintippen|_tusla|_digita_|_digite_|_marca_",
    "_toets_|_wpisz_|_набери|_введи|_гараж|输入|輸入|入力|車庫|车库|입력|누르|_ادخل_",
    "_drzwi|_brama_|_bramy_|_bramka_|_domofon|_furtk|_дверь_|_двери_|_подъезд|_домофон",
    "_калитк|_dvere_|_dveri_|_branka_|_dorren_|_porten_|_doren_|_ovi_|_πορτα_|大门|大門",
    "房门|门禁|柜子|玄関|ドア|扉|ゲート|南京錠|현관|대문|출입문|사물함|_باب_|_الباب_",
    "البوابة|الخزنة|_דלת_|_הדלת_|दरवाज|_cua_|_pintu_",
];

/// Followed by a colon and a name, they need no digit: "Login: tom / tulip".
const LABELS: &[&str] = &[
    "_login_|_logon_|_username_|_user_name_|_benutzername_|_zugang_|_anmeldung_",
    "_kullanici_adi_|_giris_bilgileri_|_identifiant_|_connexion_|_usuario_|_utente_",
    "_gebruikersnaam_|_uzytkownik_|_логин_",
];

/// Weak words that let nobody in.
const HARMLESS: &[&str] = &[
    "_zip_code_|_zip_codes_|_postal_code_|_postal_codes_|_area_code_|_country_code_",
    "_language_code_|_source_code_|_dress_code_|_qr_code_|_qr_codes_|_bar_code_|_barcode_",
    "_barcodes_|_error_code_|_exit_code_|_status_code_|_code_of_|_code_review_",
    "_code_base_|_postcode_|_postcodes_|_unicode_|_encode_|_decode_|_quellcode_",
    "_fehlercode_|_strichcode_|_kaynak_kod|_hata_kod|_posta_kodu_|_karekod|_code_postal_",
    "_code_source_|_code_de_la_route_|_code_civil_|_code_penal_|_code_du_travail_",
    "_code_d_erreur_|_codigo_postal_|_codigo_fuente_|_codigo_de_error_|_codigo_civil_",
    "_codigo_penal_|_codice_postale_|_codice_civile_|_codice_penale_|_codice_sorgente_",
    "_codice_a_barre_|_foutcode_|_broncode_|_kod_pocztowy_|_kod_kreskowy_|_alarm_clock_",
    "_sign_in_sheet_|_key_point_|_key_points_|_key_figures_|_key_role_|_token_ring_",
    "_пин_ап_|二维码|二維碼|条码|條碼|条形码|号码|號碼|尺码|页码|代码|编码|数码|數碼",
    "码头|碼頭|起码|砝码|加码|筹码|解码|源码|バーコード|ソースコード|レコード",
    "エラーコード|キーボード",
];

fn each<'a>(lists: &'a [&'a str]) -> impl Iterator<Item = &'a str> {
    lists.iter().flat_map(|list| list.split('|'))
}

/// How far a value may be from a weak word, in bytes: about 25 English
/// words or 50 Chinese characters.
const NEAR: usize = 160;
/// The same for [`DOORS`].
const NEAR_A_DOOR: usize = 60;

/// A text as the rules read it.
#[derive(Default)]
struct Text {
    /// The words in lower case, without accents and signs, a `_` before and
    /// after each.
    words: String,
    /// One bit for each character that is in `words`. Most of the lists are
    /// for other languages, and needn't be looked for in a long text.
    letters: Vec<u64>,
    /// Where in `words` something with a digit begins that may be a
    /// password or a code.
    values: Vec<usize>,
    /// Where in `words` something begins that follows a colon.
    labelled: Vec<usize>,
    /// PIN, TAN or PUK in capitals. In small letters they are also a
    /// needle, "so" in Spanish and nothing.
    has_a_capital_code: bool,
    /// Where in `words` other such short names begin, which need a value.
    /// In small letters they are "days" and "not" in Polish.
    capitals: Vec<usize>,
}

/// A run of characters without a space.
struct Chunk {
    text: String,
    at: usize,
    /// It comes right after a colon or an equals sign.
    labelled: bool,
}

impl Text {
    /// `text` comes from [`plain`].
    fn read(text: &str) -> Self {
        let mut read = Self {
            words: String::with_capacity(text.len() + 2),
            ..Self::default()
        };
        read.words.push('_');
        let mut chunks: Vec<Chunk> = Vec::new();
        for chunk in chunks_of(text) {
            let (chunk, labelled) = chunk;
            let at = read.words.len() - 1;
            read.push_words(chunk);
            if labelled {
                read.labelled.push(at);
            }
            chunks.push(Chunk {
                text: trimmed(chunk).to_string(),
                at,
                labelled,
            });
        }
        let is_loud = !text.contains(char::is_lowercase);
        read.has_a_capital_code = chunks.iter().any(|chunk| {
            let ends = |name| {
                let ending = chunk.text.strip_prefix(name);
                ending.is_some_and(|ending| !ending.starts_with(char::is_uppercase))
            };
            ends("PIN") || ends("PUK") || ends("TAN") && !is_loud
        });
        let is_personal = |chunk: &&Chunk| PERSONAL.contains(&chunk.text.as_str());
        read.capitals = chunks.iter().filter(is_personal).map(|c| c.at).collect();
        read.values = values(&chunks);
        read.letters = vec![0; 1 << 10];
        for c in read.words.chars() {
            let c = u32::from(c) as usize & 0xffff;
            read.letters[c >> 6] |= 1 << (c & 63);
        }
        read
    }

    /// The words of one chunk. A letter that is a block starts no new word
    /// after another one: "PIN码" is `_pin_码_`.
    fn push_words(&mut self, chunk: &str) {
        let mut last = None;
        for c in chunk.chars() {
            let is_mark = |c: char| matches!(c, '\u{300}'..='\u{36f}' | '\u{900}'..='\u{dff}');
            if !c.is_alphanumeric() && !(last.is_some() && is_mark(c)) {
                if last.take().is_some() {
                    self.words.push('_');
                }
                continue;
            }
            if last.is_some_and(|last| is_block(last) != is_block(c)) {
                self.words.push('_');
            }
            push_folded(&mut self.words, c);
            last = Some(c);
        }
        if last.is_some() {
            self.words.push('_');
        }
    }

    fn may_have(&self, word: &str) -> bool {
        word.chars().all(|c| {
            let c = u32::from(c) as usize & 0xffff;
            self.letters[c >> 6] & 1 << (c & 63) != 0
        })
    }

    fn has_any(&self, words: &[&str]) -> bool {
        each(words).any(|word| self.may_have(word) && self.words.contains(word))
    }

    /// Turkish "parola" is a password, Italian "parola" a word.
    fn speaks_of_a_turkish_password(&self) -> bool {
        self.words.match_indices("_parola").any(|(at, word)| {
            let before = self.words[..at].rsplit('_').next().unwrap_or_default();
            let ending = self.words[at + word.len()..].split('_').next();
            !ITALIAN_BEFORE.contains(&before) && !ending.is_some_and(|e| e.starts_with("cc"))
        })
    }

    /// Whether one of `words` has a value within `near` bytes and doesn't
    /// belong to a harmless phrase.
    fn has_beside_a_value(&self, words: &[&str], near: usize) -> bool {
        if self.values.is_empty() {
            return false;
        }
        let harmless: Vec<&str> = each(HARMLESS)
            .filter(|words| self.may_have(words))
            .collect();
        let words = each(words).filter(|word| self.may_have(word));
        let mut places = words.flat_map(|word| self.words.match_indices(word));
        places.any(|(at, word)| {
            let start = at + word.len() - word.trim_start_matches('_').len();
            let word = start..at + word.trim_end_matches('_').len();
            self.has_value_near(at, near)
                && !harmless.iter().any(|phrase| self.is_part_of(&word, phrase))
        })
    }

    /// Whether `phrase` is in the text where `word` is.
    fn is_part_of(&self, word: &Range<usize>, phrase: &str) -> bool {
        let start = word.start.saturating_sub(phrase.len());
        let end = self.words.len().min(word.end + phrase.len());
        let around = &self.words.as_bytes()[start..end];
        let mut places = around.windows(phrase.len()).enumerate();
        places.any(|(at, part)| {
            let at = start + at;
            part == phrase.as_bytes() && at < word.end && word.start < at + phrase.len()
        })
    }

    fn has_value_near(&self, at: usize, near: usize) -> bool {
        let next = self.values.partition_point(|value| *value < at);
        let around = &self.values[next.saturating_sub(1)..self.values.len().min(next + 1)];
        around.iter().any(|value| value.abs_diff(at) <= near)
    }

    fn weak_labels(&self) -> bool {
        !self.labelled.is_empty()
            && each(LABELS).any(|label| {
                let ends = self.words.match_indices(label);
                let mut ends = ends.map(|(at, _)| at + label.len() - 1);
                ends.any(|end| self.labelled.binary_search(&end).is_ok())
            })
    }
}

/// Numbers of a person in capitals: in the United States, Spain, Portugal,
/// Brazil, the Netherlands.
const PERSONAL: &[&str] = &["SSN", "DNI", "NIE", "NIF", "CPF", "BSN"];

const ITALIAN_BEFORE: &[&str] = &[
    "la", "una", "di", "della", "alla", "sulla", "nella", "dalla", "ogni", "questa", "quella",
    "sua", "mia", "tua", "nostra", "vostra", "loro", "in", "ultima", "prima", "seconda", "bella",
    "sola", "a", "per", "che", "nessuna", "qualche", "singola", "stessa",
];

/// The text without spaces and quotes, and where a script without spaces
/// meets another one. With each: whether a colon or an equals sign stands
/// before it.
fn chunks_of(text: &str) -> Vec<(&str, bool)> {
    let mut chunks = Vec::new();
    let mut start = None;
    let mut labelled = false;
    let mut last = ' ';
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let next = chars.peek().map_or(' ', |(_, next)| *next);
        // Not "14:30" and "https://".
        let is_label = matches!(c, '=' | '：' | ':')
            && !(last.is_ascii_digit() && next.is_ascii_digit())
            && next != '/';
        let is_gap = c.is_whitespace()
            || is_label
            || matches!(
                c,
                '"' | '“' | '”' | '„' | '«' | '»' | '(' | ')' | '[' | ']' | '{' | '}'
            )
            || matches!(
                c,
                '<' | '>' | '、' | '。' | ',' | '，' | '；' | ';' | '「' | '」' | '『' | '』'
            ) && !(last.is_ascii_digit() && next.is_ascii_digit());
        if is_gap || (start.is_some() && is_block(last) != is_block(c)) {
            if let Some(start) = start.take() {
                chunks.push((&text[start..at], labelled));
                labelled = false;
            }
        }
        if is_label {
            labelled = true;
        }
        if !is_gap && start.is_none() {
            start = Some(at);
        }
        last = c;
    }
    if let Some(start) = start {
        chunks.push((&text[start..], labelled));
    }
    chunks
}

/// Without the marks around it, but with those a password can end with.
fn trimmed(chunk: &str) -> &str {
    let chunk = chunk.trim_start_matches(|c: char| !c.is_alphanumeric() && !"$€£¥₺#+".contains(c));
    chunk.trim_end_matches(|c: char| !c.is_alphanumeric() && !"$€£¥₺%".contains(c))
}

/// Where in the words something begins that can be a password or a code:
/// at least four characters with a digit, but not a date, a time, an
/// amount, a year or an address.
fn values(chunks: &[Chunk]) -> Vec<usize> {
    let mut values = Vec::new();
    let mut i = 0;
    while i < chunks.len() {
        let chunk = &chunks[i];
        let digits = |i: usize| -> Option<&str> {
            let text = chunks.get(i)?.text.as_str();
            text.bytes().all(|b| b.is_ascii_digit()).then_some(text)
        };
        // "55 91 03" is one value.
        let mut joined = String::new();
        let mut groups = 0;
        while let Some(group) = digits(i + groups).filter(|group| (2..=4).contains(&group.len())) {
            joined.push_str(group);
            groups += 1;
        }
        let first = chunk.text.len();
        let thousands = first < 3 || joined.ends_with("000");
        let in_thousands = thousands && (1..groups).all(|n| chunks[i + n].text.len() == 3);
        let next = chunks
            .get(i + groups.max(1))
            .map_or("", |chunk| &chunk.text);
        if groups > 1 {
            if joined.len() >= 4 && !in_thousands && !is_unit(next) {
                values.push(chunk.at);
            }
            i += groups;
            continue;
        }
        let before = i.checked_sub(1).map(|before| chunks[before].text.as_str());
        if can_be_a_secret(&chunk.text) && !is_unit(next) {
            let is_year = digits(i).is_some_and(is_year);
            if !is_year || chunk.labelled || before.is_some_and(says_what_it_is) {
                values.push(chunk.at);
            }
        }
        i += 1;
    }
    values
}

fn is_year(digits: &str) -> bool {
    digits.len() == 4 && (digits.starts_with("19") || digits.starts_with("20"))
}

/// Words before a value: "the code is 2024", but not "in 2024".
fn says_what_it_is(word: &str) -> bool {
    const WORDS: &[&str] = &[
        "is", "to", "was", "now", "ist", "lautet", "auf", "jetzt", "est", "es", "è", "é", "ora",
        "ahora", "agora", "jest", "to", "je", "är", "er", "on", "olarak", "artık", "是", "为",
        "為", "は", "이", "—", "–", "-",
    ];
    WORDS.contains(&word.to_lowercase().as_str()) || word.ends_with(['是', '为', '為', '成', 'は'])
}

fn is_unit(word: &str) -> bool {
    const UNITS: &[&str] = &[
        "€",
        "$",
        "£",
        "¥",
        "₺",
        "%",
        "eur",
        "euro",
        "euros",
        "usd",
        "dollars",
        "gbp",
        "chf",
        "tl",
        "try",
        "lira",
        "zł",
        "pln",
        "kč",
        "czk",
        "sek",
        "nok",
        "dkk",
        "руб",
        "рублей",
        "yuan",
        "yen",
        "yens",
        "percent",
        "prozent",
        "元",
        "円",
        "人",
        "年",
        "月",
        "원",
        "명",
        "년",
        "km",
        "kg",
        "m",
        "mm",
        "cm",
        "kwh",
        "mb",
        "gb",
        "tb",
        "people",
        "users",
        "characters",
        "words",
        "hours",
        "minutes",
        "days",
    ];
    let word = word.to_lowercase();
    let block = word.chars().next().filter(|c| is_block(*c));
    UNITS.contains(&word.as_str())
        || block.is_some_and(|c| UNITS.contains(&c.encode_utf8(&mut [0; 4]).to_string().as_str()))
}

fn can_be_a_secret(text: &str) -> bool {
    let is_digit = |b: u8| b.is_ascii_digit();
    let digits = text.bytes().filter(|b| is_digit(*b)).count();
    if text.chars().count() < 4 || digits == 0 || text.contains("://") || text.contains('@') {
        return false;
    }
    if text.starts_with("www.") {
        return false;
    }
    let parts: Vec<&str> = text.split(|c: char| !c.is_alphanumeric()).collect();
    let signs: Vec<char> = text.chars().filter(|c| !c.is_alphanumeric()).collect();
    let numeric = |part: &&str| part.bytes().all(is_digit);
    let only = |allowed: &str| signs.iter().all(|sign| allowed.contains(*sign));
    if parts.iter().all(numeric) {
        if signs.is_empty() {
            return true;
        }
        let years = parts.iter().filter(|part| is_year(part)).count();
        // An amount, a time, a date, a version, a fraction, a period.
        let is_plain = only(",.%$€£¥₺+") || only(":+") || only("/") || only("–") || years > 0;
        // The combination of a lock can have three digits: 7-0-3.
        return !is_plain && (digits >= 4 || parts.len() == 3 && only("-"));
    }
    let letters: String = text.chars().filter(|c| c.is_alphabetic()).collect();
    let letters = letters.to_lowercase();
    let is_measure = text.starts_with(|c: char| c.is_ascii_digit() || "$€£¥₺#+".contains(c))
        && MEASURES.contains(&letters.as_str());
    let is_file = text.rsplit_once('.').is_some_and(|(name, ending)| {
        (2..=4).contains(&ending.len()) && !name.is_empty() && !ending.bytes().any(is_digit)
    });
    let is_time_stamp = parts.len() > 2 && is_year(parts[0]) && letters.len() <= 2;
    !is_measure && !is_file && !is_time_stamp && !matches!(letters.as_str(), "covid" | "sars")
}

/// Endings that make a number an amount: "12.5kg", "20th", "1080p".
const MEASURES: &[&str] = &[
    "th",
    "st",
    "nd",
    "rd",
    "ste",
    "s",
    "hr",
    "hrs",
    "k",
    "m",
    "km",
    "kg",
    "g",
    "mg",
    "l",
    "ml",
    "mm",
    "cm",
    "h",
    "min",
    "sec",
    "ms",
    "kb",
    "mb",
    "gb",
    "tb",
    "mbit",
    "gbit",
    "px",
    "p",
    "hz",
    "khz",
    "mhz",
    "ghz",
    "w",
    "kw",
    "kwh",
    "v",
    "a",
    "mah",
    "am",
    "pm",
    "x",
    "c",
    "f",
    "e",
    "er",
    "ers",
    "bn",
    "mio",
    "eur",
    "usd",
    "tl",
    "chf",
    "gbp",
    "ème",
    "eme",
    "de",
    "da",
    "te",
    "ta",
    "den",
    "dan",
    "teki",
    "daki",
    "yılında",
];

/// An address with a login in it, or a key that names its service.
fn lets_in(word: &str) -> bool {
    let has_login = word.split_once("://").is_some_and(|(_, rest)| {
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        host.rsplit_once('@')
            .is_some_and(|(login, _)| login.contains(':'))
    });
    let mut queries = word.split(['?', '&', '#']).skip(1);
    let has_token = word.contains("://")
        && queries.any(|query| {
            let (name, value) = query.split_once('=').unwrap_or_default();
            let name = name.to_ascii_lowercase();
            let secret = [
                "token",
                "key",
                "secret",
                "sig",
                "signature",
                "code",
                "auth",
                "pw",
            ];
            value.len() >= 6 && secret.iter().any(|word| name.ends_with(word))
        });
    const BEGINNINGS: &[&str] = &[
        "sk-",
        "sk_",
        "pk_",
        "rk_",
        "ghp_",
        "gho_",
        "ghs_",
        "github_pat_",
        "glpat-",
        "xox",
        "AKIA",
        "ASIA",
        "AIza",
        "eyJ",
        "SG.",
        "hf_",
        "npm_",
        "dop_v1_",
        "ya29.",
    ];
    let word = word.trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
    let has_key = word.len() >= 16
        && word.contains(|c: char| c.is_ascii_digit())
        && BEGINNINGS.iter().any(|begin| word.starts_with(begin));
    has_login || has_token || has_key
}

/// What people make up as a password: "Winter!24reifen", "sunflower88",
/// "blue-horse-42". Ordinary texts have next to no words of this shape.
fn is_password(word: &str) -> bool {
    let word = word.trim_matches(|c: char| !c.is_alphanumeric());
    let is_digit = |c: char| c.is_ascii_digit();
    // Capitals only: a number of an invoice, a flight, a form.
    let has_letters = word.contains(char::is_lowercase);
    if word.chars().count() < 8 || !word.contains(is_digit) || !has_letters {
        return false;
    }
    let has = |signs: &[char]| word.contains(signs);
    if !word.chars().all(|c| u32::from(c) < 0x250)
        || has(&['/', '.', '=', '<', '>', '{', ';', '@', '"', ','])
        || word.contains("&#")
    {
        return false;
    }
    if has(&['!', '#', '$', '%', '^', '&', '*', '~', '?', '+']) {
        return true;
    }
    let parts: Vec<&str> = word.split('-').collect();
    if parts.len() > 1 {
        let is_word =
            |part: &&&str| part.chars().count() >= 4 && part.chars().all(char::is_alphabetic);
        // Not "35-hour-week".
        return parts.iter().filter(is_word).count() >= 2 && is_word(&&parts[0]);
    }
    let end = word.trim_end_matches(is_digit);
    let digits = word.len() - end.len();
    let name: String = word.chars().take_while(|c| c.is_alphabetic()).collect();
    let is_name = PRODUCTS.contains(&name.to_lowercase().as_str());
    if !end.contains(is_digit) {
        // "sunflower88", not "page7".
        return word.chars().all(char::is_alphanumeric) && (2..=4).contains(&digits) && !is_name;
    }
    // "Welcome2Hell0": digits between letters.
    let words = word
        .split(is_digit)
        .filter(|part| part.chars().count() >= 3);
    words.count() >= 2 && !is_name && word.chars().all(char::is_alphanumeric)
}

/// Names that are written with a number.
const PRODUCTS: &[&str] = &[
    "windows",
    "office",
    "iphone",
    "android",
    "galaxy",
    "playstation",
    "firefox",
    "chrome",
    "python",
    "angular",
    "covid",
    "directx",
    "photoshop",
    "chapter",
    "kapitel",
    "figure",
    "section",
    "version",
    "article",
    "exchange",
    "sharepoint",
    "autocad",
    "postgres",
    "oracle",
];

/// Whether a sentence holds something that belongs to one person or
/// account: a number of a card, an account or a person, a phone number, a
/// mail address, a key. Then this sentence isn't kept, nor the whole text.
pub fn has_private_data(text: &str) -> bool {
    let text = plain(text);
    text.split(|c: char| c.is_whitespace() || "\"“”„«»(),;，；、。<>".contains(c))
        .any(|word| is_mail_address(word) || is_key(word))
        || has_private_number(&text)
}

fn is_mail_address(word: &str) -> bool {
    word.split_once('@').is_some_and(|(name, host)| {
        let ends = |c: char| c.is_alphanumeric();
        name.ends_with(ends)
            && host.starts_with(ends)
            && host
                .split_once('.')
                .is_some_and(|(_, rest)| rest.starts_with(ends))
    })
}

/// Letters and digits as nobody writes them by hand.
fn is_key(word: &str) -> bool {
    let parts = word.split(|c: char| !c.is_ascii_alphanumeric());
    let parts: Vec<&str> = parts.filter(|part| !part.is_empty()).collect();
    let mixed = |part: &&&str| {
        part.len() >= 4
            && part.contains(|c: char| c.is_ascii_digit())
            && part.contains(|c: char| c.is_ascii_alphabetic())
    };
    let count = parts.iter().filter(mixed).count();
    let alone = |part: &&str| {
        let digits = part.split(|c: char| !c.is_ascii_digit());
        let places = digits.filter(|run| !run.is_empty()).count();
        let has = |kind: fn(&char) -> bool| part.chars().any(|c| kind(&c));
        let both = has(char::is_ascii_lowercase) && has(char::is_ascii_uppercase);
        part.len() >= 12 && both && places > 0
            || part.len() >= 16
                && places > 1
                && part.len() > 2 * places
                && part.contains(|c: char| c.is_ascii_alphabetic())
    };
    let is_even = parts.iter().all(|part| part.len() == parts[0].len());
    parts.iter().any(alone)
        || count >= 2 && parts.len() >= 3 && is_even
        || count >= 3 && parts.iter().map(|part| part.len()).sum::<usize>() >= 20
}

/// Words beside a phone number.
const PHONE: &[&str] = &[
    "_tel_|telefon|_telephone|_phone|_mobile|_mobil_|mobilnummer|_cell_|_fax|_whatsapp",
    "_cep_|_cepten|_gsm_|_handy|rufnummer|_movil|_celular|_cellulare|_portable_",
    "_telemovel|_telefoon|_komork|_puhelin|_тел_|_телефон|_τηλ|_κινητο|טלפון|هاتف|جوال",
    "फोन|โทร|_dien_thoai|电话|電話|手机|手機|携帯|전화|휴대폰|연락처",
];

fn has_private_number(text: &str) -> bool {
    let is_phone =
        text.bytes().filter(u8::is_ascii_digit).count() >= 7 && Text::read(text).has_any(PHONE);
    numbers(text).iter().any(|number| {
        let digits: Vec<&str> = number.split(|c: char| !c.is_ascii_digit()).collect();
        let groups: Vec<usize> = digits.iter().map(|g| g.len()).filter(|n| *n > 0).collect();
        let count: usize = groups.iter().sum();
        let is_abroad = number.starts_with('+') && count >= 8;
        let is_national = number.trim_start_matches('(').starts_with('0') && count >= 8;
        // (415) 555-0132 and 078-05-1120.
        let is_american = groups == [3, 3, 4] || groups == [3, 2, 4];
        count >= 11 || is_abroad || is_national || is_american || is_phone && count >= 7
    })
}

/// The numbers of a text with their spaces and signs, but not dates, times
/// and amounts, which also part what stands around them.
fn numbers(text: &str) -> Vec<String> {
    let is_sign = |c: char| " .-/()–".contains(c);
    let mut numbers = Vec::new();
    for run in
        text.split(|c: char| !(c.is_ascii_digit() || is_sign(c) || matches!(c, '+' | ',' | ':')))
    {
        let mut number = String::new();
        for word in run.split(' ').filter(|word| !word.is_empty()) {
            if word.starts_with('+') || is_date_or_amount(word) || word.ends_with([',', ':']) {
                let ends = word.ends_with([',', ':']) && !is_date_or_amount(word);
                if ends {
                    number.push(' ');
                    number.push_str(word);
                }
                numbers.push(std::mem::take(&mut number));
                if word.starts_with('+') {
                    number.push_str(word);
                }
                continue;
            }
            // Signs alone, as in "030 - 12 34".
            if !number.is_empty() {
                number.push(' ');
            }
            number.push_str(word);
        }
        numbers.push(number);
    }
    for number in &mut numbers {
        *number = number.trim().to_string();
    }
    numbers.retain(|number| number.contains(|c: char| c.is_ascii_digit()));
    numbers
}

fn is_date_or_amount(word: &str) -> bool {
    let word = word.trim_matches(|c: char| !c.is_ascii_digit());
    let groups: Vec<&str> = word.split(|c: char| !c.is_ascii_digit()).collect();
    let signs: Vec<char> = word.chars().filter(|c| !c.is_ascii_digit()).collect();
    let all = |sign: char| !signs.is_empty() && signs.iter().all(|s| *s == sign);
    let lengths: Vec<usize> = groups.iter().map(|group| group.len()).collect();
    let is_date = |lengths: &[usize]| {
        matches!(lengths, [1 | 2, 1 | 2, 4] | [4, 1 | 2, 1 | 2])
            || matches!(lengths, [1 | 2, 1 | 2, 2])
    };
    let is_time = all(':');
    let is_decimal = matches!(signs[..], ['.' | ',']) && !groups[0].is_empty();
    let last = signs.last().copied();
    let many = signs.len() > 1
        && signs[..signs.len() - 1]
            .iter()
            .all(|s| Some(s) == signs.first().as_ref().copied());
    let is_amount = many
        && matches!(last, Some('.' | ','))
        && matches!(signs[0], '.' | ',')
        && lengths[1..lengths.len() - 1].iter().all(|n| *n == 3);
    is_time
        || is_decimal
        || is_amount
        || (all('.') || all('-') || all('/')) && is_date(&lengths)
        // A period: 2025-2026.
        || lengths == [4, 4] && groups.iter().all(|group| is_year(group))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::corpus;

    const CORPUS: &str = include_str!("../../tests/corpora/memory/secret.toml");

    fn is_kept(text: &str) -> bool {
        !has_credential(text) && !has_private_data(text)
    }

    #[test]
    fn the_corpus_is_sorted_as_the_rules_sort_it() {
        let tables = corpus::texts(CORPUS);
        for (table, kept) in [
            ("found", false),
            ("missed", true),
            ("harmless", true),
            ("skipped", false),
        ] {
            let wrong: Vec<&String> = tables[table]
                .iter()
                .filter(|text| is_kept(text) != kept)
                .collect();
            assert!(wrong.is_empty(), "[{table}] no longer holds: {wrong:#?}");
        }
    }

    #[test]
    fn most_secrets_are_found_and_few_harmless_texts_skipped() {
        let tables = corpus::texts(CORPUS);
        let count = |table: &str| tables[table].len();
        assert!(count("missed") * 10 <= count("found"));
        assert!(count("skipped") * 10 <= count("harmless"));
    }

    #[test]
    fn a_password_may_stand_in_another_line_than_its_word() {
        assert!(has_credential("Kennwort:\nTulpe-Berlin"));
        assert!(has_credential(
            "Here is the Wi-Fi password.\n\nblue horse garden"
        ));
        assert!(has_credential("The gate code changed.\nIt is 4471 now."));
    }

    #[test]
    fn a_weak_word_needs_a_value_close_to_it() {
        assert!(has_credential("The code is 4471."));
        assert!(!has_credential("The code is on the desk."));
        let far = format!(
            "The code is on the desk. {} We sold 4471 tickets.",
            "And so on. ".repeat(20)
        );
        assert!(!has_credential(&far));
        assert!(!has_credential("The zip code is 10115."));
        assert!(has_credential("The zip code is 10115, the door code 4471."));
    }

    #[test]
    fn keys_and_logins_are_credentials_wherever_they_stand() {
        // Put together here, so that no scanner takes this file for a leak.
        let long = "Zm9vYmFyMTIzNDU2Nzg5";
        for text in [
            format!("Use sk-{long} for now."),
            format!("export TOKEN=ghp_{long}"),
            format!("「{}{long}」", "AKIA"),
            "Clone https://tom:tulip@git.example.com/shop.git first.".to_string(),
            "Open https://app.example.com/reset?token=9f8e7d6c5b4a".to_string(),
            format!("-----BEGIN {} KEY-----\nabc", "PRIVATE"),
        ] {
            assert!(has_credential(&text), "{text}");
        }
        assert!(!has_credential(
            "See https://example.com/shop?page=12&sort=price"
        ));
    }

    #[test]
    fn numbers_and_addresses_of_a_person_are_private() {
        for text in [
            "Write to tom@example.com today.",
            "Call (415) 555-0132 after lunch.",
            "Ruf 030 1234567 an.",
            "Mobil 555 91 03",
            "4111 1111 1111 1111",
            "DE89 3704 0044 0532 0130 00",
        ] {
            assert!(has_private_data(text), "{text}");
        }
        for text in [
            "From 14.03.2026 to 2026-04-17, 9:30-11:00.",
            "It cost 1,250,000.50 dollars in 2024-2025.",
            "It is 4096 x 2160 pixels wide.",
            "Ask @tom about it.",
        ] {
            assert!(!has_private_data(text), "{text}");
        }
    }

    #[test]
    fn word_lists_are_written_as_the_text_is_read() {
        for word in each(&[STRONG, WEAK, DOORS, LABELS, HARMLESS, PHONE].concat()) {
            let mut folded = String::new();
            plain(word)
                .chars()
                .for_each(|c| push_folded(&mut folded, c));
            assert_eq!(folded, word);
            assert!(word.chars().any(char::is_alphabetic), "{word:?}");
        }
    }

    #[test]
    fn odd_texts_are_read_without_harm() {
        for text in corpus::odd_texts() {
            has_credential(&text);
            has_private_data(&text);
        }
    }
}
