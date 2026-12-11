//! The card's own words, and the languages they come in.
//!
//! Everything else on a card is the app's: the question, its answers, the
//! follow-up. These five are the card's, so they are all PollBear has to
//! translate. The card does not guess a language. The app wrote the
//! question, so the app says which language the card is in.

/// The words the card supplies itself.
///
/// They start out in English. [`Words::for_language`] gives them in another
/// language that comes built in, and each one can be replaced with a word of
/// your own. Hand the result to
/// [`PollBear::set_words`](crate::PollBear::set_words).
///
/// ```
/// use pollbear::Words;
///
/// let german = Words::for_language("de").expect("German comes built in");
/// let casual = Words::english().skip("Not now").thanks("Cheers");
/// # assert_ne!(german, Words::english());
/// # assert_ne!(casual, Words::english());
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Words {
    pub(crate) survey: String,
    pub(crate) close: String,
    pub(crate) skip: String,
    pub(crate) send: String,
    pub(crate) thanks: String,
}

/// The languages that come built in: each one's tag and its five words, in
/// the order survey, close, skip, send, thanks. Left-to-right languages
/// only, because the card is not laid out the other way round.
///
/// These are the words each language's own apps use for the same things.
/// They have not yet been checked by native speakers.
const LANGUAGES: &[(&str, [&str; 5])] = &[
    (
        "cs",
        ["Průzkum", "Zavřít", "Přeskočit", "Odeslat", "Děkujeme"],
    ),
    (
        "da",
        ["Spørgeundersøgelse", "Luk", "Spring over", "Send", "Tak"],
    ),
    (
        "de",
        ["Umfrage", "Schließen", "Überspringen", "Senden", "Danke"],
    ),
    (
        "el",
        [
            "Έρευνα",
            "Κλείσιμο",
            "Παράλειψη",
            "Αποστολή",
            "Ευχαριστούμε",
        ],
    ),
    ("en", ["Survey", "Close", "Skip", "Send", "Thanks"]),
    ("es", ["Encuesta", "Cerrar", "Omitir", "Enviar", "Gracias"]),
    ("fi", ["Kysely", "Sulje", "Ohita", "Lähetä", "Kiitos"]),
    ("fr", ["Sondage", "Fermer", "Ignorer", "Envoyer", "Merci"]),
    ("hi", ["सर्वेक्षण", "बंद करें", "छोड़ें", "भेजें", "धन्यवाद"]),
    (
        "hu",
        ["Kérdőív", "Bezárás", "Kihagyás", "Küldés", "Köszönjük"],
    ),
    ("id", ["Survei", "Tutup", "Lewati", "Kirim", "Terima kasih"]),
    ("it", ["Sondaggio", "Chiudi", "Salta", "Invia", "Grazie"]),
    (
        "ja",
        [
            "アンケート",
            "閉じる",
            "スキップ",
            "送信",
            "ありがとうございます",
        ],
    ),
    (
        "ko",
        ["설문조사", "닫기", "건너뛰기", "보내기", "감사합니다"],
    ),
    (
        "nb",
        ["Spørreundersøkelse", "Lukk", "Hopp over", "Send", "Takk"],
    ),
    (
        "nl",
        ["Enquête", "Sluiten", "Overslaan", "Verzenden", "Bedankt"],
    ),
    (
        "pl",
        ["Ankieta", "Zamknij", "Pomiń", "Wyślij", "Dziękujemy"],
    ),
    (
        "pt-BR",
        ["Pesquisa", "Fechar", "Pular", "Enviar", "Obrigado"],
    ),
    (
        "pt-PT",
        ["Inquérito", "Fechar", "Ignorar", "Enviar", "Obrigado"],
    ),
    ("ro", ["Sondaj", "Închide", "Omite", "Trimite", "Mulțumim"]),
    (
        "ru",
        ["Опрос", "Закрыть", "Пропустить", "Отправить", "Спасибо"],
    ),
    ("sv", ["Enkät", "Stäng", "Hoppa över", "Skicka", "Tack"]),
    ("th", ["แบบสำรวจ", "ปิด", "ข้าม", "ส่ง", "ขอบคุณ"]),
    ("tr", ["Anket", "Kapat", "Atla", "Gönder", "Teşekkürler"]),
    (
        "uk",
        [
            "Опитування",
            "Закрити",
            "Пропустити",
            "Надіслати",
            "Дякуємо",
        ],
    ),
    ("vi", ["Khảo sát", "Đóng", "Bỏ qua", "Gửi", "Cảm ơn"]),
    ("zh-Hans", ["问卷调查", "关闭", "跳过", "发送", "谢谢"]),
    ("zh-Hant", ["問卷調查", "關閉", "略過", "傳送", "謝謝"]),
];

