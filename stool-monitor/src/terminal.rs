//! Terminal mode: the menu bar values, their details and the busiest apps.

use std::{
    fmt::Write as _,
    io::{self, ErrorKind, IsTerminal, Write},
    mem, thread,
    time::Duration,
};

use objc2::rc::autoreleasepool;
use stool_core::error::Result;

use crate::{
    procs,
    reading::{MISSING, REFRESH_SECS, Reading, Sampler, Texts},
    sys,
};

const TICKS_PER_APP_READ: u32 = 2;
const TOP_APPS: usize = 8;
const BAR_WIDTH: usize = 10;
const NAME_WIDTH: usize = 27;
const VALUE_WIDTH: usize = 8;
const TABLE_GAP: &str = "    ";
/// Used when the terminal does not report its size.
const DEFAULT_SIZE: Size = Size { cols: 80, rows: 24 };
const GB: f64 = 1e9;
const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

#[derive(Clone, Copy, PartialEq)]
struct Size {
    cols: usize,
    rows: usize,
}

/// Everything on the screen at one refresh.
struct View<'a> {
    reading: &'a Reading,
    interface: Option<&'a str>,
    load: Option<[f64; 3]>,
    cores: usize,
    swap: Option<u64>,
    /// Apps with their share of the whole CPU in percent.
    top_cpu: &'a [(String, f64)],
    /// Apps with their memory in bytes.
    top_mem: &'a [(String, f64)],
}

/// Returns the columns that a character takes in a terminal.
///
/// File names on macOS can hold decomposed Hangul: the first letter of a
/// syllable takes two columns, and the letters after it take none.
fn char_width(c: char) -> usize {
    match c {
        '\u{0300}'..='\u{036F}' | '\u{1160}'..='\u{11FF}' | '\u{200D}' | '\u{FE0F}' => 0,
        '\u{1100}'..='\u{115F}'
        | '\u{2E80}'..='\u{A4CF}'
        | '\u{AC00}'..='\u{D7A3}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{FF00}'..='\u{FF60}'
        | '\u{1F300}'..='\u{1FAFF}' => 2,
        _ => 1,
    }
}

fn width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}

/// Shortens `text` to at most `max` columns.
fn fit(text: &str, max: usize) -> String {
    if width(text) <= max {
        return text.to_owned();
    }
    let mut left = max.saturating_sub(1);
    let mut short: String = text
        .chars()
        .take_while(|c| {
            let fits = char_width(*c) <= left;
            left = left.saturating_sub(char_width(*c));
            fits
        })
        .collect();
    if max > 0 {
        short.push('…');
    }
    short
}

fn bar(percent: Option<f64>) -> String {
    let filled = (percent.unwrap_or(0.0) / 100.0 * BAR_WIDTH as f64).round() as usize;
    let filled = filled.min(BAR_WIDTH);
    "█".repeat(filled) + &"░".repeat(BAR_WIDTH - filled)
}

fn gib(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / GIB)
}

/// Lays out one row of an app table: name on the left, value on the right.
fn app_cell(name: &str, value: &str) -> String {
    let name = fit(name, NAME_WIDTH);
    let pad = " ".repeat(NAME_WIDTH - width(&name));
    format!("{name}{pad}{value:>VALUE_WIDTH$}")
}

impl View<'_> {
    fn lines(&self) -> Vec<String> {
        let texts = self.reading.texts();
        let [cpu, mem, disk, temp] = &texts.columns;

        let load = self.load.map_or_else(
            || MISSING.to_owned(),
            |[one, five, fifteen]| format!("{one:.2} {five:.2} {fifteen:.2}"),
        );
        let memory = self.reading.mem.map_or_else(
            || MISSING.to_owned(),
            |m| {
                format!(
                    "{} / {} GB  wired {}  compressed {}  swap {}",
                    gib(m.used),
                    gib(m.total),
                    gib(m.wired),
                    gib(m.compressed),
                    self.swap.map_or_else(|| MISSING.to_owned(), gib),
                )
            },
        );
        let space = self.reading.disk.map_or_else(
            || MISSING.to_owned(),
            |(available, total)| {
                format!(
                    "{:.0} GB available of {:.0} GB",
                    available as f64 / GB,
                    total as f64 / GB
                )
            },
        );

        let mut lines = vec![
            format!(
                "CPU  {cpu:>4}  {}  {temp}  load {load} ({} cores)",
                bar(self.reading.cpu),
                self.cores
            ),
            format!(
                "MEM  {mem:>4}  {}  {memory}",
                bar(self.reading.mem_percent())
            ),
            format!(
                "DISK {disk:>4}  {}  {space}",
                bar(self.reading.disk_percent())
            ),
            format!(
                "NET   ↓ {:>4}  ↑ {:>4}  {}",
                texts.down,
                texts.up,
                self.interface.unwrap_or(MISSING)
            ),
            String::new(),
            format!(
                "{}{TABLE_GAP}{}",
                app_cell("TOP CPU", ""),
                app_cell("TOP MEMORY", "")
            ),
        ];
        // Always the same number of rows, so the next frame covers this one.
        lines.extend((0..TOP_APPS).map(|i| {
            let cpu = self.top_cpu.get(i).map_or_else(
                || app_cell("", ""),
                |(name, percent)| app_cell(name, &format!("{percent:.1}%")),
            );
            let mem = self.top_mem.get(i).map_or_else(
                || app_cell("", ""),
                |(name, bytes)| app_cell(name, &format!("{:.1} GB", bytes / GIB)),
            );
            format!("{cpu}{TABLE_GAP}{mem}")
        }));
        lines
    }
}

