//! Number formatting in the style of the Windows Task Manager (1024-based KB/MB/GB).

const MB: f64 = 1024.0 * 1024.0;

/// `1115.3` → `1,115.3`
fn thousands(text: &str) -> String {
    let (int, frac) = text.split_once('.').map_or((text, None), |(i, f)| (i, Some(f)));
    let mut out = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if let Some(f) = frac {
        out.push('.');
        out.push_str(f);
    }
    out
}

pub fn mb(bytes: u64) -> String {
    format!("{} MB", thousands(&short(bytes as f64 / MB)))
}

pub fn kb(bytes: u64) -> String {
    format!("{} K", thousands(&(bytes / 1024).to_string()))
}

/// One decimal, but a plain `0` for anything that would round to zero.
fn short(v: f64) -> String {
    if v < 0.05 {
        "0".into()
    } else {
        format!("{v:.1}")
    }
}

pub fn percent(v: f64) -> String {
    format!("{}%", short(v))
}

pub fn disk_rate(bytes_per_sec: f64) -> String {
    format!("{} MB/s", short(bytes_per_sec / MB))
}

pub fn net_rate(bytes_per_sec: f64) -> String {
    format!("{} Mbps", short(bytes_per_sec * 8.0 / 1e6))
}

pub fn size(bytes: u64) -> String {
    let v = bytes as f64;
    if v >= 1024.0 * MB {
        format!("{:.1} GB", v / MB / 1024.0)
    } else if v >= MB {
        format!("{:.1} MB", v / MB)
    } else {
        format!("{:.0} KB", v / 1024.0)
    }
}

/// `3.3/6.0 GB`
pub fn size_pair(used: u64, total: u64) -> String {
    let gb = |v: u64| v as f64 / MB / 1024.0;
    format!("{:.1}/{:.1} GB", gb(used), gb(total))
}

pub fn rate(bytes_per_sec: f64) -> String {
    if bytes_per_sec >= MB {
        format!("{:.1} MB/s", bytes_per_sec / MB)
    } else {
        format!("{:.0} KB/s", bytes_per_sec / 1024.0)
    }
}

fn bit_unit(bits: f64) -> (f64, &'static str) {
    if bits >= 1e9 {
        (1e9, "Gbps")
    } else if bits >= 1e6 {
        (1e6, "Mbps")
    } else {
        (1e3, "Kbps")
    }
}

pub fn bits(bytes_per_sec: f64) -> String {
    let b = bytes_per_sec * 8.0;
    let (div, unit) = bit_unit(b);
    format!("{} {unit}", short(b / div))
}

/// Two rates in the unit of the larger one: `S: 0.4 R: 7.7 Mbps`
pub fn send_receive(send: f64, receive: f64) -> String {
    let (div, unit) = bit_unit(send.max(receive) * 8.0);
    format!("S: {} R: {} {unit}", short(send * 8.0 / div), short(receive * 8.0 / div))
}

/// `d:hh:mm:ss`
pub fn uptime(secs: u64) -> String {
    format!("{}:{:02}:{:02}:{:02}", secs / 86_400, secs / 3600 % 24, secs / 60 % 60, secs % 60)
}

/// `h:mm:ss`
pub fn cpu_time(secs: u64) -> String {
    format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_like_task_manager() {
        assert_eq!(mb(1_169_477_632), "1,115.3 MB");
        assert_eq!(kb(107_672 * 1024), "107,672 K");
        assert_eq!(percent(0.01), "0%");
        assert_eq!(percent(4.31), "4.3%");
        assert_eq!(send_receive(50_000.0, 962_500.0), "S: 0.4 R: 7.7 Mbps");
        assert_eq!(uptime(137), "0:00:02:17");
        assert_eq!(cpu_time(2754), "0:45:54");
    }
}
