# Task Manager (Linux)

Windows 11 Görev Yöneticisi'nin tasarımını Linux'a taşıyan bir sistem izleyici. Rust, GTK 4 ve libadwaita ile
yazıldı. Kod ve ikonlar bu proje için sıfırdan yapıldı; içinde Microsoft'a ait bir dosya yok.

## Sayfalar

| Sayfa | Ne var |
|---|---|
| **Processes** | Uygulamalar ve arka plan süreçleri, kullanıma göre koyulaşan hücreler. "…" menüsünden ağaç ya da düz liste. Sağ tık: sonlandır, duraklat, verimlilik modu, öncelik |
| **Performance** | CPU, bellek, disk, ağ ve NVIDIA GPU grafikleri |
| **App history** | Uygulama başına CPU süresi ve ağ trafiği |
| **Startup apps** | Oturumla açılan uygulamalar, aç/kapat |
| **Users** | Kullanıcı başına kaynak kullanımı |
| **Details** | Bütün süreçler, PID ve komut satırıyla |
| **Services** | systemd hizmetleri: başlat, durdur, yeniden başlat |
| **Sensors** | Sıcaklıklar, fanlar, voltajlar (Windows'ta olmayan bir ek). Laptop'un EC'sini yormamak için 5 saniyede bir okunur |

**CPU grafiği:** grafiğe sağ tıkla (ya da "…" menüsü). *Overall utilization* tek grafik, *Logical processors* her
thread için ayrı grafik gösterir. *Show kernel times* çekirdek süresini kesikli çizgiyle ekler.

Kısayollar: `Ctrl+F` ara, `Ctrl+N` yeni görev, `Delete` görevi sonlandır.

## Kurulum

Fedora: `sudo dnf install cargo gtk4-devel libadwaita-devel`
Ubuntu 24.04+: `sudo apt install cargo libgtk-4-dev libadwaita-1-dev`

```bash
./install.sh
```

Yazı tipi olarak varsa Segoe UI, yoksa ona en yakın olan Open Sans kullanılır (Fedora: `open-sans-fonts`).

Root istemez, `~/.local` altına kurar. Kaldırmak için `./install.sh --remove`.

## Bilinmesi gerekenler

- **"—" ne demek:** Linux, başka kullanıcılara ait süreçlerin disk ve ağ kullanımını göstermez. Sıfır yazmak yerine
  çizgi konur.
- **Süreç başına ağ** yalnızca TCP'yi sayar (`ss`). QUIC/UDP trafiği süreçlerde görünmez, Performance sayfasındaki
  toplamda görünür.
- **Seyrek okunanlar:** CPU'yu yormamak için süreç başına ağ 3 saniyede bir ölçülür. Paylaşılan bellek payı, süreç belirgin
  büyüyüp küçülmedikçe dakikada bir okunur, arada tahmin edilir. GPU, Performance sayfası kapalıyken 5 yenilemede bir sorulur.
- **App history** Linux'ta hazır tutulan bir kayıt değildir, uygulama kendisi tutar
  (`~/.local/share/task-manager-ubuntu/history`). CPU süresi süreç başından beri sayılır, ağ yalnızca uygulama açıkken.
- **Startup apps** sistem girdilerini silmez; `~/.config/autostart` içine `Hidden=true` yazan bir kopya koyar, açınca o
  kopyayı kaldırır. Masaüstünün kendi parçaları (panel gibi) listede görünmez.
- **Efficiency mode** uygulamanın systemd birimine düşük CPU ağırlığı verir, oturum kapanınca sıfırlanır.
- **GPU** yalnızca NVIDIA (`nvidia-smi`). Uyuyan kart sorgulanmaz, uyandırılmaz.
- Arayüz İngilizce.

## Geliştirme

```bash
cargo test
cargo run
```

`procs.rs` ve `system.rs` `/proc` ile `/sys`'i arka planda okur, `lists.rs` bunları satırlara çevirir, `table.rs`
satırlardan yalnızca değişeni günceller, `ui.rs` pencereyi ve eylemleri kurar.