/// Draws frames over each other at the place where the first one was drawn.
#[derive(Default)]
struct Screen {
    /// Size of the terminal and number of lines at the last draw.
    last: Option<(Size, usize)>,
}

impl Screen {
    fn draw(&mut self, lines: &[String], size: Size) -> String {
        let height = lines.len().min(size.rows.saturating_sub(1)).max(1);
        let mut out = match self.last {
            // The terminal may have wrapped the old lines, so start over.
            Some((last, _)) if last != size => "\x1b[2J\x1b[H".to_owned(),
            Some((_, height)) if height > 1 => format!("\r\x1b[{}A", height - 1),
            _ => "\r".to_owned(),
        };
        for (i, line) in lines.iter().take(height).enumerate() {
            if i > 0 {
                out.push('\n');
            }
            // A line that wraps would move everything below it.
            let _ = write!(
                out,
                "\x1b[K{}",
                fit(line.trim_end(), size.cols.saturating_sub(1))
            );
        }
        self.last = Some((size, height));
        out
    }
}

fn terminal_size() -> Size {
    let size = unsafe {
        let mut size = mem::zeroed::<libc::winsize>();
        let rc = libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &raw mut size);
        (rc == 0).then_some(size)
    };
    size.filter(|s| s.ws_col > 0 && s.ws_row > 0)
        .map_or(DEFAULT_SIZE, |s| Size {
            cols: usize::from(s.ws_col),
            rows: usize::from(s.ws_row),
        })
}

/// One line for pipes and files.
fn line(texts: &Texts) -> String {
    let [cpu, mem, disk, temp] = &texts.columns;
    format!(
        "CPU {cpu:>4}  MEM {mem:>4}  DISK {disk:>4}  TEMP {temp:>4}  ↓ {:>4}  ↑ {:>4}",
        texts.down, texts.up
    )
}

/// Ends the last line on Ctrl-C, so the shell prompt starts on a new line.
extern "C" fn on_interrupt(_signal: libc::c_int) {
    // Only async-signal-safe calls are allowed here.
    unsafe {
        libc::write(libc::STDOUT_FILENO, b"\n".as_ptr().cast(), 1);
        libc::_exit(0);
    }
}

/// Shows the values every refresh until Ctrl-C.
///
/// On a terminal the whole view is redrawn in place. Otherwise each refresh is
/// one line with the main values.
///
/// # Errors
/// Returns error if writing to stdout fails, except when the reader closes the pipe
pub fn run() -> Result<()> {
    // Foundation autoreleases objects while reading. Nothing drains them in
    // this loop, so each reading gets its own pool.
    let mut sampler = autoreleasepool(|_| {
        let mut sampler = Sampler::open();
        // The first reading sets the baseline for the CPU and network rates.
        sampler.next();
        sampler
    });
    if io::stdout().is_terminal() {
        let handler: extern "C" fn(libc::c_int) = on_interrupt;
        unsafe { libc::signal(libc::SIGINT, handler as libc::sighandler_t) };
        show_details(&mut sampler)
    } else {
        print_lines(&mut sampler)
    }
}

fn show_details(sampler: &mut Sampler) -> Result<()> {
    let cores = thread::available_parallelism().map_or(1, |cores| cores.get());
    let mut screen = Screen::default();
    let mut snapshot = procs::snapshot();
    let (mut top_cpu, mut top_mem) = (Vec::new(), Vec::new());
    let mut tick = 0u32;
    loop {
        thread::sleep(Duration::from_secs_f64(REFRESH_SECS));
        if tick.is_multiple_of(TICKS_PER_APP_READ) {
            let now = procs::snapshot();
            if let (Some(prev), Some(now)) = (&snapshot, &now) {
                top_cpu = procs::top_cpu(prev, now, TOP_APPS);
                top_mem = procs::top_mem(now, TOP_APPS);
            }
            snapshot = now;
        }
        tick = tick.wrapping_add(1);

        let lines = autoreleasepool(|_| {
            let reading = sampler.next();
            View {
                reading: &reading,
                interface: sampler.interface(),
                load: sys::load_averages(),
                cores,
                swap: sys::swap_used(),
                top_cpu: &top_cpu,
                top_mem: &top_mem,
            }
            .lines()
        });
        if !print(&screen.draw(&lines, terminal_size()))? {
            return Ok(());
        }
    }
}

