//! `vx update`: install the latest release of velox, the one `docs/user/README.md` tells new
//! users to install.

use std::process::ExitCode;

use crate::ask::Stop;
use crate::cargo;
use crate::cli::Origin;
use crate::print;

/// The crate that holds the `vx` executable.
const CRATE: &str = "velox-agent";

/// The tag that moves to each release.
const RELEASE_TAG: &str = "latest";

/// Where velox is released from: the repository this build came from.
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// Installs the latest release over this one, which cargo skips when it is already installed.
pub(crate) fn run() -> ExitCode {
    print::out(&format!(
        "Updating vx {} from the `{RELEASE_TAG}` release of {REPOSITORY}.",
        env!("CARGO_PKG_VERSION")
    ));
    match cargo::install(&latest(), cargo::Install::Velox) {
        Ok(()) => {
            print::out(
                "Done. A plugin you installed is built again with `vx plugin update`; a new \
                 first-party Extra is listed by `vx plugin list`.",
            );
            ExitCode::SUCCESS
        }
        Err(Stop::Cancelled) => print::fail("cancelled", print::EXIT_FAILURE),
        Err(Stop::Failed(message)) => print::fail(&message, print::EXIT_FAILURE),
    }
}

/// What the latest release is installed from.
fn latest() -> Origin {
    Origin {
        crate_name: Some(CRATE.to_owned()),
        git: Some(REPOSITORY.to_owned()),
        tag: Some(RELEASE_TAG.to_owned()),
        ..Origin::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_latest_release_is_the_latest_tag_of_the_velox_agent_crate_in_the_repository() {
        let origin = latest();

        assert_eq!(origin.crate_name.as_deref(), Some("velox-agent"));
        assert_eq!(
            origin.git.as_deref(),
            Some("https://github.com/levlavryniuk/velox")
        );
        assert_eq!(origin.tag.as_deref(), Some("latest"));
    }
}
