//! Which looks are taken at a picture until its text is known.
//!
//! A *look* is one call of the engine. Most pictures need one, none gets more
//! than six. Further looks are only taken for a reason that shows in the
//! result so far: characters nobody can read, another language, letters that no
//! word covers.

use std::sync::atomic::{AtomicBool, Ordering};

use super::languages::{letters_of, one_per_script, ranked, together_with};
use super::picture::{inside, prepare, Contrast};
use super::{
    languages, layout, Area, Engine, Grey, OcrLine, OcrWord, Quality, ScreenText, ScreenTextError,
};

/// Letters a text must have before its detected language is believed.
const ENOUGH_LETTERS: usize = 40;
/// The same for a language of the user that can't be read here.
const FEW_LETTERS: usize = 10;
/// Uncovered letters that are worth another look, and afterwards a note.
const LEFT_OVER: usize = 4;
/// From here on a language that is only likely is believed too, if the text has
/// letters that English lacks.
const MANY_LETTERS: usize = 100;
/// Scripts tried one after the other when the engine takes one language and
/// doesn't say how sure it is.
const MOST_SCRIPTS: usize = 3;
/// Groups of other languages tried when the user's own can't read the text.
const MOST_GROUPS: usize = 2;

/// When to stop.
pub struct Watch<'a> {
    pub cancelled: &'a AtomicBool,
    /// The time for all looks together is over.
    pub time_over: &'a dyn Fn() -> bool,
}

/// What the engine is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Look {
    /// The whole picture with one decision about light and dark.
    Normal,
    /// The same for what lies inside the outermost shape: a button.
    Inside,
    /// Every pixel by its distance to the background around it.
    Local,
}

/// The decisions below only need these two answers, so they can be tested with
/// recorded ones.
pub(super) trait Eyes {
    /// `None` if there is nothing to look at.
    fn look(
        &mut self,
        look: Look,
        languages: &[String],
    ) -> Result<Option<Vec<OcrLine>>, ScreenTextError>;

    /// Letters standing in rows that none of the lines covers.
    fn unread(&mut self, lines: &[OcrLine]) -> usize;

    /// Numbers that look different from what was read.
    fn misread_numbers(&mut self, lines: &[OcrLine]) -> usize;
}

pub(super) struct PictureAndEngine<'a> {
    picture: &'a Grey,
    scale: f32,
    engine: &'a mut dyn Engine,
    /// Measured once, needed on every picture and by the local look.
    contrast: Option<Contrast>,
}

impl<'a> PictureAndEngine<'a> {
    pub fn new(picture: &'a Grey, scale: f32, engine: &'a mut dyn Engine) -> Self {
        Self {
            picture,
            scale,
            engine,
            contrast: None,
        }
    }

    fn contrast(&mut self) -> &Contrast {
        self.contrast
            .get_or_insert_with(|| Contrast::new(self.picture, self.scale))
    }
}

impl Eyes for PictureAndEngine<'_> {
    fn look(
        &mut self,
        look: Look,
        languages: &[String],
    ) -> Result<Option<Vec<OcrLine>>, ScreenTextError> {
        let max_side = self.engine.max_side();
        let of = |area: Area| prepare(self.picture, area, self.scale, max_side);
        let prepared = match look {
            Look::Normal => of(self.picture.area()),
            Look::Inside => match inside(self.picture, self.scale) {
                Some(area) => of(area),
                None => return Ok(None),
            },
            Look::Local => self.contrast().picture(max_side),
        };
        let lines = self.engine.recognise(&prepared.picture, languages)?;
        Ok(Some(prepared.to_original(lines)))
    }

    fn unread(&mut self, lines: &[OcrLine]) -> usize {
        self.contrast().unread(lines)
    }

    fn misread_numbers(&mut self, lines: &[OcrLine]) -> usize {
        self.contrast().misread_numbers(lines)
    }
}

/// What the engine can do.
pub(super) struct Abilities {
    pub installed: Vec<String>,
    pub at_once: usize,
    pub tells_quality: bool,
}

