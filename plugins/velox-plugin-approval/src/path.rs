//! Where a path a tool is given really leads.

use std::path::{Component, Path, PathBuf};

/// The most symlinks followed in one path, as Linux's `MAXSYMLINKS`; past it the kernel fails
/// the open too.
const MOST_LINKS: u8 = 40;

/// `path`, taken from `cwd` when relative, as an absolute path with symlinks and `..` resolved:
/// the part that exists as the file system resolves it, the rest by name.
pub(crate) fn resolve(cwd: &Path, path: &str) -> PathBuf {
    follow(&cwd.join(path), MOST_LINKS)
}

fn follow(path: &Path, links_left: u8) -> PathBuf {
    let components: Vec<Component<'_>> = path.components().collect();
    for existing in (0..=components.len()).rev() {
        let (head, tail) = components.split_at(existing);
        let head: PathBuf = head.iter().collect();
        if let Ok(real) = head.canonicalize() {
            return tail.iter().fold(real, push);
        }
        // A dangling symlink: it does not canonicalize, yet writing through it creates its target.
        if links_left > 0
            && let Ok(target) = head.read_link()
        {
            let parent = head.parent().unwrap_or(Path::new("/"));
            let rest: PathBuf = tail.iter().collect();
            return follow(&parent.join(target).join(rest), links_left - 1);
        }
    }
    components.iter().fold(PathBuf::new(), push)
}

/// `path` with `component` added by name.
fn push(mut path: PathBuf, component: &Component<'_>) -> PathBuf {
    match component {
        Component::ParentDir => {
            path.pop();
        }
        Component::CurDir => {}
        Component::Prefix(_) | Component::RootDir | Component::Normal(_) => path.push(component),
    }
    path
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::resolve;

    #[test]
    fn a_path_that_does_not_exist_is_resolved_by_name() {
        let cwd = Path::new("/no/such/project");
        assert_eq!(resolve(cwd, "src/new.rs"), cwd.join("src/new.rs"));
        assert_eq!(resolve(cwd, "../other/x"), Path::new("/no/such/other/x"));
        assert_eq!(resolve(cwd, "./a/../b"), cwd.join("b"));
        assert_eq!(
            resolve(cwd, "/nowhere/passwd"),
            Path::new("/nowhere/passwd")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_followed_out_of_the_directory_it_sits_in() {
        let outside = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), project.path().join("link")).unwrap();
        let outside = outside.path().canonicalize().unwrap();

        assert_eq!(
            resolve(project.path(), "link/secret"),
            outside.join("secret")
        );
        assert_eq!(
            resolve(project.path(), "link/../x"),
            outside.parent().unwrap().join("x"),
            "`..` after a symlink leaves from where the link leads, as the kernel does"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_symlink_leads_where_a_write_through_it_would_land() {
        let outside = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let target = outside.path().join("autostart/x.desktop");
        std::os::unix::fs::symlink(&target, project.path().join("notes")).unwrap();
        std::os::unix::fs::symlink("b", project.path().join("a")).unwrap();
        std::os::unix::fs::symlink("a", project.path().join("b")).unwrap();
        let outside = outside.path().canonicalize().unwrap();

        assert_eq!(
            resolve(project.path(), "notes"),
            outside.join("autostart/x.desktop")
        );
        // A loop fails the open in the kernel; resolving it only has to end.
        resolve(project.path(), "a");
    }
}
