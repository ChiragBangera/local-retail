//! Printer dots and label commands straight to a printer's queue on Windows, through Windows'
//! own spooler (winspool): what the printer gets is what was sent, its driver does not redraw
//! it. Until 2026-12-25 every print started PowerShell and compiled a small C# program for
//! this, which took longer than everything else a bill needs.

use crate::print::Trouble;

/// What sending a job asks of the spooler, apart from it so the order of the steps, and what
/// happens when one of them fails, can be checked on any computer. A failure is Windows' own
/// error number.
trait Spooler {
    fn open(&mut self, printer: &str) -> Result<(), u32>;
    fn start_doc(&mut self) -> Result<(), u32>;
    fn start_page(&mut self) -> Result<(), u32>;
    /// How many of the bytes it took, which may be fewer than it was given, and even when it
    /// then failed may be some.
    fn write(&mut self, bytes: &[u8]) -> (usize, Result<(), u32>);
    fn end_page(&mut self) -> Result<(), u32>;
    fn end_doc(&mut self) -> Result<(), u32>;
    /// Throws away the job started.
    fn abort(&mut self);
    fn close(&mut self);
}

/// Sends one job. The printer is closed again however it goes, and a job that could not be
/// sent whole is thrown away. It is sent once: a failure is told, never tried again.
fn send(spooler: &mut impl Spooler, printer: &str, bytes: &[u8]) -> Result<(), Trouble> {
    spooler.open(printer).map_err(|e| Trouble::before(why(e, printer)))?;
    let sent = send_open(spooler, printer, bytes);
    spooler.close();
    sent
}

fn send_open(spooler: &mut impl Spooler, printer: &str, bytes: &[u8]) -> Result<(), Trouble> {
    spooler.start_doc().map_err(|e| Trouble::before(why(e, printer)))?;
    let mut rest = bytes;
    let failed = spooler.start_page().err().or_else(|| {
        while !rest.is_empty() {
            let (taken, went) = spooler.write(rest);
            rest = &rest[taken.min(rest.len())..];
            if let Err(e) = went {
                return Some(e);
            }
            if taken == 0 {
                // Taking nothing without saying why would go on for ever.
                return Some(0);
            }
        }
        None
    });
    if let Some(e) = failed {
        spooler.abort();
        let why = why(e, printer);
        return Err(if rest.len() < bytes.len() { Trouble::part_way(why) } else { Trouble::before(why) });
    }
    // The whole job is with Windows by now; ending it is what lets it print.
    let _ = spooler.end_page();
    spooler.end_doc().map_err(|e| Trouble::part_way(why(e, printer)))
}

/// Windows' error number in plain words.
fn why(error: u32, printer: &str) -> String {
    match error {
        // ERROR_INVALID_PRINTER_NAME, ERROR_PRINTER_DELETED
        1801 | 1905 => format!("Windows has no printer called {printer}"),
        // ERROR_ACCESS_DENIED
        5 => "Windows does not let this user print to it".into(),
        // RPC_S_SERVER_UNAVAILABLE, RPC_S_CALL_FAILED, EPT_S_NOT_REGISTERED
        1722 | 1726 | 1753 => "Windows' printing service is not running, restart the computer".into(),
        // ERROR_PRINT_CANCELLED
        63 => "the print was cancelled".into(),
        // ERROR_NOT_READY, ERROR_OUT_OF_PAPER
        21 => "the printer is not ready".into(),
        28 => "the printer is out of paper".into(),
        // ERROR_HANDLE_DISK_FULL, ERROR_NO_SPOOL_SPACE, ERROR_DISK_FULL
        39 | 62 | 112 => "the computer's disk is full".into(),
        0 => "Windows stopped taking the print".into(),
        e => format!("Windows could not send it, error {e}"),
    }
}

/// Text as Windows takes it: UTF-16, ended by a zero.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

#[cfg(windows)]
pub use windows::send_raw;

#[cfg(windows)]
mod windows {
    use super::{Spooler, Trouble, send, wide};
    use windows_sys::Win32::Graphics::Printing::{
        AbortPrinter, ClosePrinter, DOC_INFO_1W, EndDocPrinter, EndPagePrinter, GetDefaultPrinterW, OpenPrinterW, PRINTER_HANDLE, StartDocPrinterW, StartPagePrinter, WritePrinter,
    };

