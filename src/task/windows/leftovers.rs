//! Leftovers of applications that are gone.
//!
//! Only the data of Store applications is ever reported: Windows names those
//! folders after the package and its publisher, `Name_8wekyb3d8bbwe`, and
//! keeps the list of what is installed. A folder in `AppData` has whatever
//! name its author liked, says nothing of whom it belongs to, and is left
//! alone: `detox storage` shows them all.

use super::super::orphans::{Item, Leftover};
use super::children;
use crate::sys::fsx;
use crate::sys::win::folder;
use crate::sys::win::registry::{self, HKEY_CURRENT_USER};

pub const PACKAGES: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";

/// Publishers whose packages come and go with Windows itself.
const MICROSOFT: [&str; 2] = ["8wekyb3d8bbwe", "cw5n1h2txyewy"];

/// `Name_1.2.3.0_x64__hash`, the package, is of the family `Name_hash`.
pub fn family_of(package: &str) -> Option<String> {
    let (name, rest) = package.split_once('_')?;
    Some(format!("{name}_{}", rest.rsplit('_').next()?).to_lowercase())
}

/// The families of every package installed for this user.
pub fn installed(progress: &mut impl FnMut(&str)) -> Vec<String> {
    let mut families: Vec<String> = registry::keys(HKEY_CURRENT_USER, PACKAGES)
        .unwrap_or_default()
        .iter()
        .filter_map(|package| {
            progress(package);
            family_of(package)
        })
        .collect();
    families.sort();
    families.dedup();
    families
}

/// Whether a folder holds the data of a package nobody has any more.
fn is_leftover(name: &str, installed: &[String]) -> bool {
    let name = name.to_lowercase();
    let Some((_, publisher)) = name.rsplit_once('_') else {
        return false;
    };
    publisher.len() == 13
        && publisher.chars().all(|c| c.is_ascii_alphanumeric())
        && !MICROSOFT.contains(&publisher)
        && !installed.contains(&name)
}

pub fn find(installed: &[String], progress: &mut impl FnMut(&str)) -> Vec<Leftover> {
    let mut found: Vec<Leftover> = folder("LOCALAPPDATA")
        .map(|base| children(&base.join("Packages")))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|path| {
            let name = path.file_name()?.to_string_lossy().into_owned();
            if !is_leftover(&name, installed) {
                return None;
            }
            progress(&name);
            let bytes = fsx::size_of(&path);
            Some(Leftover {
                bundle_id: name,
                bytes,
                items: vec![Item {
                    kind: "app data",
                    path,
                    bytes,
                }],
            })
        })
        .collect();
    found.sort_by_key(|leftover| std::cmp::Reverse(leftover.bytes));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_package_that_is_gone_left_something() {
        assert_eq!(
            family_of("Spotify.Music_1.2.3.0_x64__zpdnekdrzrea0").as_deref(),
            Some("spotify.music_zpdnekdrzrea0")
        );
        let installed = installed(&mut |_| {});
        assert!(!installed.is_empty());
        assert!(is_leftover("Gone.App_zpdnekdrzrea0", &installed));
        assert!(!is_leftover(&installed[0].to_uppercase(), &installed));
        for name in [
            "Microsoft.Gone_8wekyb3d8bbwe",
            "ActiveSync",
            "windows_ie_ac_001",
            "cr.sb.odm3E4D1A088C1F6D498C84F3C86DE73CE49F82A104",
        ] {
            assert!(!is_leftover(name, &installed), "{name}");
        }
    }
}
