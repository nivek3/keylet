//! Only the app owns export. Neither the helper protocol nor the SDK carries a key.
mod clipboard;
mod encoding;
mod flow;
mod native;
mod window;

use crate::model::WalletError;
pub(crate) use native::install_exit_guard;
pub(crate) use window::{ExportController, run};

// Production delivery stays off pending signed-device and lifecycle validation.
// The lab target requires its own signed bundle, access group and services.
pub(crate) type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Error {
    Denied,
    Timeout,
    Interrupted,
    Copy,
    Unconfirmed,
    Gui,
    Busy,
    Cancelled,
    Authentication,
    Helper(WalletError),
}

impl From<WalletError> for Error {
    fn from(e: WalletError) -> Self {
        match e {
            WalletError::Cancelled => Self::Cancelled,
            WalletError::Authentication => Self::Authentication,
            _ => Self::Helper(e),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Denied => "EXPORT_DENIED",
            Self::Timeout => "EXPORT_TIMEOUT",
            Self::Interrupted => "EXPORT_INTERRUPTED",
            Self::Copy => "COPY_FAILED",
            Self::Unconfirmed => "CLIPBOARD_CLEANUP_UNCONFIRMED",
            Self::Gui => "GUI_UNAVAILABLE",
            Self::Busy => "EXPORT_BUSY",
            Self::Cancelled => "CANCELLED",
            Self::Authentication => "AUTHENTICATION_FAILED",
            Self::Helper(e) => return e.fmt(f),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Show,
    Copy,
}

impl Action {
    fn label(self) -> &'static str {
        match self {
            Self::Show => "Show private key / 显示私钥",
            Self::Copy => "Copy private key / 复制私钥",
        }
    }

    fn available(self) -> bool {
        crate::lab::ENABLED
    }
}

fn authorization(success: bool, no_error: bool, code: isize) -> Result<()> {
    match (success, no_error, code) {
        (true, true, 0) => Ok(()),
        (false, false, -2) => Err(Error::Cancelled),
        (false, false, -4 | -9) => Err(Error::Interrupted),
        _ => Err(Error::Authentication),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod recipient_tests;
