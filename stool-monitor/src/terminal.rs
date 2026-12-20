//! Terminal mode: the menu bar values on one line, refreshed in place.

use std::{
    io::{self, ErrorKind, IsTerminal, Write},
    thread,
    time::Duration,
};

use objc2::rc::autoreleasepool;
use stool_core::error::Result;

use crate::reading::{REFRESH_SECS, Sampler, Texts};

/// Moves to the start of the line and clears it.
const CLEAR_LINE: &str = "\r\x1b[K";

fn line(texts: &Texts) -> String {
    let [cpu, mem, disk, temp] = &texts.columns;
    format!(
        "CPU {cpu:>4}  MEM {mem:>4}  DISK {disk:>4}  TEMP {temp:>4}  ↓ {:>4}  ↑ {:>4}",
        texts.down, texts.up
    )
}

/// Ends the line on Ctrl-C, so the shell prompt starts on a new line.
extern "C" fn on_interrupt(_signal: libc::c_int) {
    // Only async-signal-safe calls are allowed here.
    unsafe {
        libc::write(libc::STDOUT_FILENO, b"\n".as_ptr().cast(), 1);
        libc::_exit(0);
    }
}

/// Prints the values every refresh until Ctrl-C.
///
/// On a terminal the line is rewritten in place. Otherwise each refresh is a new line.
///
/// # Errors
/// Returns error if writing to stdout fails, except when the reader closes the pipe
pub fn run() -> Result<()> {
    let in_place = io::stdout().is_terminal();
    if in_place {
        let handler: extern "C" fn(libc::c_int) = on_interrupt;
        unsafe { libc::signal(libc::SIGINT, handler as libc::sighandler_t) };
    }
    // Foundation autoreleases objects while reading. Nothing drains them in
    // this loop, so each reading gets its own pool.
    let mut sampler = autoreleasepool(|_| {
        let mut sampler = Sampler::open();
        // The first reading sets the baseline for the CPU and network rates.
        sampler.next();
        sampler
    });
    let mut out = io::stdout().lock();
    loop {
        thread::sleep(Duration::from_secs_f64(REFRESH_SECS));
        let text = autoreleasepool(|_| line(&sampler.next().texts()));
        let written = if in_place {
            write!(out, "{CLEAR_LINE}{text}")
        } else {
            writeln!(out, "{text}")
        }
        .and_then(|()| out.flush());
        match written {
            Err(e) if e.kind() == ErrorKind::BrokenPipe => return Ok(()),
            other => other?,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_keeps_its_width() {
        let texts = Texts {
            columns: [
                "3%".to_owned(),
                "66%".to_owned(),
                "24%".to_owned(),
                "34°".to_owned(),
            ],
            down: "7K".to_owned(),
            up: "120K".to_owned(),
        };
        assert_eq!(
            line(&texts),
            "CPU   3%  MEM  66%  DISK  24%  TEMP  34°  ↓   7K  ↑ 120K"
        );
    }
}
