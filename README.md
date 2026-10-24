# ai-slop

**Linux tools for the Monster Abra A5 (Tongfang GK5MP / Uniwill) gaming laptop**: a kernel driver for fans, sensors, RGB keyboard and performance modes, plus small desktop helpers for KDE Plasma.

Weekend hacks made together with AI assistants, hence the name. They work on my machine and are documented as honestly as possible, but this is not vendor software. Read the warnings before you install anything.

> 🇹🇷 Türkçe açıklama [aşağıda](#türkçe).

## Tested hardware

| | |
|---|---|
| Laptop | Monster Abra A5 V15.5 |
| Barebone | Tongfang GK5MP5V (Uniwill EC, `UNIW0001` touchpad) |
| CPU / GPU | Intel Core i5-10300H (Comet Lake-H) / NVIDIA GTX 1650 Mobile |
| BIOS / EC | AMI Aptio N.1.07 / EC 1.19 |
| OS | Fedora 44, kernel 7.2, KDE Plasma 6 (Wayland) |

Other Tongfang/Uniwill machines (XMG, Eluktronics, Machenike, other Monster models...) share most of the EC and WMI interface, but the driver only binds to the exact DMI name above. Adapt it at your own risk.

## What's inside

| Folder | What it does |
|---|---|
| [`monster-abra-driver/`](monster-abra-driver) | Kernel driver: CPU/GPU temps and fan RPM (hwmon, cached), RGB keyboard LED, fan control, Office/Gaming mode, `platform_profile` (KDE power profiles), WMI hotkey events, keyboard backlight OSD support |
| [`monster-control-center/`](monster-control-center) | GTK4 control center (unofficial): dashboard, Office/Gaming mode, fan presets with a drag-to-edit curve, keyboard RGB and a Thermal effect |
| [`monster-osd/`](monster-osd) | Shows KDE on-screen displays for the fan button (🍃 Office / 🎮 Gaming mode) and the Fn keyboard backlight keys |
| [`touchpad-led/`](touchpad-led) | Makes the touchpad "disabled" LED work: when KDE turns the touchpad off, it is also switched off in hardware and the LED lights up |
| [`thermal-keyboard/`](thermal-keyboard) | Standalone version of the Thermal keyboard effect (use the control center's Thermal effect instead if you run it) |
| [`monster-widget/`](monster-widget) | KDE Plasma 6 panel widget: temperatures, fan speeds and Office/Gaming mode buttons |
| [`fan-curve/`](fan-curve) | Fan presets like the Windows Control Center: quiet/balanced/high in Office mode, max fan in Gaming mode, with several failsafes |
| [`fn-key/`](fn-key) | hwdb rule that stops the `Unknown key ... e078` spam in `dmesg` (it is the Fn key) |

Each folder has its own README with install steps.

## Things we learned about this laptop

These are the details I could not find anywhere when I started. Hopefully they save someone else a few evenings.

- **The EC is slow.** Every register access goes through a WMI method (`ABBC0F6F-8EA1-11D1-00A0-C90629100000`, method `0x04`), which runs BIOS AML and does a byte-by-byte EC handshake. One read takes about **60 ms**. Polling it often (for example two `watch -n 0.5 sensors`, or writing keyboard colors twice a second) caused an **EC interrupt storm of ~550 GPE/s** and made `sensors` take 6+ seconds. The driver now caches sensor values for 1 s, which brought repeated `sensors` calls down to about **10 ms**.
- **Hotkey events** arrive on a second WMI GUID, `ABBC0F72-8EA1-11D1-00A0-C90629100000`, using the standard Uniwill OSD codes: `0x3B`-`0x3F` are keyboard backlight levels 0-4, `0x35` is mute. The **fan button and the touchpad key send no WMI event** on this model.
- **The fan button** toggles EC register `0x0751` between `0xA0` ("Office mode") and `0x20` ("Gaming mode") on its own. The driver polls it every 2 s and reports it through `platform_profile`.
- **Don't poll `/sys/firmware/acpi/platform_profile`.** tuned-ppd (and power-profiles-daemon) only treat a change as coming from the hardware (the fan button here) if nobody has the file open at that moment. A widget or script that reads it every few seconds will now and then make tuned-ppd miss a fan-button press. In this repo that left the EC in Gaming mode while tuned stayed in `powersave` with turbo off. Read the driver's own `control/odm_profile` instead.
- **The mysterious `atkbd: Unknown key pressed ... setkeycodes e078`** in `dmesg` is just the **Fn key** itself. It is harmless.
- **The touchpad LED** is controlled by the PixArt touchpad itself (`093A:0255`), not by the EC. Setting the standard Precision Touchpad "Selective Reporting" feature report (ID 7, Surface Switch + Button Switch) to `0x00` turns the touchpad off and the LED on. `0x03` restores it.
- **The BIOS "Core Voltage Offset"** menu is limited to -50 mV, but it applies to both core and cache. In my testing -70 mV gave about 6% higher all-core clocks under a thermal limit. The cooler can dissipate roughly 40 W sustained.
- **No battery charge limit.** The EC reports `PROJECT_ID 0x0F` (CML gaming), has no percentage charge limit, and ignores writes to the charging profile bits, even though a support flag appears to be set.
- Mainline Linux has an official Uniwill driver (`uniwill-laptop`, by Armin Wolf), but it binds to an `INOU0000` ACPI device that this 2020 BIOS does not have. Its [register definitions](https://github.com/torvalds/linux/tree/master/drivers/platform/x86/uniwill) were very helpful.

## Warnings

- The driver writes to the embedded controller. Wrong writes can, at worst, leave fans in a bad state until the next reboot. The driver always restores automatic fan control when it unloads.
- `install.sh` signs the module with Fedora's akmods key if one exists. With Secure Boot enabled, an unsigned module will not load.
- No warranty. GPL-2.0, see [LICENSE](LICENSE).

---

## Türkçe

**Monster Abra A5 V15.5 (Tongfang GK5MP) için Linux araçları.** Fan, sıcaklık, RGB klavye ve Ofis/Oyun modu için bir kernel sürücüsü, bir de KDE Plasma için küçük yardımcılar.

Yapay zekâ ile birlikte hafta sonu yapılmış projeler, ismi de oradan geliyor 😄 Benim makinemde çalışıyorlar ama üretici yazılımı değiller.

- **`monster-abra-driver/`**: Sıcaklık ve fan sensörleri, RGB klavye, fan kontrolü, Ofis/Oyun modu ve KDE güç profili entegrasyonu
- **`monster-control-center/`**: Windows'taki Control Center'ın Linux karşılığı (resmi değil): panel, Ofis/Oyun modu, sürüklenebilir fan eğrisi, klavye RGB ve Thermal efekti
- **`monster-osd/`**: Fan tuşuna ve Fn klavye ışığı tuşlarına basınca ekranın ortasında gösterge
- **`touchpad-led/`**: Touchpad kapatılınca sol üst köşedeki LED'in yanması
- **`thermal-keyboard/`**: Klavye rengini CPU sıcaklığına göre değiştirir: serinken mavi, ısınınca kırmızı
- **`monster-widget/`**: KDE paneli için widget: sıcaklıklar, fan devirleri ve Ofis/Oyun modu düğmeleri
- **`fan-curve/`**: Windows'taki gibi fan ön ayarları: Ofis modunda sessiz/dengeli/yüksek, Oyun modunda max fan
- **`fn-key/`**: `dmesg`'deki `Unknown key ... e078` uyarısını susturur (Fn tuşunun kendisi)

Bulduğumuz ilginç şeyler:
- EC çok yavaş, tek bir okuma ~60 ms sürüyor. Sık sorgulayınca `sensors` 6 saniyeye çıkıyordu, sürücüye önbellek ekleyince 10 ms'ye indi.
- `dmesg`'deki `Unknown key ... e078` uyarısı aslında Fn tuşunun kendisi.
- BIOS'taki undervolt menüsü -50 mV ile sınırlı, ama core ve cache'e birlikte uygulanıyor.

Sorun, öneri ya da başka bir Tongfang modelinde deneme sonucun varsa issue açabilirsin.
