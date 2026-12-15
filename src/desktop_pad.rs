//! GNOME touchpad `send-events` mode guard for switching cleanly between `KAOSS`
//! (desktop cursor disabled; touchpad drives `senselpad` only) and `DESKTOP`
//! (normal desktop cursor; `senselpad` ignores touchpad input without quitting).
//!
//! Uses `gsettings` (`org.gnome.desktop.peripherals.touchpad send-events`) instead of
//! kernel `EVIOCGRAB`, avoiding `libevdev` tracking-ID desync in `gnome-shell`.

use std::process::{Command, Stdio};

pub const GNOME_TOUCHPAD_SCHEMA: &str = "org.gnome.desktop.peripherals.touchpad";
pub const GNOME_SEND_EVENTS_KEY: &str = "send-events";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadMode {
    Kaoss,
    Desktop,
}

impl PadMode {
    pub fn toggle(self) -> Self {
        match self {
            Self::Kaoss => Self::Desktop,
            Self::Desktop => Self::Kaoss,
        }
    }

    pub fn is_kaoss(self) -> bool {
        matches!(self, Self::Kaoss)
    }
}

/// Parses `gsettings get` output (for example `'enabled'\n`), returning `None` if empty.
pub fn parse_gsettings_value(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let unquoted = trimmed
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .unwrap_or(trimmed);
    if unquoted.is_empty() {
        None
    } else {
        Some(unquoted.to_owned())
    }
}