/// Read the text in `picture`. `scale` is pixels per point.
pub fn read(
    picture: &Grey,
    scale: f32,
    preferred: &[String],
    engine: &mut dyn Engine,
    watch: &Watch,
) -> Result<ScreenText, ScreenTextError> {
    let abilities = Abilities {
        installed: engine.installed()?,
        at_once: engine.at_once().max(1),
        tells_quality: engine.tells_quality(),
    };
    let mut eyes = PictureAndEngine::new(picture, scale, engine);
    decide(&mut eyes, preferred, &abilities, watch)
}

pub(super) fn decide(
    eyes: &mut dyn Eyes,
    preferred: &[String],
    abilities: &Abilities,
    watch: &Watch,
) -> Result<ScreenText, ScreenTextError> {
    if abilities.installed.is_empty() {
        return Err(ScreenTextError::NoLanguages);
    }
    let mut reading = Reading {
        eyes,
        abilities,
        watch,
        lines: Vec::new(),
        looks: Vec::new(),
        looked_for: Vec::new(),
        not_installed: None,
        missing: false,
        doubtful: false,
        stacks: false,
    };
    let outcome = reading.look_until_read(preferred);
    tracing::info!(
        looks = ?reading.looks,
        words = reading.lines.iter().map(|l| l.words.len()).sum::<usize>(),
        complete = outcome.is_ok(),
        "screen text recognised"
    );
    match outcome {
        // What was read so far is worth more than "took too long".
        Err(ScreenTextError::TimedOut) if !reading.lines.is_empty() => reading.missing = true,
        other => other?,
    }
    reading.finish()
}

struct Reading<'a> {
    eyes: &'a mut dyn Eyes,
    abilities: &'a Abilities,
    watch: &'a Watch<'a>,
    /// The best reading so far.
    lines: Vec<OcrLine>,
    looks: Vec<Look>,
    looked_for: Vec<String>,
    not_installed: Option<String>,
    missing: bool,
    /// Whatever the last reading looks like.
    doubtful: bool,
    /// Numbers below each other came as one word, which says none of them.
    stacks: bool,
}

