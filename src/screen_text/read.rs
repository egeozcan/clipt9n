//! Which looks are taken at a picture until its text is known.
//!
//! A *look* is one call of the engine. Most pictures need one, none gets more
//! than six. Further looks are only taken for a reason that shows in the
//! result so far: characters nobody can read, another language, letters that no
//! word covers.

use std::sync::atomic::{AtomicBool, Ordering};

use super::languages::{letters_of, one_per_script, ranked};
use super::picture::{inside, prepare, Contrast};
use super::{
    languages, layout, Area, Engine, Grey, OcrLine, OcrWord, Quality, ScreenText, ScreenTextError,
};

/// Letters a text must have before its detected language is believed.
const ENOUGH_LETTERS: usize = 40;
/// Uncovered letters that are worth another look, and afterwards a note.
const LEFT_OVER: usize = 4;
/// Scripts tried one after the other when the engine takes one language and
/// doesn't say how sure it is.
const MOST_SCRIPTS: usize = 3;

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
        let (detected, letters) = detect(&self.lines);
        if let Some(code) = detected.filter(|_| letters >= ENOUGH_LETTERS) {
            if !self.abilities.installed.iter().any(|c| c == code) {
                self.not_installed = Some(code.to_string());
            } else if self.abilities.at_once != usize::MAX
                && code != "en"
                && languages.first().is_none_or(|first| first != code)
            {
                languages.retain(|c| c != code);
                languages.insert(0, code.to_string());
                languages.truncate(self.abilities.at_once);
                let again = self.look(Look::Normal, &languages)?;
                if !again.is_empty() {
                    self.lines = again;
                }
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
            add_new_words(&mut self.lines, lines);
            self.missing = self.eyes.unread(&self.lines) >= LEFT_OVER;
        }
        Ok(())
    }

    /// The user's languages; if fewer than half of the characters are readable
    /// with them, the next installed ones.
    fn first_languages(&mut self, ranked: &[String]) -> Result<Vec<String>, ScreenTextError> {
        let mut groups = ranked.chunks(self.abilities.at_once);
        let first = groups.next().unwrap_or_default().to_vec();
        self.lines = self.look(Look::Normal, &first)?;
        let read = Count::of(&self.lines);
        if let Some(next) = groups.next().filter(|_| read.is_unreadable()) {
            let lines = self.look(Look::Normal, next)?;
            if Count::of(&lines).readable > read.readable {
                self.lines = lines;
                return Ok(next.to_vec());
            }
        }
        Ok(first)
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
        Ok(ScreenText {
            text,
            doubtful: 10 * read.doubtful >= read.total || is_garbled(&self.lines),
            missing: self.missing,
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

    /// Fewer than half of the characters can be read.
    fn is_unreadable(&self) -> bool {
        2 * self.readable < self.total
    }
}

fn is_readable(word: &OcrWord) -> bool {
    word.quality.is_readable() && layout::has_content(word)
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
        let scripts = ["en", "ru", "el"];
        let scripts = scripts.iter().filter(|code| letters_of(code, word) > 0);
        total += 1;
        strange += usize::from(capital || scripts.count() > 1);
    }
    strange >= 2 && 8 * strange >= total
}

/// The language of the readable words, and how many letters they have.
fn detect(lines: &[OcrLine]) -> (Option<&'static str>, usize) {
    let words: Vec<&str> = lines
        .iter()
        .flat_map(|l| l.words.iter())
        .filter(|w| w.quality.is_readable() && w.text.chars().any(char::is_alphabetic))
        .map(|w| w.text.as_str())
        .collect();
    let text = words.join(" ");
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    let detected =
        crate::glossary::detect_source_lang(&text).and_then(|iso3| languages::from_detected(&iso3));
    (detected, letters)
}

/// Add the words of `new` that touch nothing already read.
fn add_new_words(lines: &mut Vec<OcrLine>, new: Vec<OcrLine>) {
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