/// Chooses the target value when restoring `DESKTOP` mode or exiting.
/// If GNOME was already left `disabled` (e.g. from an earlier crash/SIGKILL),
/// restores to `enabled` to self-heal the desktop cursor.
pub fn choose_restore_value(observed: &str) -> String {
    if observed == "disabled" {
        "enabled".to_owned()
    } else {
        observed.to_owned()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopPadState {
    mode: PadMode,
    available: bool,
    restore_value: String,
    desktop_disabled: bool,
}

impl DesktopPadState {
    /// Initializes state from startup `PadMode` and optional observed `gsettings` value.
    /// Returns `(state, optional_initial_gsettings_value_to_apply)`.
    pub fn new(
        initial_mode: PadMode,
        observed_gsettings: Option<String>,
    ) -> (Self, Option<String>) {
        let Some(obs) = observed_gsettings else {
            return (
                Self {
                    mode: initial_mode,
                    available: false,
                    restore_value: "enabled".to_owned(),
                    desktop_disabled: false,
                },
                None,
            );
        };

        let restore_value = choose_restore_value(&obs);
        let (desktop_disabled, initial_cmd) = match initial_mode {
            PadMode::Kaoss => {
                let cmd = if obs == "disabled" {
                    None
                } else {
                    Some("disabled".to_owned())
                };
                (true, cmd)
            }
            PadMode::Desktop => {
                let cmd = if obs == "disabled" {
                    Some("enabled".to_owned())
                } else {
                    None
                };
                (false, cmd)
            }
        };

        (
            Self {
                mode: initial_mode,
                available: true,
                restore_value,
                desktop_disabled,
            },
            initial_cmd,
        )
    }

    pub fn plan_set_mode(&mut self, next: PadMode) -> Option<String> {
        self.mode = next;
        if !self.available {
            return None;
        }
        match next {
            PadMode::Kaoss if !self.desktop_disabled => {
                self.desktop_disabled = true;
                Some("disabled".to_owned())
            }
            PadMode::Desktop if self.desktop_disabled => {
                self.desktop_disabled = false;
                Some(self.restore_value.clone())
            }
            _ => None,
        }
    }

    pub fn mark_set_failed(&mut self, attempted_disable: bool) {
        self.desktop_disabled = !attempted_disable;
    }

    pub fn plan_restore(&mut self) -> Option<String> {
        if self.available && self.desktop_disabled {
            self.desktop_disabled = false;
            Some(self.restore_value.clone())
        } else {
            None
        }
    }

    pub fn mode(&self) -> PadMode {
        self.mode
    }

    pub fn cursor_suppressed(&self) -> bool {
        self.available && self.desktop_disabled
    }
}

pub struct DesktopTouchpadGuard {
    state: DesktopPadState,
}

impl DesktopTouchpadGuard {
    pub fn start(initial_mode: PadMode) -> Self {
        let observed = read_send_events();
        let (mut state, initial_cmd) = DesktopPadState::new(initial_mode, observed);
        if let Some(val) = initial_cmd {
            let attempted_disable = val == "disabled";
            if !write_send_events(&val) {
                state.mark_set_failed(attempted_disable);
            }
        }
        Self { state }
    }

    pub fn toggle(&mut self) -> PadMode {
        let next = self.state.mode().toggle();
        self.set_mode(next);
        self.state.mode()
    }

    pub fn set_mode(&mut self, mode: PadMode) {
        if let Some(val) = self.state.plan_set_mode(mode) {
            let attempted_disable = val == "disabled";
            if !write_send_events(&val) {
                self.state.mark_set_failed(attempted_disable);
            }
        }
    }

    pub fn mode(&self) -> PadMode {
        self.state.mode()
    }

    pub fn cursor_suppressed(&self) -> bool {
        self.state.cursor_suppressed()
    }

    pub fn restore(&mut self) {
        if let Some(val) = self.state.plan_restore() {
            let _ = write_send_events(&val);
        }
    }
}

impl Drop for DesktopTouchpadGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

fn read_send_events() -> Option<String> {
    let out = Command::new("gsettings")
        .args(["get", GNOME_TOUCHPAD_SCHEMA, GNOME_SEND_EVENTS_KEY])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    parse_gsettings_value(&stdout)
}

fn write_send_events(value: &str) -> bool {
    Command::new("gsettings")
        .args(["set", GNOME_TOUCHPAD_SCHEMA, GNOME_SEND_EVENTS_KEY, value])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_quoted_gsettings_values() {
        assert_eq!(
            parse_gsettings_value("'enabled'\n"),
            Some("enabled".to_owned())
        );
        assert_eq!(
            parse_gsettings_value("'disabled-on-external-mouse'"),
            Some("disabled-on-external-mouse".to_owned())
        );
        assert_eq!(parse_gsettings_value("''\n"), None);
        assert_eq!(parse_gsettings_value("   "), None);
    }

    #[test]
    fn kaoss_start_toggles_to_desktop_and_restores_original_value() {
        let (mut st, init_cmd) = DesktopPadState::new(
            PadMode::Kaoss,
            Some("disabled-on-external-mouse".to_owned()),
        );
        assert_eq!(init_cmd, Some("disabled".to_owned()));
        assert_eq!(st.mode(), PadMode::Kaoss);
        assert!(st.cursor_suppressed());

        assert_eq!(
            st.plan_set_mode(PadMode::Desktop),
            Some("disabled-on-external-mouse".to_owned())
        );
        assert_eq!(st.mode(), PadMode::Desktop);
        assert!(!st.cursor_suppressed());

        assert_eq!(
            st.plan_set_mode(PadMode::Kaoss),
            Some("disabled".to_owned())
        );
        assert_eq!(st.mode(), PadMode::Kaoss);
        assert!(st.cursor_suppressed());

        assert_eq!(
            st.plan_restore(),
            Some("disabled-on-external-mouse".to_owned())
        );
        assert!(!st.cursor_suppressed());
        assert_eq!(st.plan_restore(), None);
    }

    #[test]
    fn self_heals_when_started_while_already_disabled() {
        let (mut st, init_cmd) = DesktopPadState::new(PadMode::Kaoss, Some("disabled".to_owned()));
        assert_eq!(init_cmd, None);
        assert!(st.cursor_suppressed());

        assert_eq!(
            st.plan_set_mode(PadMode::Desktop),
            Some("enabled".to_owned())
        );
        assert!(!st.cursor_suppressed());

        let (mut st2, init_cmd2) =
            DesktopPadState::new(PadMode::Desktop, Some("disabled".to_owned()));
        assert_eq!(init_cmd2, Some("enabled".to_owned()));
        assert!(!st2.cursor_suppressed());
        assert_eq!(st2.plan_restore(), None);
    }

    #[test]
    fn gracefully_handles_missing_gsettings() {
        let (mut st, init_cmd) = DesktopPadState::new(PadMode::Kaoss, None);
        assert_eq!(init_cmd, None);
        assert_eq!(st.mode(), PadMode::Kaoss);
        assert!(!st.cursor_suppressed());

        assert_eq!(st.plan_set_mode(PadMode::Desktop), None);
        assert_eq!(st.mode(), PadMode::Desktop);
        assert!(!st.cursor_suppressed());

        assert_eq!(st.plan_set_mode(PadMode::Kaoss), None);
        assert_eq!(st.mode(), PadMode::Kaoss);
        assert_eq!(st.plan_restore(), None);
    }
}