    /// Sends `bytes` as they are to `printer`; empty: the printer Windows uses by default.
    pub fn send_raw(bytes: &[u8], printer: &str) -> Result<(), Trouble> {
        let default;
        let printer = if printer.is_empty() {
            default = default_printer().ok_or_else(|| Trouble::before("Windows has no default printer, choose one in Settings → Printers".into()))?;
            &default
        } else {
            printer
        };
        send(&mut Winspool(PRINTER_HANDLE::default()), printer, bytes)
    }

    fn default_printer() -> Option<String> {
        // Asked with no room first, it says how much it needs, the ending zero included.
        let mut len = 0;
        // SAFETY: no buffer with a length of 0 is how the size is asked for.
        unsafe { GetDefaultPrinterW(std::ptr::null_mut(), &mut len) };
        let mut name = vec![0u16; len as usize];
        // SAFETY: `name` has room for `len` characters.
        if len == 0 || unsafe { GetDefaultPrinterW(name.as_mut_ptr(), &mut len) } == 0 {
            return None;
        }
        let end = name.iter().position(|c| *c == 0).unwrap_or(name.len());
        Some(String::from_utf16_lossy(&name[..end])).filter(|n| !n.is_empty())
    }

    /// An open printer.
    struct Winspool(PRINTER_HANDLE);

