//! Persistent preferences (NSUserDefaults) and the launch-at-login switch
//! (SMAppService, macOS 13+). NSUserDefaults is thread-safe; SMAppService
//! calls are cheap and synchronous.

use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_foundation::{NSError, NSString, NSUserDefaults};

/// A string preference, `None` when unset.
pub fn pref_string(key: &str) -> Option<String> {
    NSUserDefaults::standardUserDefaults()
        .stringForKey(&NSString::from_str(key))
        .map(|value| value.to_string())
}

/// Store a string preference; `None` removes it.
pub fn set_pref_string(key: &str, value: Option<&str>) {
    let defaults = NSUserDefaults::standardUserDefaults();
    let key = NSString::from_str(key);
    match value {
        Some(value) => {
            let value = NSString::from_str(value);
            // SAFETY: an NSString is a valid property-list object.
            unsafe { defaults.setObject_forKey(Some(&value), &key) };
        }
        None => defaults.removeObjectForKey(&key),
    }
}

#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

/// Whether woi starts when the user logs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginItem {
    Off,
    On,
    /// Registered, but the user has to allow it in System Settings → General
    /// → Login Items.
    NeedsApproval,
    /// This macOS has no SMAppService (older than macOS 13).
    Unavailable,
}

fn main_app_service() -> Option<Retained<AnyObject>> {
    let class = AnyClass::get(c"SMAppService")?;
    // SAFETY: +[SMAppService mainAppService] takes no arguments and returns an
    // autoreleased object.
    unsafe { msg_send![class, mainAppService] }
}

/// Current launch-at-login state, as macOS reports it.
pub fn login_item() -> LoginItem {
    let Some(service) = main_app_service() else {
        return LoginItem::Unavailable;
    };
    // SAFETY: `status` returns SMAppServiceStatus (NSInteger).
    let status: isize = unsafe { msg_send![&*service, status] };
    log::debug!("SMAppService status {status}");
    match status {
        1 => LoginItem::On,
        2 => LoginItem::NeedsApproval,
        // 0 not registered; 3 "not found" is what macOS reports for an app
        // that was never registered (ad-hoc signed builds included), and
        // registering still works from there
        _ => LoginItem::Off,
    }
}

/// Turn launch at login on or off; returns the resulting state.
pub fn set_login_item(enabled: bool) -> Result<LoginItem, String> {
    let service = main_app_service().ok_or("Launch at login needs macOS 13 or later")?;
    // SAFETY: both selectors take an NSError** and return BOOL, which
    // objc2 maps to Result<(), Retained<NSError>> with the `_` argument.
    let result: Result<(), Retained<NSError>> = unsafe {
        if enabled {
            msg_send![&*service, registerAndReturnError: _]
        } else {
            msg_send![&*service, unregisterAndReturnError: _]
        }
    };
    match result {
        Ok(()) => Ok(login_item()),
        // unregistering something that was never registered is fine
        Err(_) if !enabled && login_item() == LoginItem::Off => Ok(LoginItem::Off),
        Err(error) => Err(error.localizedDescription().to_string()),
    }
}
