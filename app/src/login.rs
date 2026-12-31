//! Opening Myna when the person logs in. Always their own choice.
use crate::sys;
use crate::util::{log, on_main};
use objc2::runtime::AnyClass;
use objc2_service_management::{SMAppService, SMAppServiceStatus};

/// This part of macOS is only loaded when it is asked for.
fn there() -> bool {
    if AnyClass::get(c"SMAppService").is_none() {
        sys::load("/System/Library/Frameworks/ServiceManagement.framework/Versions/A/ServiceManagement");
    }
    AnyClass::get(c"SMAppService").is_some()
}

pub fn is_on() -> bool {
    there() && unsafe { SMAppService::mainAppService().status() == SMAppServiceStatus::Enabled }
}

pub fn set(on: bool) {
    if !there() {
        return;
    }
    let r = unsafe {
        let s = SMAppService::mainAppService();
        if on { s.registerAndReturnError() } else { s.unregisterAndReturnError() }
    };
    if let Err(e) = r {
        log(&format!("open at login: code {}", e.code()));
        on_main(|| crate::panel::say("macOS did not accept that. Is Myna in the Applications folder?"));
    }
}
