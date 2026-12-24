# Pages for reading text from the screen

`pages/` holds 97 small pages: dialogs, chats, tables, articles, menus, settings and the like, in English, German,
Turkish, Japanese and a few languages that the recording computer can't read. 25 of them were made to be hard: lists
with an icon in front of every line, columns with generous lines, tables with empty cells or single digits, schedules, a
log. Three hold signs and numbers that were once misread: `|` between words, a shell pipe, grams. All were written by
hand for clipt9n by Claude in December 2026. All text is invented and nothing was copied from a source. They have the
licence of the repository. A page names its font and contains none: Liberation, DejaVu, Inter, Carlito, Caladea,
JetBrains Mono, Nimbus Sans, C059 and Noto Sans CJK.

| Folder | What |
|---|---|
| `pages/` | the pages |
| `words.txt` | what Tesseract 5.3.4 (`eng`, `deu`, `tur`, `jpn`) answered to every look at their pictures, at 1x and 2x: quality (`G`ood, `D`oubtful, `B`ad), left, top, right, bottom, word; how many letters no word covered (`unread`), and how many numbers look different from what was read |
| `text.txt` | what clipt9n makes of it: the notes in brackets, then the text. Checked by eye. Mistakes that are known stay in this file, so that every change is seen |
| `truth.txt` | what stands on every page, in the order in which it is read |
| `scores.txt` | how much of that is in `text.txt`, and how much in the right order, in percent. After a `#` stands why text is lost or out of order without a note. A page may not get worse |
| `vision/`, `windows/`, `windows-ja/` | `words.txt`, `text.txt` and `scores.txt` for some of the pictures, as the recognisers of macOS 15 and of Windows Server 2025 (once with English, German and Turkish, once with English and Japanese) read them on GitHub's computers in December 2026. Vision gives a box per line, so its rows are marked `whole`; Windows doesn't tell how sure it is (`U`). `board@1` there is from another rendering than `pictures/board.png`: one line breaks elsewhere |
| `pictures/` | nine of the pictures in grey at 1x and two at 2x, for tests that need the pixels: `picture.rs`, and the text recognisers of macOS and Windows. Fonts: Liberation Sans, Liberation Serif, Inter and Noto Sans CJK, all under the SIL Open Font License |

In the text files every picture has a heading, `=== page@scale`. The tests in `src/screen_text` use them.

`scripts/record-screen-fixtures.sh` makes `words.txt`, `text.txt`, `scores.txt` and `pictures/` again. After a change to the
layout alone, `CLIPT9N_UPDATE_SCREEN_TEXTS=1 cargo test --lib page_tests` writes every `text.txt` and `scores.txt`. Read
the difference before you commit it.

What the pixels say is recorded as well: `unread` and `misread numbers` in `words.txt` are the answers of `picture.rs` and
`numbers.rs`. After a change to one of them the tests still see the old answers until the script has recorded new ones. What
macOS and Windows answered can't be recorded here, so there these numbers stay as they were.
