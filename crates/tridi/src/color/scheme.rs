//! The desktop's light or dark preference, from the freedesktop portal's
//! `color-scheme` over D-Bus: read once at start, then watched for changes.
//! Every failure (no bus, no portal, a slow answer) is a `None` and a
//! `debug!` line, never an error.

// ========================================== Imports ========================================== {{{

use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use futures_lite::StreamExt;
use tracing::debug;
use zbus::{Connection, Error as BusError, OwnedVariant, Proxy, Variant};

use crate::color::theme::{DARK, LIGHT, Theme};

// }}}

// ========================================= Constants ========================================= {{{

/// How long the start waits for the portal before it opens in light.
pub(crate) const PORTAL_TIMEOUT: Duration = Duration::from_millis(200);

const DESTINATION: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const INTERFACE: &str = "org.freedesktop.portal.Settings";
const NAMESPACE: &str = "org.freedesktop.appearance";
const KEY: &str = "color-scheme";
const UNKNOWN_METHOD: &str = "org.freedesktop.DBus.Error.UnknownMethod";

// }}}

// ========================================= The reader ======================================== {{{

/// The theme for a portal value: 1 is dark, anything else (no preference,
/// light, a value from the future) and `None` are light.
pub(crate) fn theme_of(scheme: Option<u32>) -> &'static Theme {
    if scheme == Some(1) { &DARK } else { &LIGHT }
}

/// The theme the desktop asks for now: what a viewer with no forced theme
/// opens with. Waits up to [`PORTAL_TIMEOUT`] for the portal; light when it
/// doesn't answer.
#[must_use]
pub fn desktop_theme() -> &'static Theme {
    theme_of(read(PORTAL_TIMEOUT))
}

/// The portal's `color-scheme`, `None` on any failure or after `timeout`.
pub(crate) fn read(timeout: Duration) -> Option<u32> {
    read_with(timeout, portal_call)
}

/// Runs the blocking `call` on a thread and waits `timeout` for it; a call
/// that is still stuck then is left behind, the caller goes on.
fn read_with(timeout: Duration, call: impl FnOnce() -> Option<u32> + Send + 'static) -> Option<u32> {
    let (sender, receiver) = mpsc::channel();
    let spawned = thread::Builder::new().name("tridi-scheme-read".into()).spawn(move || {
        if sender.send(call()).is_err() {
            debug!("the portal answered after the timeout");
        }
    });
    if let Err(e) = spawned {
        debug!("no scheme thread: {e}");
        return None;
    }
    let start = Instant::now();
    let scheme = receiver.recv_timeout(timeout).ok().flatten();
    debug!(?scheme, took = ?start.elapsed(), "portal color-scheme");
    scheme
}

/// `ReadOne`, or `Read` on a portal too old to have it.
fn portal_call() -> Option<u32> {
    zbus::block_on(async {
        let connection = Connection::session().await.inspect_err(|e| debug!("no session bus: {e}")).ok()?;
        let proxy = Proxy::new(&connection, DESTINATION, PATH, INTERFACE)
            .await
            .inspect_err(|e| debug!("no portal: {e}"))
            .ok()?;
        let value: OwnedVariant = match proxy.call("ReadOne", &(NAMESPACE, KEY)).await {
            Ok(value) => value,
            Err(BusError::MethodError(name, ..)) if name.as_str() == UNKNOWN_METHOD => proxy
                .call("Read", &(NAMESPACE, KEY))
                .await
                .inspect_err(|e| debug!("portal Read: {e}"))
                .ok()?,
            Err(e) => {
                debug!("portal ReadOne: {e}");
                return None;
            }
        };
        scheme_of(&value)
    })
}

/// The `u32` in a portal value: `Read` nests it in two variants, `ReadOne` in one.
fn scheme_of(value: &Variant<'_>) -> Option<u32> {
    if let Variant::Variant(inner) = value {
        return scheme_of(inner);
    }
    u32::try_from(value).ok()
}

// }}}

// ========================================= The watcher ======================================= {{{

/// Calls `on_change` with the new value each time the portal reports a
/// `color-scheme` change, on a thread named `tridi-scheme`. Without a bus
/// the thread ends quietly; with a bus but no portal it waits for one.
pub(crate) fn watch(on_change: impl Fn(u32) + Send + 'static) {
    let spawned = thread::Builder::new().name("tridi-scheme".into()).spawn(move || {
        if let Err(e) = zbus::block_on(follow(on_change)) {
            debug!("not watching the color scheme: {e}");
        }
    });
    if let Err(e) = spawned {
        debug!("no scheme thread: {e}");
    }
}

async fn follow(on_change: impl Fn(u32)) -> zbus::Result<()> {
    let connection = Connection::session().await?;
    let proxy = Proxy::new(&connection, DESTINATION, PATH, INTERFACE).await?;
    let mut changes = proxy.receive_signal("SettingChanged").await?;
    while let Some(message) = changes.next().await {
        let Ok((namespace, key, value)) = message.body().deserialize::<(String, String, OwnedVariant)>() else {
            continue;
        };
        if namespace == NAMESPACE
            && key == KEY
            && let Some(scheme) = scheme_of(&value)
        {
            on_change(scheme);
        }
    }
    Ok(())
}

// }}}

// ========================================== Tests ============================================ {{{

#[cfg(test)]
mod tests {
    use std::{env, process::Command};

    use super::*;

    /// The env var for the child process below: set, `read` runs for real.
    const CHILD: &str = "TRIDI_SCHEME_NO_BUS_CHILD";

    #[test]
    fn theme_of_maps_the_scheme() {
        assert_eq!(theme_of(Some(1)).name, DARK.name);
        for other in [Some(0), Some(2), Some(7), None] {
            assert_eq!(theme_of(other).name, LIGHT.name, "{other:?}");
        }
    }

    #[test]
    fn the_value_unwraps_through_both_variants() {
        assert_eq!(scheme_of(&Variant::U32(1)), Some(1));
        assert_eq!(
            scheme_of(&Variant::Variant(Box::new(Variant::Variant(Box::new(Variant::U32(2)))))),
            Some(2)
        );
        assert_eq!(scheme_of(&Variant::from("x")), None);
    }

    /// The bus address changes the process's env, so the check runs in a
    /// child of this test binary and the parallel tests stay untouched.
    #[test]
    fn no_bus_is_none_and_quick() {
        let exe = env::current_exe().unwrap();
        let out = Command::new(exe)
            .args(["--exact", "color::scheme::tests::no_bus_child", "--ignored", "--nocapture"])
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("1 passed"),
            "the child test did not run"
        );
    }

    /// Run by `no_bus_is_none_and_quick` only.
    #[test]
    #[ignore = "runs in a child process with no bus"]
    fn no_bus_child() {
        // `--include-ignored` runs it on its own, with the real bus: nothing to check
        if env::var_os(CHILD).is_none() {
            return;
        }
        let start = Instant::now();
        assert_eq!(read(PORTAL_TIMEOUT), None);
        assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
    }

    #[test]
    fn timeout_wins() {
        let start = Instant::now();
        let scheme = read_with(Duration::from_millis(100), || {
            thread::sleep(Duration::from_secs(2));
            Some(1)
        });
        assert_eq!(scheme, None);
        assert!(start.elapsed() < Duration::from_millis(500), "{:?}", start.elapsed());
    }

    #[test]
    fn a_quick_call_is_returned() {
        assert_eq!(read_with(Duration::from_secs(1), || Some(1)), Some(1));
    }
}

// }}}