fn print_lines(sampler: &mut Sampler) -> Result<()> {
    loop {
        thread::sleep(Duration::from_secs_f64(REFRESH_SECS));
        let text = autoreleasepool(|_| line(&sampler.next().texts()));
        if !print(&format!("{text}\n"))? {
            return Ok(());
        }
    }
}

/// Writes `text` at once. Returns false if the reader closed the pipe.
fn print(text: &str) -> Result<bool> {
    let mut out = io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Err(e) if e.kind() == ErrorKind::BrokenPipe => Ok(false),
        Err(e) => Err(e.into()),
        Ok(()) => Ok(true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::Memory;

    const GIB_BYTES: u64 = 1 << 30;

    fn reading() -> Reading {
        Reading {
            cpu: Some(5.0),
            mem: Some(Memory {
                used: 29 * GIB_BYTES,
                total: 48 * GIB_BYTES,
                wired: 4 * GIB_BYTES,
                compressed: GIB_BYTES / 2,
            }),
            disk: Some((760_000_000_000, 1_000_000_000_000)),
            temp: Some(36.0),
            down: Some(6_000.0),
            up: Some(120_000.0),
        }
    }

    fn view<'a>(reading: &'a Reading, apps: &'a [(String, f64)]) -> View<'a> {
        View {
            reading,
            interface: Some("en0"),
            load: Some([1.7, 1.68, 12.345]),
            cores: 15,
            swap: Some(0),
            top_cpu: apps,
            top_mem: apps,
        }
    }

    #[test]
    fn line_keeps_its_width() {
        assert_eq!(
            line(&reading().texts()),
            "CPU   5%  MEM  60%  DISK  24%  TEMP  36°  ↓   6K  ↑ 120K"
        );
    }

    #[test]
    fn details_follow_the_values() {
        let lines = view(&reading(), &[]).lines();
        assert_eq!(
            lines[..4],
            [
                "CPU    5%  █░░░░░░░░░  36°  load 1.70 1.68 12.35 (15 cores)",
                "MEM   60%  ██████░░░░  29.0 / 48.0 GB  wired 4.0  compressed 0.5  swap 0.0",
                "DISK  24%  ██░░░░░░░░  760 GB available of 1000 GB",
                "NET   ↓   6K  ↑ 120K  en0",
            ]
        );
        assert_eq!(lines.len(), 6 + TOP_APPS);
    }

    #[test]
    fn missing_values_are_marked() {
        let reading = Reading {
            cpu: None,
            mem: None,
            disk: None,
            temp: None,
            down: None,
            up: None,
        };
        let mut view = view(&reading, &[]);
        view.interface = None;
        view.load = None;
        let lines = view.lines();
        assert_eq!(lines[1], "MEM   --%  ░░░░░░░░░░  --");
        assert_eq!(lines[3], "NET   ↓   --  ↑   --  --");
        assert_eq!(lines.len(), 6 + TOP_APPS);
    }

    #[test]
    fn app_columns_stay_aligned() {
        // The third name is "한글" as the file system may return it, in decomposed form.
        for name in [
            "Chrome",
            "메모장",
            "\u{1112}\u{1161}\u{11AB}\u{1100}\u{1173}\u{11AF}",
            &"긴 이름 ".repeat(9),
        ] {
            let cell = app_cell(name, "3.2%");
            assert_eq!(width(&cell), NAME_WIDTH + VALUE_WIDTH, "{cell}");
        }
        let apps = [("Google Chrome".to_owned(), 5.0 * GIB)];
        for line in view(&reading(), &apps).lines() {
            assert!(width(&line) < DEFAULT_SIZE.cols, "{line}");
        }
    }

    #[test]
    fn frames_cover_each_other() {
        let lines: Vec<String> = ["one", "two", "three"].map(str::to_owned).to_vec();
        let size = Size { cols: 80, rows: 24 };
        let mut screen = Screen::default();
        assert_eq!(
            screen.draw(&lines, size),
            "\r\x1b[Kone\n\x1b[Ktwo\n\x1b[Kthree"
        );
        assert!(screen.draw(&lines, size).starts_with("\r\x1b[2A\x1b[Kone"));

        let small = Size { cols: 4, rows: 3 };
        assert_eq!(
            screen.draw(&lines, small),
            "\x1b[2J\x1b[H\x1b[Kone\n\x1b[Ktwo"
        );
        assert!(screen.draw(&lines, small).starts_with("\r\x1b[1A"));
    }
}