impl Reading<'_> {
    fn look(&mut self, look: Look, languages: &[String]) -> Result<Vec<OcrLine>, ScreenTextError> {
        if self.watch.cancelled.load(Ordering::Acquire) {
            return Err(ScreenTextError::Cancelled);
        }
        if (self.watch.time_over)() {
            return Err(ScreenTextError::TimedOut);
        }
        let lines = match self.eyes.look(look, languages) {
            Ok(Some(lines)) => lines,
            Ok(None) => return Ok(Vec::new()),
            Err(error @ ScreenTextError::Failed(_)) if !self.lines.is_empty() => {
                // An extra look that breaks down must not cost the text of the
                // looks before it.
                tracing::warn!(?look, ?error, "extra look failed");
                Vec::new()
            }
            Err(error) => return Err(error),
        };
        self.looks.push(look);
        if look != Look::Local {
            self.stacks = has_stacked_digits(&lines);
        }
        for code in languages {
            if !self.looked_for.contains(code) {
                self.looked_for.push(code.clone());
            }
        }
        Ok(layout::clean(lines))
    }

    fn look_until_read(&mut self, preferred: &[String]) -> Result<(), ScreenTextError> {
        let ranked = ranked(preferred, &self.abilities.installed);
        let mut languages = if self.abilities.tells_quality {
            self.first_languages(&ranked)?
        } else {
            self.script_with_most_letters(&ranked)?
        };

        // Another language? Every engine reads letters like ğ and ß better if
        // it is told the language first.
        let text = readable_text(&self.lines);
        let detected = detect(&text).filter(|found| found.letters >= ENOUGH_LETTERS);
        let installed = &self.abilities.installed;
        match detected {
            Some(Detected { code, .. }) if installed.iter().any(|c| c == code) => {
                if self.abilities.at_once != usize::MAX
                    && code != "en"
                    && languages.first().is_none_or(|first| first != code)
                {
                    let mut better = together_with(code, &languages, &text);
                    better.truncate(self.abilities.at_once);
                    let again = self.look(Look::Normal, &better)?;
                    // A little less is no loss: with the right language the
                    // engine no longer takes icons for letters of another one.
                    if 10 * Count::of(&again).readable >= 9 * Count::of(&self.lines).readable {
                        self.lines = again;
                        languages = better;
                    }
                }
            }
            detected => {
                let certain = detected.filter(|found| found.certain);
                self.not_installed = certain
                    .map(|found| found.code.to_string())
                    .or_else(|| unreadable_language_of_the_user(&text, preferred, installed));
            }
        }

        // Only a frame seen? The outline of a button makes the engine take the
        // word on it for a drawing.
        let read = Count::of(&self.lines);
        if read.total == 0 || read.is_unreadable() {
            let lines = self.look(Look::Inside, &languages)?;
            if Count::of(&lines).readable > read.readable {
                self.lines = lines;
            }
        }

        // Letters left over? White on a coloured bubble, grey on black.
        if self.eyes.unread(&self.lines) >= LEFT_OVER {
            self.missing = true;
            let lines = self.look(Look::Local, &languages)?;
            // Also if the words in question give way to better ones: around
            // them there may be more of that kind.
            self.doubtful = Count::of(&self.lines).is_doubtful();
            add_new_words(&mut self.lines, lines);
            self.missing = self.eyes.unread(&self.lines) >= LEFT_OVER;
        }
        Ok(())
    }

    /// The user's languages; if fewer than half of the characters are readable
    /// with them, other installed ones. The usual reason is another script, so
    /// one language of each comes first.
    fn first_languages(&mut self, ranked: &[String]) -> Result<Vec<String>, ScreenTextError> {
        let at_once = self.abilities.at_once.min(ranked.len());
        let (first, rest) = ranked.split_at(at_once);
        self.lines = self.look(Look::Normal, first)?;
        let mut read = Count::of(&self.lines);
        let tried = one_per_script(first);
        let mut others = one_per_script(rest);
        others.retain(|code| {
            let script = languages::script(code);
            tried.iter().all(|t| languages::script(t) != script)
        });
        let left: Vec<String> = rest
            .iter()
            .filter(|c| !others.contains(c))
            .cloned()
            .collect();
        others.extend(left);
        for group in others.chunks(at_once).take(MOST_GROUPS) {
            if !read.is_unreadable() {
                break;
            }
            let lines = self.look(Look::Normal, group)?;
            let new = Count::of(&lines);
            if new.readable > read.readable {
                self.lines = lines;
                read = new;
                if !read.is_unreadable() {
                    return Ok(group.to_vec());
                }
            }
        }
        // Whatever makes it readable after this, it isn't the language.
        Ok(first.to_vec())
    }

    /// The engine takes one language and always sounds sure. With the wrong
    /// script it reads little, so the reading with the most letters wins.
    fn script_with_most_letters(
        &mut self,
        ranked: &[String],
    ) -> Result<Vec<String>, ScreenTextError> {
        let mut best: Option<(usize, String)> = None;
        for code in one_per_script(ranked).into_iter().take(MOST_SCRIPTS) {
            let lines = self.look(Look::Normal, std::slice::from_ref(&code))?;
            let letters = lines
                .iter()
                .flat_map(|l| l.words.iter())
                .map(|w| letters_of(&code, &w.text))
                .sum::<usize>();
            // The earlier one wins within 10 %.
            if best
                .as_ref()
                .is_none_or(|(most, _)| 10 * letters > 11 * most)
            {
                self.lines = lines;
                best = Some((letters, code));
            }
        }
        Ok(best.into_iter().map(|(_, code)| code).collect())
    }

    fn finish(self) -> Result<ScreenText, ScreenTextError> {
        let nothing = ScreenTextError::NothingFound {
            looked_for: self.looked_for,
        };
        let read = Count::of(&self.lines);
        if read.total == 0 {
            return Err(nothing);
        }
        if read.is_unreadable() {
            return Err(ScreenTextError::Unreadable {
                installed: self.abilities.installed.clone(),
            });
        }
        let text = layout::text(&self.lines);
        if text.trim().is_empty() {
            return Err(nothing);
        }
        let knows = |code: &str| self.abilities.installed.iter().any(|c| c == code);
        let doubtful = self.doubtful
            || read.is_doubtful()
            || is_garbled(&self.lines)
            || layout::has_garbled_column(&self.lines)
            || self.eyes.misread_numbers(&self.lines) > 0
            || layout::runs_downwards(&self.lines)
            || !self.abilities.tells_quality && !knows("zh") && is_hardly_japanese(&text);
        Ok(ScreenText {
            text,
            doubtful,
            missing: self.missing || self.stacks,
            not_installed: self.not_installed,
        })
    }
}

