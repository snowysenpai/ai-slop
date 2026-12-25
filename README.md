# ai-slop

Things I make for fun, together with AI assistants, and share here. "AI slop" means exactly what you think it means :D

No roadmap, no theme, no promises. If something here is useful to you, great. It works on my machine.

> 🇹🇷 Türkçe açıklama [aşağıda](#türkçe).

## What's in here

| Project | What it is |
|---|---|
| [`discord-autotranslate/`](discord-autotranslate) | BetterDiscord plugin: auto-translates the messages of people you pick, and lets you translate and check your own message before sending (Google or Azure; optional Gemini for your own messages) |
| [`discord-theme/`](discord-theme) | SnowyGlass, a BetterDiscord theme: frosted glass, neon accents, your own wallpaper and falling snow |
| [`task-manager-ubuntu/`](task-manager-ubuntu) | Task Manager: a system monitor for Linux with the look of the Windows 11 Task Manager, including per-thread CPU graphs and kernel times (Rust, GTK 4) |
| [`snowy-desktop/`](snowy-desktop) | Snowy: a Windows 11 style desktop session for Linux, written from scratch without KDE or GNOME underneath (Rust, Smithay, GTK 4) |
| [Monster Abra A5 tools](MONSTER.md) | Linux kernel driver, control center, OSD, panel widget and other helpers for my gaming laptop |

## Before you try anything

- Read the code and the project's notes first. This is hobby code, not a product.
- The Monster tools write to the laptop's embedded controller and only target one model: see the [warnings](MONSTER.md#warnings).
- Client mods like BetterDiscord are against Discord's Terms of Service. The translator sends the text it translates to the service you set up (Azure, Google Cloud or Gemini); with no key, to an unofficial Google endpoint.

No warranty. GPL-2.0, see [LICENSE](LICENSE).

---

## Türkçe

Keyfime göre, yapay zekâ ile birlikte yaptığım şeyleri paylaştığım yer. "AI slop" tam olarak o demek zaten :D

Yol haritası yok, ortak bir konu yok, söz de yok. İşine yarayan bir şey çıkarsa ne güzel. Benim makinemde çalışıyor.

- **[`discord-autotranslate/`](discord-autotranslate)**: BetterDiscord eklentisi. Seçtiğin kişilerin mesajlarını otomatik çevirir; kendi mesajını göndermeden önce çevirip kontrol edebilirsin (Google ya da Azure; kendi mesajların için isteğe bağlı Gemini).
- **[`discord-theme/`](discord-theme)**: SnowyGlass, BetterDiscord teması. Buzlu cam, neon vurgular, kendi duvar kâğıdın ve kar efekti.
- **[`task-manager-ubuntu/`](task-manager-ubuntu)**: Görev Yöneticisi. Windows 11 Görev Yöneticisi görünümünde Linux sistem izleyicisi; thread başına CPU grafiği ve kernel zamanı da var (Rust, GTK 4).
- **[`snowy-desktop/`](snowy-desktop)**: Snowy. Altında KDE ya da GNOME olmadan sıfırdan yazılmış, Windows 11 görünümünde bir Linux masaüstü oturumu (Rust, Smithay, GTK 4).
- **[Monster Abra A5 araçları](MONSTER.md#türkçe)**: Oyuncu laptopum için Linux kernel sürücüsü, kontrol merkezi, OSD, panel widget'ı ve küçük yardımcılar.

Denemeden önce koda ve notlara bak. Monster araçları laptopun gömülü denetleyicisine yazıyor ve yalnızca tek bir modeli hedefliyor. BetterDiscord gibi istemci değişiklikleri Discord'un hizmet şartlarına aykırıdır; çevirici de çevirdiği metni ayarladığın hizmete (Azure, Google Cloud ya da Gemini), anahtar yoksa Google'ın resmi olmayan bir uç noktasına gönderir.