    /// What a call that says no gives, with the reason Windows keeps for it.
    fn yes(answer: i32) -> Result<(), u32> {
        if answer != 0 { Ok(()) } else { Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32) }
    }

    impl Spooler for Winspool {
        fn open(&mut self, printer: &str) -> Result<(), u32> {
            let name = wide(printer);
            // SAFETY: `name` ends with a zero and outlives the call; the handle goes to `self`.
            yes(unsafe { OpenPrinterW(name.as_ptr(), &mut self.0, std::ptr::null()) })
        }

        fn start_doc(&mut self) -> Result<(), u32> {
            let (mut name, mut kind) = (wide("Local Retail"), wide("RAW"));
            let info = DOC_INFO_1W { pDocName: name.as_mut_ptr(), pOutputFile: std::ptr::null_mut(), pDatatype: kind.as_mut_ptr() };
            // SAFETY: level 1 is a DOC_INFO_1W, whose texts outlive the call.
            yes(unsafe { StartDocPrinterW(self.0, 1, &info) } as i32)
        }

        fn start_page(&mut self) -> Result<(), u32> {
            // SAFETY: the printer is open, here and in the calls below.
            yes(unsafe { StartPagePrinter(self.0) })
        }

        fn write(&mut self, bytes: &[u8]) -> (usize, Result<(), u32>) {
            let count = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
            let mut written = 0;
            // SAFETY: `bytes` holds at least `count` bytes.
            let went = yes(unsafe { WritePrinter(self.0, bytes.as_ptr().cast(), count, &mut written) });
            (written as usize, went)
        }

        fn end_page(&mut self) -> Result<(), u32> {
            yes(unsafe { EndPagePrinter(self.0) })
        }

        fn end_doc(&mut self) -> Result<(), u32> {
            yes(unsafe { EndDocPrinter(self.0) })
        }

        fn abort(&mut self) {
            unsafe { AbortPrinter(self.0) };
        }

        fn close(&mut self) {
            unsafe { ClosePrinter(self.0) };
        }
    }

    /// Windows itself says no to a printer it does not have, and nothing was started.
    #[test]
    fn a_printer_windows_does_not_have_is_named() {
        let trouble = send_raw(b"x", "No Such Printer 25").unwrap_err();
        assert!(!trouble.started && !trouble.why.is_empty(), "{}", trouble.why);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A spooler that keeps what it got, takes `most` bytes at a time, and fails at one step.
    #[derive(Default)]
    struct Fake {
        steps: Vec<&'static str>,
        got: Vec<u8>,
        most: usize,
        fails: Option<(&'static str, u32)>,
        /// Fails to write after this many bytes.
        full_at: Option<usize>,
        /// The write that fails had taken some of its bytes all the same.
        took_some: bool,
    }

    impl Fake {
        fn step(&mut self, name: &'static str) -> Result<(), u32> {
            self.steps.push(name);
            match self.fails {
                Some((at, e)) if at == name => Err(e),
                _ => Ok(()),
            }
        }
    }

    impl Spooler for Fake {
        fn open(&mut self, _: &str) -> Result<(), u32> {
            self.step("open")
        }
        fn start_doc(&mut self) -> Result<(), u32> {
            self.step("start doc")
        }
        fn start_page(&mut self) -> Result<(), u32> {
            self.step("start page")
        }
        fn write(&mut self, bytes: &[u8]) -> (usize, Result<(), u32>) {
            let full = self.full_at.is_some_and(|n| self.got.len() >= n);
            let n = if full && !self.took_some { 0 } else { bytes.len().min(self.most) };
            self.got.extend_from_slice(&bytes[..n]);
            (n, if full { Err(112) } else { Ok(()) })
        }
        fn end_page(&mut self) -> Result<(), u32> {
            self.step("end page")
        }
        fn end_doc(&mut self) -> Result<(), u32> {
            self.step("end doc")
        }
        fn abort(&mut self) {
            self.steps.push("abort");
        }
        fn close(&mut self) {
            self.steps.push("close");
        }
    }

    #[test]
    fn a_job_taken_in_pieces_goes_whole_and_once() {
        let job: Vec<u8> = (0..=255).cycle().take(5_000).collect();
        for most in [7, 4_096, 10_000] {
            let mut s = Fake { most, ..Default::default() };
            assert!(send(&mut s, "TVS", &job).is_ok());
            assert_eq!(s.got, job, "{most} at a time");
            assert_eq!(s.steps, ["open", "start doc", "start page", "end page", "end doc", "close"]);
        }
    }

    #[test]
    fn the_printer_is_closed_wherever_it_fails() {
        for (at, steps, started) in [
            ("open", &["open"][..], false),
            ("start doc", &["open", "start doc", "close"], false),
            ("start page", &["open", "start doc", "start page", "abort", "close"], false),
            ("end doc", &["open", "start doc", "start page", "end page", "end doc", "close"], true),
        ] {
            let mut s = Fake { most: 100, fails: Some((at, 5)), ..Default::default() };
            let trouble = send(&mut s, "TVS", b"dots").unwrap_err();
            assert_eq!(s.steps, steps, "failing at {at}");
            assert_eq!(trouble.started, started, "failing at {at}");
            assert_eq!(trouble.why, "Windows does not let this user print to it");
        }
    }

    /// Half a job is thrown away and told as begun, so nobody prints it again unseen; one that
    /// was never taken is told as not begun. A spooler that takes nothing does not hang.
    #[test]
    fn a_job_cut_short_is_thrown_away() {
        for (most, full_at, started) in [(2, Some(4), true), (2, Some(0), false), (0, None, false)] {
            let mut s = Fake { most, full_at, ..Default::default() };
            let trouble = send(&mut s, "TVS", b"some dots").unwrap_err();
            assert_eq!(trouble.started, started);
            assert_eq!(s.steps, ["open", "start doc", "start page", "abort", "close"]);
        }
    }

    /// Windows may take some of a piece and then fail: that much may be on paper already.
    #[test]
    fn a_write_that_fails_half_way_counts_as_begun() {
        let mut s = Fake { most: 3, full_at: Some(0), took_some: true, ..Default::default() };
        let trouble = send(&mut s, "TVS", b"some dots").unwrap_err();
        assert!(trouble.started);
        assert_eq!(trouble.why, "the computer's disk is full");
        assert_eq!(s.steps, ["open", "start doc", "start page", "abort", "close"]);
    }

    #[test]
    fn errors_are_in_plain_words() {
        assert_eq!(why(1801, "Label Printer"), "Windows has no printer called Label Printer");
        assert!(why(1722, "").contains("printing service is not running"));
        assert!(why(4242, "").contains("4242"));
        assert_eq!(wide("₹ é"), [0x20B9, 0x20, 0xE9, 0]);
    }
}