/// Characters of a reading.
struct Count {
    total: usize,
    /// In words with a letter or digit that the engine is sure of.
    readable: usize,
    doubtful: usize,
}

impl Count {
    fn of(lines: &[OcrLine]) -> Self {
        let mut count = Self {
            total: 0,
            readable: 0,
            doubtful: 0,
        };
        for word in lines.iter().flat_map(|l| l.words.iter()) {
            let chars = word.text.chars().count();
            count.total += chars;
            if is_readable(word) {
                count.readable += chars;
            }
            if matches!(word.quality, Quality::Doubtful | Quality::Bad) {
                count.doubtful += chars;
            }
        }
        count
    }

    fn is_doubtful(&self) -> bool {
        10 * self.doubtful >= self.total
    }

    /// Fewer than half of the characters can be read.
    fn is_unreadable(&self) -> bool {
        2 * self.readable < self.total
    }
}

fn is_readable(word: &OcrWord) -> bool {
    word.quality.is_readable() && layout::has_content(word)
}

/// Icons below each other are no loss, numbers are.
fn has_stacked_digits(lines: &[OcrLine]) -> bool {
    let em = layout::font_size(lines).unwrap_or(f64::INFINITY);
    let mut words = lines.iter().flat_map(|l| l.words.iter());
    words.any(|w| layout::is_stack(w, em) && w.text.contains(|c: char| c.is_ascii_digit()))
}

/// What an engine makes of a script it doesn't know, often without any doubt:
/// similar letters of a script it knows. Then at least two words, and one in
/// eight, look like none of any language.
fn is_garbled(lines: &[OcrLine]) -> bool {
    let words = lines
        .iter()
        .flat_map(|l| l.words.iter())
        .flat_map(|w| w.text.split(|c: char| !c.is_alphabetic()))
        .filter(|w| w.chars().nth(2).is_some());
    let (mut total, mut strange) = (0, 0);
    for word in words {
        let letters: Vec<char> = word.chars().collect();
        // A capital inside a word, but not the ones in "JavaScript".
        let capital = letters.windows(2).enumerate().any(|(i, pair)| {
            pair[0].is_lowercase()
                && pair[1].is_uppercase()
                && !letters.get(i + 2).is_some_and(|c| c.is_lowercase())
        });
        // Nor those at the end of "macOS" and "userID".
        let capitals = letters.iter().rev().take_while(|c| c.is_ascii_uppercase());
        let is_name = word.is_ascii() && capitals.count() > 1
            || ["GmbH", "mbH", "PhD", "BaföG"].contains(&word);
        let capital = capital && !is_name;
        let scripts = ["en", "ru", "el"];
        let scripts = scripts.iter().filter(|code| letters_of(code, word) > 0);
        total += 1;
        strange += usize::from(capital || scripts.count() > 1);
    }
    strange >= 2 && 8 * strange >= total
}

/// Korean and Chinese that were read as Japanese: hardly any of the letters that
/// every Japanese sentence has. On ten test pages in Japanese they are 44 % of
/// the characters or more, on those in the other two languages 12 % or less.
fn is_hardly_japanese(text: &str) -> bool {
    let letters = || {
        text.chars()
            .filter(|&c| letters_of("ja", c.encode_utf8(&mut [0; 4])) > 0)
    };
    let hiragana = letters().filter(|c| matches!(c, '\u{3040}'..='\u{309F}'));
    // A menu has hardly any, but words of the other syllables. One or two of
    // them alone are often a misread sign.
    let katakana = |c: char| matches!(c, '\u{30A1}'..='\u{30FA}' | '\u{30FC}');
    let words = text.split(|c| !katakana(c)).map(|w| w.chars().count());
    let katakana: usize = words.filter(|&n| n > 2).sum();
    letters().count() >= 20 && 5 * (hiragana.count() + katakana) < letters().count()
}

