//! Menu bar mode: the status item and its menu.

use std::cell::RefCell;

use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::ProtocolObject,
    sel,
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSColor, NSFont, NSMenu, NSMenuDelegate,
    NSMenuItem, NSMutableParagraphStyle, NSParagraphStyleAttributeName, NSStatusBar, NSStatusItem,
    NSTextAlignment, NSTextTab, NSVariableStatusItemLength,
};
use objc2_foundation::{
    NSArray, NSDate, NSDictionary, NSObject, NSObjectProtocol, NSRange, NSRunLoop,
    NSRunLoopCommonModes, NSString, NSTimer, ns_string,
};
use stool_core::error::{Result, StoolError, StoolErrorType};

use crate::{
    procs::{self, Snapshot},
    reading::{REFRESH_SECS, Sampler},
    sys,
    title::{FONT_WEIGHT_REGULAR, TitleView, attributed},
};

const REFRESH_TOLERANCE_SECS: f64 = 0.1;
const DETAIL_FIRST_SECS: f64 = 1.0;
const DETAIL_REFRESH_SECS: f64 = 2.0;
const TOP_APPS: usize = 5;
const NAME_MAX_CHARS: usize = 28;
const VALUE_COLUMN: f64 = 270.0;
const MENU_FONT_SIZE: f64 = 13.0;
const PENDING: &str = "…";
const GB: f64 = 1e9;
const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

fn short_name(name: &str) -> String {
    if name.chars().count() <= NAME_MAX_CHARS {
        return name.to_owned();
    }
    name.chars().take(NAME_MAX_CHARS - 1).chain(['…']).collect()
}

/// Exists only while the menu is open.
struct Detail {
    timer: Retained<NSTimer>,
    procs: Option<Snapshot>,
}

struct Ivars {
    // Keeps the status item in the menu bar.
    _item: Retained<NSStatusItem>,
    title: Option<TitleView>,
    cpu_rows: Vec<Retained<NSMenuItem>>,
    mem_rows: Vec<Retained<NSMenuItem>>,
    disk_row: Retained<NSMenuItem>,
    sampler: RefCell<Sampler>,
    detail: RefCell<Option<Detail>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    struct Controller;

    unsafe impl NSObjectProtocol for Controller {}

    unsafe impl NSMenuDelegate for Controller {
        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, _menu: &NSMenu) {
            self.open_detail();
        }

        #[unsafe(method(menuDidClose:))]
        fn menu_did_close(&self, _menu: &NSMenu) {
            if let Some(detail) = self.ivars().detail.take() {
                detail.timer.invalidate();
            }
        }
    }

    impl Controller {
        #[unsafe(method(refresh:))]
        fn refresh(&self, _timer: &NSTimer) {
            self.update_title();
        }

        #[unsafe(method(refreshDetail:))]
        fn refresh_detail(&self, _timer: &NSTimer) {
            self.update_detail();
        }
    }
);

impl Controller {
    fn new(mtm: MainThreadMarker, ivars: Ivars) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ivars);
        unsafe { msg_send![super(this), init] }
    }

    fn update_title(&self) {
        let reading = self.ivars().sampler.borrow_mut().next();
        if let Some(title) = &self.ivars().title {
            title.show(&reading);
        }
    }

    fn open_detail(&self) {
        let ivars = self.ivars();
        let now = procs::snapshot();
        for row in &ivars.cpu_rows {
            set_row(row, PENDING, "");
        }
        self.show_memory(now.as_ref());
        if let Some((available, total)) = sys::disk() {
            let value = format!("{:.0} / {:.0} GB", available as f64 / GB, total as f64 / GB);
            set_row(&ivars.disk_row, "Disk available", &value);
        }

        let timer = unsafe {
            NSTimer::initWithFireDate_interval_target_selector_userInfo_repeats(
                NSTimer::alloc(),
                &NSDate::dateWithTimeIntervalSinceNow(DETAIL_FIRST_SECS),
                DETAIL_REFRESH_SECS,
                self,
                sel!(refreshDetail:),
                None,
                true,
            )
        };
        schedule(&timer);
        ivars.detail.replace(Some(Detail { timer, procs: now }));
    }

    fn update_detail(&self) {
        let ivars = self.ivars();
        let mut slot = ivars.detail.borrow_mut();
        let Some(detail) = slot.as_mut() else {
            return;
        };

        let now = procs::snapshot();
        if let (Some(prev), Some(now)) = (&detail.procs, &now) {
            let top = procs::top_cpu(prev, now, TOP_APPS);
            for (row, (name, percent)) in ivars.cpu_rows.iter().zip(top) {
                set_row(row, &name, &format!("{percent:.1}%"));
            }
        }
        self.show_memory(now.as_ref());
        detail.procs = now;
    }

    fn show_memory(&self, now: Option<&Snapshot>) {
        let Some(now) = now else { return };
        let top = procs::top_mem(now, TOP_APPS);
        for (row, (name, bytes)) in self.ivars().mem_rows.iter().zip(top) {
            set_row(row, &name, &format!("{:.1} GB", bytes / GIB));
        }
    }
}

