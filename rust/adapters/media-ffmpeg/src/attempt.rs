//! Private scratch ownership shared by the native media operations.
use crate::Error;
use std::path::Path;
pub(crate) fn directory(prefix: &str, root: Option<&Path>) -> Result<tempfile::TempDir, Error> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(prefix);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    Ok(match root {
        Some(root) => builder.tempdir_in(root)?,
        None => builder.tempdir()?,
    })
}
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    #[test]
    fn attempt_is_private_from_creation_and_cleanup_owns_the_directory() {
        let parent = tempfile::tempdir().unwrap();
        let path;
        {
            let directory = directory("attempt-", Some(parent.path())).unwrap();
            path = directory.path().to_owned();
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        assert!(!path.exists());
    }
}
