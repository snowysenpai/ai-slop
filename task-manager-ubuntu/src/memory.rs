//! Proportional set size (PSS): a process's own pages plus its share of the pages it shares with others.
//! Summed over a group it is far closer to real use than RSS, which counts shared pages once per process.

use std::fs;

/// PSS in bytes. `None` when the process is gone or belongs to someone else (reading needs ptrace access).
pub fn read_pss(pid: u32) -> Option<u64> {
    let text = fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).ok()?;
    let kib: u64 = text
        .lines()
        .find_map(|l| l.strip_prefix("Pss:"))?
        .trim()
        .trim_end_matches("kB")
        .trim()
        .parse()
        .ok()?;
    Some(kib * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_own_pss() {
        let pss = read_pss(std::process::id()).expect("own smaps_rollup is readable");
        assert!(pss > 0);
    }

    #[test]
    fn missing_process_has_no_pss() {
        assert_eq!(read_pss(u32::MAX), None);
    }
}
