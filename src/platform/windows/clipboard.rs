//! Taking formatted text off the clipboard and putting it back.

use std::time::Duration;

use windows_sys::Win32::Foundation::{GetLastError, GlobalFree, SetLastError, HANDLE, HGLOBAL};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, CountClipboardFormats, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardFormatNameW, GetClipboardOwner, GetClipboardSequenceNumber, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};

use super::wide_null_terminated;
use crate::platform::formats::{windows_format, WindowsFormat, MAX_BYTES};
use crate::platform::RichClipboard;

/// Goes up with every change of the clipboard. 0: nothing has been copied yet
/// since the user signed in. It is also 0 if this process has no access to
/// the clipboard, but then with an error: `None`.
pub(super) fn sequence_number() -> Option<u32> {
    // SAFETY: no arguments, no preconditions; reads a counter.
    unsafe {
        SetLastError(0);
        let number = GetClipboardSequenceNumber();
        (number != 0 || GetLastError() == 0).then_some(number)
    }
}

/// The clipboard, open. No other program can use it meanwhile.
pub(super) struct Open(());

impl Open {
    fn try_now() -> Option<Self> {
        // SAFETY: no window is needed to read, nor to write data that is
        // there at once.
        (unsafe { OpenClipboard(std::ptr::null_mut()) } != 0).then(|| Self(()))
    }

    /// Another program may have it open, to copy or to look at a copy.
    pub(super) fn soon() -> Option<Self> {
        for _ in 0..20 {
            if let Some(open) = Self::try_now() {
                return Some(open);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }

    /// All formats, in the order of the program that copied. `None` if
    /// some are missing.
    pub(super) fn formats(&self) -> Option<Vec<u32>> {
        let mut formats = Vec::new();
        // SAFETY: the clipboard is open. The enumeration ends with 0.
        unsafe {
            let mut format = EnumClipboardFormats(0);
            while format != 0 {
                formats.push(format);
                format = EnumClipboardFormats(format);
            }
            (usize::try_from(CountClipboardFormats()).ok() == Some(formats.len()))
                .then_some(formats)
        }
    }

    /// The bytes of one format, unless there are more than `at_most`. The
    /// owner may only make them now.
    ///
    /// # Safety
    /// The format is one whose data is a block of memory.
    pub(super) unsafe fn bytes(&self, format: u32, at_most: usize) -> Option<Vec<u8>> {
        // SAFETY: the clipboard is open, so the handle stays valid until it
        // is closed. The block is locked while it is copied, and as long as
        // `GlobalSize` says.
        unsafe {
            let handle = GetClipboardData(format);
            if handle.is_null() {
                return None;
            }
            let len = GlobalSize(handle);
            if len == 0 || len > at_most {
                return None;
            }
            let start = GlobalLock(handle) as *const u8;
            if start.is_null() {
                return None;
            }
            let bytes = std::slice::from_raw_parts(start, len).to_vec();
            GlobalUnlock(handle);
            Some(bytes)
        }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: opened by this value, on this thread.
        unsafe { CloseClipboard() };
    }
}

/// Predefined formats have no name.
fn name_of(format: u32) -> Option<String> {
    let mut name = [0u16; 256];
    // SAFETY: `name` is writable, and its length is given.
    let len = unsafe { GetClipboardFormatNameW(format, name.as_mut_ptr(), name.len() as i32) };
    let len = usize::try_from(len).ok().filter(|len| *len > 0)?;
    Some(String::from_utf16_lossy(&name[..len]))
}

/// The number of a registered format, the same in every program.
pub(super) fn registered(name: &str) -> Option<u32> {
    let name = wide_null_terminated(name);
    // SAFETY: a string that ends with a zero.
    let format = unsafe { RegisterClipboardFormatW(name.as_ptr()) };
    (format != 0).then_some(format)
}

/// Predefined formats are saved under their number.
const PREDEFINED: &str = "#";

/// Every format that has to be put back, with the clipboard's sequence
/// number. `None` if one can't be, or if anything changed meanwhile.
pub(super) fn snapshot() -> Option<(RichClipboard, i64)> {
    // SAFETY: plain getters; the clipboard is open for the first ones, so
    // only its owner can change it, by making a format it has promised.
    let (saved, revision) = unsafe {
        let open = Open::soon()?;
        let owner = GetClipboardOwner();
        let saved = save_all(&open)?;
        if GetClipboardOwner() != owner {
            return None;
        }
        (saved, sequence_number()?)
    };
    // The clipboard is closed again.
    (sequence_number() == Some(revision)).then_some((saved, i64::from(revision)))
}

fn save_all(open: &Open) -> Option<RichClipboard> {
    // The owner may have to make the data first, so none is asked for
    // before it is known that all of it can be put back.
    let mut kept = Vec::new();
    for format in open.formats()? {
        let name = name_of(format);
        match windows_format(format, name.as_deref()) {
            WindowsFormat::Refuse => return None,
            WindowsFormat::Skip => {}
            WindowsFormat::Keep => kept.push((format, name)),
        }
    }
    let mut saved = Vec::new();
    let mut total = 0;
    for (format, name) in kept {
        // SAFETY: all formats that are kept are text, or the bytes of a
        // browser, both in blocks of memory.
        let bytes = unsafe { open.bytes(format, MAX_BYTES - total) }?;
        total += bytes.len();
        saved.push((name.unwrap_or(format!("{PREDEFINED}{format}")), bytes));
    }
    Some(RichClipboard(saved))
}

/// A block of memory for the clipboard.
struct Block(HGLOBAL);

impl Block {
    fn with(bytes: &[u8]) -> Option<Self> {
        // SAFETY: a new block, as large as `bytes`, and locked while they
        // are copied into it.
        unsafe {
            let block = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
            if block.is_null() {
                return None;
            }
            let block = Self(block);
            let start = GlobalLock(block.0) as *mut u8;
            if start.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), start, bytes.len());
            GlobalUnlock(block.0);
            Some(block)
        }
    }

    /// Hand the block to the open, emptied clipboard.
    fn give(self, _to: &Open, format: u32) -> bool {
        // SAFETY: the clipboard is open. If it takes the block, it frees it
        // later; otherwise `self` does now.
        let taken = unsafe { !SetClipboardData(format, self.0 as HANDLE).is_null() };
        if taken {
            std::mem::forget(self);
        }
        taken
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        // SAFETY: nobody else has the block.
        unsafe { GlobalFree(self.0) };
    }
}

/// Replace the clipboard with what [`snapshot`] took from it. `false`: some
/// of it is missing.
pub(super) fn restore(saved: &RichClipboard) -> bool {
    // Everything that can fail comes before the clipboard is emptied.
    let blocks: Option<Vec<(u32, Block)>> = saved
        .0
        .iter()
        .map(|(name, bytes)| {
            let format = match name.strip_prefix(PREDEFINED) {
                Some(number) => number.parse().ok()?,
                None => registered(name)?,
            };
            Some((format, Block::with(bytes)?))
        })
        .collect();
    let (Some(blocks), Some(open)) = (blocks, Open::soon()) else {
        return false;
    };
    // SAFETY: the clipboard is open.
    if unsafe { EmptyClipboard() } == 0 {
        return false;
    }
    let mut complete = true;
    for (format, block) in blocks {
        complete &= block.give(&open, format);
    }
    complete
}
