//! How many files the daemon may have open. macOS gives a program started from its icon 256, and
//! what that program starts the same: each agent takes three of the daemon's, so with some 80 of
//! them no agent started and git could not run (exploratory test 12/23).

use nix::sys::resource::{Resource, getrlimit, setrlimit};

/// macOS refuses more (`OPEN_MAX`), also where it reports no upper limit.
const WANTED: u64 = 10_240;

/// What to raise the limit to, when that is more than it is.
fn raised(now: u64, most: u64) -> Option<u64> {
    let to = WANTED.min(most);
    (to > now).then_some(to)
}

/// Raises this process's own limit, and so that of the agents it starts, as far as that needs no
/// rights. Failing changes nothing.
pub fn raise_limit() {
    let r = getrlimit(Resource::RLIMIT_NOFILE).and_then(|(now, most)| match raised(now, most) {
        Some(to) => setrlimit(Resource::RLIMIT_NOFILE, to, most),
        None => Ok(()),
    });
    if let Err(e) = r {
        tracing::warn!(error = %e, "limit of open files not raised");
    }
}

#[cfg(test)]
mod tests {
    use super::raised;

    #[test]
    fn the_limit_only_goes_up_and_not_past_what_is_allowed() {
        assert_eq!(raised(256, u64::MAX), Some(10_240));
        assert_eq!(raised(256, 4096), Some(4096));
        assert_eq!(raised(4096, 4096), None);
        assert_eq!(raised(1_048_576, 1_048_576), None);
    }
}