/// The readable words with letters.
fn readable_text(lines: &[OcrLine]) -> String {
    let words = lines.iter().flat_map(|l| l.words.iter());
    let readable: Vec<&str> = words
        .filter(|w| w.quality.is_readable() && w.text.chars().any(char::is_alphabetic))
        .map(|w| w.text.as_str())
        .collect();
    readable.join(" ")
}

struct Detected {
    code: &'static str,
    letters: usize,
    /// Enough to tell the user that it isn't installed.
    certain: bool,
}

fn detect(text: &str) -> Option<Detected> {
    let iso3 = crate::glossary::detect_source_lang(text)?;
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    Some(Detected {
        code: languages::from_detected(&iso3)?,
        letters,
        certain: crate::glossary::source_lang_is_certain(text)
            // Garbled words look less certain, but no English table has these.
            || letters >= MANY_LETTERS && has_accents(text),
    })
}

/// The language of the user that `text` is likely written in, if the engine
/// can't read it. The detector is never certain of a short text with letters
/// misread, but it can choose if there are only the languages that can be read
/// here, the widespread ones and those of the user.
///
/// Of 20 short Turkish texts as Vision reads them, 14 are found, and of 670
/// lines of English one is mistaken, a list of names. The detector takes some
/// English for Danish, but hardly any text has none of these words.
fn unreadable_language_of_the_user(
    text: &str,
    preferred: &[String],
    installed: &[String],
) -> Option<String> {
    const WIDESPREAD: [&str; 6] = ["en", "de", "fr", "es", "it", "pt"];
    const ENGLISH: [&str; 8] = ["the", "and", "you", "your", "with", "this", "that", "from"];
    let unreadable = || preferred.iter().filter(|code| !installed.contains(code));
    if text.chars().filter(|c| c.is_alphabetic()).count() < FEW_LETTERS
        || text
            .split(|c: char| !c.is_alphabetic())
            .any(|word| ENGLISH.iter().any(|w| w.eq_ignore_ascii_case(word)))
    {
        return None;
    }
    let known: Vec<&str> = unreadable()
        .chain(installed)
        .map(String::as_str)
        .chain(WIDESPREAD)
        .filter_map(languages::detected_as)
        .collect();
    let (likeliest, confidence) = crate::glossary::likeliest_source_lang(text, &known)?;
    let enough = if has_accents(text) { 0.2 } else { 0.5 };
    let is_it = |code: &&String| languages::detected_as(code) == Some(likeliest);
    unreadable()
        .find(is_it)
        .filter(|_| confidence >= enough)
        .cloned()
}

/// Letters that English lacks.
fn has_accents(text: &str) -> bool {
    text.contains(|c: char| c.is_alphabetic() && !c.is_ascii())
}

/// Add the words of `new` that touch nothing already read. What the engine
/// didn't believe itself gives way to them.
fn add_new_words(lines: &mut Vec<OcrLine>, new: Vec<OcrLine>) {
    let better: Vec<_> = new
        .iter()
        .flat_map(|l| l.words.iter())
        .filter(|w| is_readable(w))
        .map(|w| w.rect)
        .collect();
    for line in lines.iter_mut() {
        line.words
            .retain(|w| w.quality != Quality::Bad || !better.iter().any(|r| r.overlaps(&w.rect)));
    }
    lines.retain(|line| !line.words.is_empty());
    let read: Vec<_> = lines
        .iter()
        .flat_map(|l| l.words.iter())
        .map(|w| w.rect)
        .collect();
    for mut line in new {
        line.words
            .retain(|w| is_readable(w) && !read.iter().any(|r| r.overlaps(&w.rect)));
        // One character alone is more often a speck than a word.
        let chars: usize = line.words.iter().map(|w| w.text.chars().count()).sum();
        if chars > 1 {
            lines.push(line);
        }
    }
}

#[cfg(test)]
#[path = "read_tests.rs"]
mod tests;
