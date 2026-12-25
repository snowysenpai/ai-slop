//! How the system is updated: by a service of its own, so that neither a closed window nor a crash of the desktop can
//! stop it halfway. Shared because the window that asks for permission has to recognize it.

pub const UNIT: &str = "snowy-update.service";
/// Everything that dnf says, readable by everyone.
pub const LOG: &str = "/run/snowy-update.log";
/// Begins the last line of the log, followed by the number that dnf ended with.
pub const ENDED: &str = "snowy-update ended with ";

/// Starts the update as root.
pub const COMMAND: [&str; 10] = [
    "/usr/bin/systemd-run",
    "--unit=snowy-update.service",
    "--collect",
    "--quiet",
    "--service-type=exec",
    "--property=StandardOutput=truncate:/run/snowy-update.log",
    "--setenv=LC_ALL=C.UTF-8",
    "/bin/sh",
    "-c",
    "/usr/bin/dnf -y upgrade --refresh; echo \"snowy-update ended with $?\"",
];

/// Whether a command, as polkit words it, is exactly this one.
pub fn is_update(command: &str) -> bool {
    command == COMMAND.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_fit_together() {
        let all = COMMAND.join(" ");
        assert!(all.contains(UNIT) && all.contains(LOG) && all.contains(ENDED));
        assert!(is_update(&all) && !is_update(&format!("{all} ; sh")));
    }
}
