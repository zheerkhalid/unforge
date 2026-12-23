//! Plain data types shared by every module.

use crate::util::Date;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Hive {
    Hkcu,
    Hklm,
}

impl Hive {
    pub fn short(self) -> &'static str {
        match self {
            Hive::Hkcu => "HKCU",
            Hive::Hklm => "HKLM",
        }
    }
    pub fn long(self) -> &'static str {
        match self {
            Hive::Hkcu => "HKEY_CURRENT_USER",
            Hive::Hklm => "HKEY_LOCAL_MACHINE",
        }
    }
}

/// Which registry view (64-bit or 32-bit redirected) a key is opened through.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum View {
    Default,
    V64,
    V32,
}

/// A `Software` root that is scanned. The real roots use the prefix `Software`;
/// the self-test uses a throwaway prefix so nothing real is ever touched.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RegRoot {
    pub hive: Hive,
    pub view: View,
    pub prefix: String,
}

/// A registry key: a root plus a path relative to the root's prefix.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RegKeyRef {
    pub root: RegRoot,
    pub rel: String,
}

impl RegKeyRef {
    pub fn new(root: &RegRoot, rel: impl Into<String>) -> Self {
        RegKeyRef {
            root: root.clone(),
            rel: rel.into(),
        }
    }

    /// Path below the hive as passed to the registry API (view applied separately).
    pub fn api_path(&self) -> String {
        if self.rel.is_empty() {
            self.root.prefix.clone()
        } else {
            format!("{}\\{}", self.root.prefix, self.rel)
        }
    }

    /// The path a person would see in Registry Editor (32-bit view spelled out).
    pub fn display(&self) -> String {
        let mut path = self.api_path();
        if self.root.view == View::V32 && self.root.hive == Hive::Hklm {
            let lower = path.to_ascii_lowercase();
            if lower == "software" {
                path = "SOFTWARE\\WOW6432Node".into();
            } else if lower.starts_with("software\\") && !lower.starts_with("software\\wow6432node")
            {
                path = format!("SOFTWARE\\WOW6432Node\\{}", &path[9..]);
            }
        }
        format!("{}\\{}", self.root.hive.long(), path)
    }

    /// `HKLM\Software\...` as understood by reg.exe (pair with [`Self::reg_view_flag`]).
    pub fn reg_exe_path(&self) -> String {
        format!("{}\\{}", self.root.hive.short(), self.api_path())
    }

    pub fn reg_view_flag(&self) -> Option<&'static str> {
        match self.root.view {
            View::Default => None,
            View::V64 => Some("/reg:64"),
            View::V32 => Some("/reg:32"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Source {
    /// HKLM, 64-bit view.
    Machine64,
    /// HKLM, 32-bit view (WOW6432Node).
    Machine32,
    /// HKCU: installed for the current user only.
    User,
    /// Microsoft Store (AppX / MSIX) package.
    Store,
}

impl Source {
    pub fn badge(self) -> &'static str {
        match self {
            Source::Machine64 => "64-bit",
            Source::Machine32 => "32-bit",
            Source::User => "User",
            Source::Store => "Store",
        }
    }
    pub fn describe(self) -> &'static str {
        match self {
            Source::Machine64 => "Installed for all users (64-bit)",
            Source::Machine32 => "Installed for all users (32-bit)",
            Source::User => "Installed for this user only",
            Source::Store => "Microsoft Store app",
        }
    }
}

/// One installed program (possibly merged from several registry entries).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Program {
    pub id: String,
    pub name: String,
    pub publisher: String,
    pub version: String,
    pub install_location: String,
    pub uninstall_string: String,
    pub quiet_uninstall_string: String,
    /// The program's own "change" command, empty when it has none or forbids it.
    pub modify_command: String,
    pub display_icon: String,
    pub url: String,
    pub size_bytes: Option<u64>,
    /// True when the size was measured on disk rather than read from the registry.
    pub size_measured: bool,
    pub install_date: Option<Date>,
    /// True when the date is the registry key's last-write time, not `InstallDate`.
    pub date_approximate: bool,
    pub source: Option<Source>,
    pub reg_keys: Vec<RegKeyRef>,
    pub is_system: bool,
    pub windows_installer: bool,
    pub msi_product_code: Option<String>,
    /// Store apps only.
    pub appx_full_name: Option<String>,
    pub appx_family_name: Option<String>,
}

impl Program {
    pub fn is_store(&self) -> bool {
        self.source == Some(Source::Store)
    }
    pub fn has_uninstaller(&self) -> bool {
        self.is_store()
            || !self.uninstall_string.trim().is_empty()
            || self.msi_product_code.is_some()
    }
}