impl Words {
    /// The words in English, which is what a card uses until it is told
    /// otherwise.
    pub fn english() -> Self {
        Self::from_built_in(&["Survey", "Close", "Skip", "Send", "Thanks"])
    }

    /// The words in a language that comes built in, or `None` if it does
    /// not.
    ///
    /// `tag` names the language the way operating systems do: `"de"`,
    /// `"pt-BR"`, `"zh-Hant"`. Capitals and underscores do not matter, and a
    /// region the card has no words of its own for falls back on the
    /// language: `"de-AT"` and `"de_CH"` are both German.
    ///
    /// ```
    /// use pollbear::Words;
    ///
    /// assert_eq!(Words::for_language("de-AT"), Words::for_language("de"));
    /// assert_eq!(Words::for_language("zh-TW"), Words::for_language("zh-Hant"));
    /// assert!(Words::for_language("tlh").is_none());
    /// ```
    pub fn for_language(tag: &str) -> Option<Self> {
        let wanted = built_in(tag)?;
        LANGUAGES
            .iter()
            .find(|(known, _)| *known == wanted)
            .map(|(_, words)| Self::from_built_in(words))
    }

    /// The tags of the languages that come built in, in alphabetical order.
    pub fn languages() -> impl Iterator<Item = &'static str> {
        LANGUAGES.iter().map(|(tag, _)| *tag)
    }

    /// What a screen reader calls the card. "Survey" in English.
    pub fn survey(mut self, word: impl Into<String>) -> Self {
        replace(&mut self.survey, word.into());
        self
    }

    /// What a screen reader calls the button that closes the card. "Close"
    /// in English.
    pub fn close(mut self, word: impl Into<String>) -> Self {
        replace(&mut self.close, word.into());
        self
    }

    /// The button that leaves a follow-up unanswered. "Skip" in English.
    pub fn skip(mut self, word: impl Into<String>) -> Self {
        replace(&mut self.skip, word.into());
        self
    }

    /// The button that sends what was typed into a follow-up. "Send" in
    /// English.
    pub fn send(mut self, word: impl Into<String>) -> Self {
        replace(&mut self.send, word.into());
        self
    }

    /// What the card says once it has an answer. "Thanks" in English.
    pub fn thanks(mut self, word: impl Into<String>) -> Self {
        replace(&mut self.thanks, word.into());
        self
    }

    fn from_built_in(words: &[&str; 5]) -> Self {
        let [survey, close, skip, send, thanks] = words.map(str::to_owned);
        Self {
            survey,
            close,
            skip,
            send,
            thanks,
        }
    }
}

impl Default for Words {
    fn default() -> Self {
        Self::english()
    }
}

/// Put `new` in place of `word`, tidied. A word with nothing in it is not
/// taken: a button has to say something.
fn replace(word: &mut String, new: String) {
    let new = new.split_whitespace().collect::<Vec<_>>().join(" ");
    if !new.is_empty() {
        *word = new;
    }
}