/// Styles a menu row with the value right-aligned at [`VALUE_COLUMN`].
fn set_row(row: &NSMenuItem, name: &str, value: &str) {
    let text = format!("{}\t{value}", short_name(name));
    let font = NSFont::monospacedDigitSystemFontOfSize_weight(MENU_FONT_SIZE, FONT_WEIGHT_REGULAR);
    let styled = attributed(&text, &font, &NSColor::labelColor());
    let style = NSMutableParagraphStyle::new();
    let tab = unsafe {
        NSTextTab::initWithTextAlignment_location_options(
            NSTextTab::alloc(),
            NSTextAlignment::Right,
            VALUE_COLUMN,
            &NSDictionary::new(),
        )
    };
    style.setTabStops(Some(&NSArray::from_retained_slice(&[tab])));
    let all = NSRange::new(0, styled.length());
    unsafe { styled.addAttribute_value_range(NSParagraphStyleAttributeName, &style, all) };
    row.setAttributedTitle(Some(&styled));
}

/// Also fires while the menu is open, unlike a timer in the default mode.
fn schedule(timer: &NSTimer) {
    unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(timer, NSRunLoopCommonModes) };
}

/// Runs the menu bar mode until the user quits it.
///
/// # Errors
/// Returns error if not called on the main thread
pub fn run() -> Result<()> {
    let mtm = MainThreadMarker::new().ok_or_else(|| {
        StoolError::new(StoolErrorType::MonitorFailed).with_message("Not on the main thread")
    })?;
    // AppKit autoreleases objects during setup. The event loop drains its own
    // pools, but setup runs before it, so it needs one.
    let (app, _controller) = autoreleasepool(|_| setup(mtm));
    app.run();
    Ok(())
}

/// Creates the status item, its menu and the refresh timer.
fn setup(mtm: MainThreadMarker) -> (Retained<NSApplication>, Retained<Controller>) {
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    let add_row = || {
        let row = NSMenuItem::new(mtm);
        row.setEnabled(false);
        menu.addItem(&row);
        row
    };
    let add_header = |text: &str| {
        menu.addItem(&NSMenuItem::sectionHeaderWithTitle(
            &NSString::from_str(text),
            mtm,
        ));
    };
    add_header("CPU");
    let cpu_rows = (0..TOP_APPS).map(|_| add_row()).collect();
    add_header("Memory");
    let mem_rows = (0..TOP_APPS).map(|_| add_row()).collect();
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    let disk_row = add_row();
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    let quit = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            ns_string!("Quit"),
            Some(sel!(terminate:)),
            ns_string!("q"),
        )
    };
    menu.addItem(&quit);

    let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    item.setMenu(Some(&menu));
    let title = TitleView::install(&item, mtm);
    let controller = Controller::new(
        mtm,
        Ivars {
            _item: item,
            title,
            cpu_rows,
            mem_rows,
            disk_row,
            sampler: RefCell::new(Sampler::open()),
            detail: RefCell::new(None),
        },
    );
    menu.setDelegate(Some(ProtocolObject::from_ref(&*controller)));
    controller.update_title();

    let timer = unsafe {
        NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
            REFRESH_SECS,
            &controller,
            sel!(refresh:),
            None,
            true,
        )
    };
    timer.setTolerance(REFRESH_TOLERANCE_SECS);
    schedule(&timer);
    (app, controller)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_app_names_are_shortened() {
        assert_eq!(short_name("Slack"), "Slack");
        assert_eq!(short_name(&"a".repeat(40)).chars().count(), NAME_MAX_CHARS);
    }
}
