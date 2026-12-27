//! Keeps the reading of a downloaded copy inside of it. What a package says about
//! itself leads to its files, and one that nobody here chose to install could say
//! `"types": "../../../.config/keys"`. Without a fence, everything is read.

use std::cell::RefCell;
use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};

thread_local! {
    static AROUND: RefCell<Option<Vec<PathBuf>>> = const { RefCell::new(None) };
}

/// As long as this is there, nothing outside of its folder is read.
pub struct Fence(Option<Vec<PathBuf>>);

/// Puts a fence around a folder.
pub fn around(folder: &Path) -> Result<Fence> {
    let folder = folder.canonicalize()?;
    Ok(Fence(AROUND.with(|around| around.replace(Some(vec![folder])))))
}

/// Lets one more folder in, such as the library of Python itself. It does nothing
/// where there is no fence.
pub fn also(folder: &Path) {
    AROUND.with(|around| if let (Some(folders), Ok(folder)) = (around.borrow_mut().as_mut(), folder.canonicalize()) { folders.push(folder) });
}

impl Drop for Fence {
    fn drop(&mut self) {
        AROUND.with(|around| *around.borrow_mut() = self.0.take());
    }
}

/// The bytes of a file of a package.
pub fn bytes(path: &Path) -> Result<Vec<u8>> {
    let inside = AROUND.with(|around| around.borrow().as_ref().map_or(Ok(true), |folders| path.canonicalize().map(|path| folders.iter().any(|folder| path.starts_with(folder)))))?;
    if inside { std::fs::read(path) } else { Err(Error::new(ErrorKind::PermissionDenied, "it is outside of the copy")) }
}

/// The text of a file of a package.
pub fn text(path: impl AsRef<Path>) -> Result<String> {
    String::from_utf8(bytes(path.as_ref())?).map_err(|_| Error::new(ErrorKind::InvalidData, "it is no text"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_outside_is_read_while_the_fence_is_there() {
        let place = tempfile::tempdir().unwrap();
        let (copy, secret) = (place.path().join("copy"), place.path().join("secret.d.ts"));
        std::fs::create_dir(&copy).unwrap();
        std::fs::write(&secret, "export declare const key: 1;").unwrap();
        std::fs::write(copy.join("own.d.ts"), "one").unwrap();
        {
            let _fence = around(&copy).unwrap();
            assert_eq!(text(copy.join("own.d.ts")).unwrap(), "one");
            also(&place.path().join("none"));
            for path in [secret.clone(), copy.join("../secret.d.ts"), copy.join("none/../../secret.d.ts"), copy.join("none")] {
                assert!(text(&path).is_err(), "{}", path.display());
            }
            also(place.path());
            assert!(text(&secret).is_ok());
        }
        assert!(text(&secret).is_ok());
    }
}