/// The built-in language that `tag` comes under, if there is one.
fn built_in(tag: &str) -> Option<&'static str> {
    let tag = tag.trim().to_ascii_lowercase().replace('_', "-");
    let mut parts = tag.split('-');
    let language = parts.next().filter(|language| !language.is_empty())?;
    let rest: Vec<&str> = parts.collect();
    let has = |part: &str| rest.contains(&part);
    let wanted = match language {
        // Chinese is written two ways. A tag that names the script settles
        // it; failing that, the places that write the traditional way do.
        "zh" => {
            let traditional =
                has("hant") || (!has("hans") && ["tw", "hk", "mo"].iter().any(|r| has(r)));
            if traditional { "zh-hant" } else { "zh-hans" }
        }
        // Portuguese is Brazil's unless the tag names somewhere else, and
        // everywhere else writes it more as Portugal does.
        "pt" => {
            if rest.is_empty() || has("br") {
                "pt-br"
            } else {
                "pt-pt"
            }
        }
        // Norwegian as most of Norway writes it.
        "no" => "nb",
        // An older tag for Indonesian, still handed out by some systems.
        "in" => "id",
        other => other,
    };
    LANGUAGES
        .iter()
        .map(|(known, _)| *known)
        .find(|known| known.eq_ignore_ascii_case(wanted))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(tag: &str, pick: fn(&Words) -> &String) -> String {
        pick(&Words::for_language(tag).unwrap_or_else(|| panic!("{tag} is not built in"))).clone()
    }

    #[test]
    fn a_card_is_in_english_until_told_otherwise() {
        let words = Words::default();
        assert_eq!(words, Words::english());
        assert_eq!(
            [
                &words.survey,
                &words.close,
                &words.skip,
                &words.send,
                &words.thanks
            ],
            ["Survey", "Close", "Skip", "Send", "Thanks"]
        );
        assert_eq!(Words::for_language("en"), Some(Words::english()));
    }

    #[test]
    fn every_language_has_all_five_words() {
        for (tag, words) in LANGUAGES {
            for word in words {
                assert!(!word.trim().is_empty(), "{tag} is missing a word");
                assert_eq!(word.trim(), *word, "{tag}: {word:?} has stray spaces");
            }
        }
    }

    #[test]
    fn the_languages_are_listed_once_each_in_order() {
        let tags: Vec<&str> = Words::languages().collect();
        let mut sorted = tags.clone();
        sorted.sort_by_key(|tag| tag.to_ascii_lowercase());
        sorted.dedup();
        assert_eq!(tags, sorted);
        assert_eq!(tags.len(), 28);
        // Every tag in the list finds its own words.
        for tag in tags {
            assert!(
                Words::for_language(tag).is_some(),
                "{tag} does not find itself"
            );
        }
    }

    #[test]
    fn no_built_in_language_is_written_right_to_left() {
        // The card is not laid out the other way round, so these stay out
        // until it is.
        for tag in ["ar", "he", "iw", "fa", "ur"] {
            assert!(Words::for_language(tag).is_none(), "{tag} is built in");
        }
    }

    #[test]
    fn a_tag_is_read_whatever_its_capitals_and_separators() {
        assert_eq!(word("DE", |w| &w.skip), "Überspringen");
        assert_eq!(word(" de ", |w| &w.skip), "Überspringen");
        assert_eq!(word("pt_br", |w| &w.skip), "Pular");
        assert_eq!(word("ZH-hant", |w| &w.send), "傳送");
    }

    #[test]
    fn a_region_without_words_of_its_own_gets_its_language() {
        assert_eq!(Words::for_language("de-AT"), Words::for_language("de"));
        assert_eq!(Words::for_language("es-MX"), Words::for_language("es"));
        assert_eq!(Words::for_language("fr-CA"), Words::for_language("fr"));
        assert_eq!(Words::for_language("en-GB"), Some(Words::english()));
    }

    #[test]
    fn portuguese_is_brazils_unless_the_tag_says_elsewhere() {
        assert_eq!(word("pt", |w| &w.skip), "Pular");
        assert_eq!(word("pt-BR", |w| &w.skip), "Pular");
        assert_eq!(word("pt-PT", |w| &w.skip), "Ignorar");
        assert_eq!(word("pt-AO", |w| &w.skip), "Ignorar");
    }

    #[test]
    fn chinese_goes_by_script_and_then_by_place() {
        assert_eq!(word("zh", |w| &w.close), "关闭");
        assert_eq!(word("zh-CN", |w| &w.close), "关闭");
        assert_eq!(word("zh-Hans", |w| &w.close), "关闭");
        assert_eq!(word("zh-TW", |w| &w.close), "關閉");
        assert_eq!(word("zh-HK", |w| &w.close), "關閉");
        assert_eq!(word("zh-Hant-TW", |w| &w.close), "關閉");
        // The script wins over the place.
        assert_eq!(word("zh-Hans-HK", |w| &w.close), "关闭");
    }

    #[test]
    fn older_and_broader_tags_find_their_language() {
        assert_eq!(Words::for_language("no"), Words::for_language("nb"));
        assert_eq!(Words::for_language("in"), Words::for_language("id"));
    }

    #[test]
    fn an_unknown_or_empty_tag_finds_nothing() {
        for tag in ["", "  ", "-", "xx", "tlh", "nn"] {
            assert!(
                Words::for_language(tag).is_none(),
                "{tag:?} found something"
            );
        }
    }

    #[test]
    fn a_word_can_be_replaced_and_is_tidied() {
        let words = Words::english().skip("  Not   now ").thanks("Cheers");
        assert_eq!(words.skip, "Not now");
        assert_eq!(words.thanks, "Cheers");
        assert_eq!(words.send, "Send");
    }

    #[test]
    fn a_word_with_nothing_in_it_is_not_taken() {
        let words = Words::english().send("").close("   ").survey("\n");
        assert_eq!(words, Words::english());
    }
}
