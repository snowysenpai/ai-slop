#!/usr/bin/env python3

import gi
import json
import math
import os
import shutil
import subprocess

gi.require_version("Gtk", "4.0")

from gi.repository import Gtk, Gio, GLib, Gdk, Pango


BASE = "/sys/bus/wmi/devices/ABBC0F6F-8EA1-11D1-00A0-C90629100000-10"
CONTROL = f"{BASE}/control"
LED = "/sys/class/leds/monster:rgb:kbd_backlight"

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
# The Monster logo is not shipped in the repo (trademark); install.sh --logo
# can add it. Otherwise the app uses its own icon.
LOGO = os.path.join(ROOT, "assets", "monster-logo.png")
if not os.path.exists(LOGO):
    LOGO = os.path.join(ROOT, "assets", "app-icon.png")


KEYBOARD_EFFECTS = {
    "static": {
        "title": "Static",
        "subtitle": "Use the selected RGB color",
        "swatch": "cyan",
    },
    "rainbow": {
        "title": "Rainbow",
        "subtitle": "Firmware rainbow animation",
        "swatch": "rainbow",
    },
    "breathing1": {
        "title": "Breathing White",
        "subtitle": "White breathing preset",
        "swatch": "white",
    },
    "breathing2": {
        "title": "Breathing Red",
        "subtitle": "Red breathing preset",
        "swatch": "red",
    },
    "breathing3": {
        "title": "Breathing Green",
        "subtitle": "Green breathing preset",
        "swatch": "green",
    },
    "breathing4": {
        "title": "Breathing Blue",
        "subtitle": "Blue breathing preset",
        "swatch": "blue",
    },
    "manual_cycle": {
        "title": "Manual Cycle",
        "subtitle": "Smooth userspace color cycle",
        "swatch": "manual",
    },
    "thermal": {
        "title": "Thermal",
        "subtitle": "Color follows CPU temperature",
        "swatch": "thermal",
    },
}

# Office/Gaming are switched through power-profiles (tuned-ppd), so KDE's
# power profile selector, tuned and the EC always agree.
PPD_PROFILE = {"power_save": "power-saver", "gaming": "performance"}

OFFICE_FAN_PRESETS = (
    ("otomatik", "AUTOMATIC"),
    ("sessiz", "QUIET"),
    ("dengeli", "BALANCED"),
    ("yuksek", "HIGH"),
)
GAMING_FAN_PRESETS = (
    ("otomatik", "AUTOMATIC"),
    ("max", "MAX FAN"),
)
FAN_PRESET_TITLES = dict(OFFICE_FAN_PRESETS + GAMING_FAN_PRESETS)

# Curve graph range
CURVE_T_MIN, CURVE_T_MAX = 30, 95
CURVE_P_MIN = 40          # driver's tested minimum fan speed
CURVE_EC_FROM = 85        # fan-curve hands control back to the EC here


def read_text(path, default="—"):
    try:
        with open(path, "r") as f:
            return f.read().strip()
    except Exception:
        return default


def find_hwmon():
    base = "/sys/class/hwmon"

    try:
        for item in os.listdir(base):
            path = os.path.join(base, item)

            if read_text(os.path.join(path, "name")) == "monster_abra":
                return path
    except Exception:
        pass

    return None


def read_cpu_counters():
    """Return aggregate CPU (total, idle) counters from /proc/stat."""
    try:
        with open("/proc/stat", "r") as f:
            fields = f.readline().split()

        if not fields or fields[0] != "cpu":
            return None

        values = [int(value) for value in fields[1:]]
        if len(values) < 4:
            return None

        idle = values[3]
        if len(values) > 4:
            idle += values[4]  # iowait

        return sum(values), idle
    except Exception:
        return None


def read_cpu_average_mhz():
    """Average current clock across online CPUs, with /proc/cpuinfo fallback."""
    clocks = []

    try:
        cpu_root = "/sys/devices/system/cpu"
        for name in os.listdir(cpu_root):
            if not name.startswith("cpu") or not name[3:].isdigit():
                continue

            path = os.path.join(
                cpu_root, name, "cpufreq", "scaling_cur_freq"
            )
            try:
                clocks.append(int(read_text(path, "0")) / 1000.0)
            except Exception:
                pass
    except Exception:
        pass

    if not clocks:
        try:
            with open("/proc/cpuinfo", "r") as f:
                for line in f:
                    if line.lower().startswith("cpu mhz"):
                        clocks.append(float(line.split(":", 1)[1].strip()))
        except Exception:
            pass

    if not clocks:
        return None

    return round(sum(clocks) / len(clocks))


class TelemetryCard(Gtk.Box):

    def __init__(
        self,
        icon,
        title,
        suffix="",
        maximum=100,
        show_details=False,
    ):
        super().__init__(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=4,
        )

        self.add_css_class("telemetry-card")
        self.set_hexpand(True)

        self.suffix = suffix
        self.maximum = maximum
        self.show_details = show_details

        head = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL,
            spacing=8,
        )

        icon_label = Gtk.Label(label=icon)
        icon_label.add_css_class("telemetry-icon")

        title_label = Gtk.Label(label=title)
        title_label.set_xalign(0)
        title_label.set_hexpand(True)
        title_label.add_css_class("telemetry-title")

        live = Gtk.Label(label="LIVE")
        live.add_css_class("telemetry-status")

        head.append(icon_label)
        head.append(title_label)
        head.append(live)

        self.append(head)

        self.value_label = Gtk.Label(label="—")
        self.value_label.set_xalign(0)
        self.value_label.add_css_class("telemetry-value")

        self.append(self.value_label)

        self.details_label = None
        if show_details:
            self.details_label = Gtk.Label(label="UTIL —   ·   — MHz")
            self.details_label.set_xalign(0)
            self.details_label.add_css_class("telemetry-details")
            self.append(self.details_label)

        self.progress = Gtk.ProgressBar()
        self.progress.set_fraction(0)
        self.append(self.progress)

    def set_value(self, value):
        if value is None:
            self.value_label.set_text("—")
            self.progress.set_fraction(0)
            return

        self.value_label.set_text(f"{value}{self.suffix}")

        fraction = max(
            0.0,
            min(1.0, float(value) / float(self.maximum))
        )

        self.progress.set_fraction(fraction)

    def set_details(self, utilization=None, mhz=None):
        if self.details_label is None:
            return

        util_text = (
            f"UTIL {round(utilization)}%"
            if utilization is not None
            else "UTIL —"
        )
        mhz_text = (
            f"{round(mhz)} MHz"
            if mhz is not None
            else "— MHz"
        )

        self.details_label.set_text(f"{util_text}   ·   {mhz_text}")


class MonsterWindow(Gtk.ApplicationWindow):

    def __init__(self, app):
        super().__init__(application=app)

        self.set_title("Monster Control Center")
        self.set_default_size(1180, 760)
        self.set_size_request(940, 640)

        # Sistem temasının titlebar'ını tamamen kaldır.
        self.set_decorated(False)

        self.hwmon = find_hwmon()
        self.nav_buttons = {}

        self.backend = None
        self.updating_ui = False

        self.brightness_write_timer = None

        # Cooling: presets/curves of the fan-curve service
        self.fan_presets = ["otomatik", "otomatik"]   # office, gaming
        self.fan_curves = {}
        self.drag_index = None
        self.drag_points = None
        self.live_cpu_temp = None
        self.odm_profile = "offline"
        self.ppd = None

        self.keyboard_effect = "static"
        self.keyboard_color = (0, 255, 255)
        self.keyboard_effect_buttons = {}
        self.rgb_css_provider = None

        self._cpu_counters = read_cpu_counters()
        self._nvidia_smi = shutil.which("nvidia-smi")

        root = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
        )
        root.add_css_class("app-root")

        self.set_child(root)

        root.append(self.build_titlebar())

        body = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL,
        )
        body.set_vexpand(True)

        root.append(body)

        body.append(self.build_sidebar())

        self.stack = Gtk.Stack()
        self.stack.set_hexpand(True)
        self.stack.set_vexpand(True)
        self.stack.set_transition_duration(180)
        self.stack.set_transition_type(
            Gtk.StackTransitionType.CROSSFADE
        )

        body.append(self.stack)

        self.build_dashboard()
        self.build_performance()
        self.build_cooling()
        self.build_keyboard()

        self.set_page("dashboard")

        self.connect_backend()

        GLib.timeout_add(1000, self.refresh)
        self.refresh()

    # =========================================================
    # TITLEBAR
    # =========================================================

    def build_titlebar(self):

        header = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL,
            spacing=0,
        )
        header.add_css_class("titlebar")
        header.set_hexpand(True)

        # ---------------------------------------------------------
        # LEFT: fixed-width brand slot
        # ---------------------------------------------------------
        left_group = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL,
            spacing=10,
        )
        left_group.add_css_class("title-left")
        left_group.set_size_request(320, -1)
        left_group.set_hexpand(False)
        left_group.set_halign(Gtk.Align.START)
        left_group.set_valign(Gtk.Align.CENTER)

        mark = Gtk.Box()
        mark.add_css_class("logo-plate")
        mark.set_size_request(46, 46)
        mark.set_hexpand(False)
        mark.set_vexpand(False)
        mark.set_halign(Gtk.Align.CENTER)
        mark.set_valign(Gtk.Align.CENTER)

        if os.path.exists(LOGO):
            mark_image = Gtk.Picture.new_for_filename(LOGO)
            mark_image.set_content_fit(Gtk.ContentFit.CONTAIN)
            mark_image.set_can_shrink(True)
            mark_image.set_size_request(38, 38)
            mark_image.set_halign(Gtk.Align.CENTER)
            mark_image.set_valign(Gtk.Align.CENTER)
            mark.append(mark_image)
        else:
            mark_text = Gtk.Label(label="M")
            mark_text.set_markup(
                '<span foreground="#58ff7c" weight="900" size="15000">M</span>'
            )
            mark.append(mark_text)

        left_group.append(mark)

        brand = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=0,
        )
        brand.add_css_class("brand-wrap")
        brand.set_hexpand(False)
        brand.set_halign(Gtk.Align.START)
        brand.set_valign(Gtk.Align.CENTER)

        name = Gtk.Label(label="Monster Control Center")
        name.set_xalign(0)
        name.set_yalign(0.5)
        name.add_css_class("brand-name")

        model = Gtk.Label(label="Abra A5 V15.5")
        model.set_xalign(0)
        model.set_yalign(0.5)
        model.add_css_class("brand-model")

        brand.append(name)
        brand.append(model)
        left_group.append(brand)

        header.append(left_group)

        # The middle is the only flexible area.
        spacer = Gtk.Box()
        spacer.set_hexpand(True)
        header.append(spacer)

        # ---------------------------------------------------------
        # RIGHT: fixed-width status + window controls slot
        # ---------------------------------------------------------
        right_group = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL,
            spacing=6,
        )
        right_group.add_css_class("title-right")
        right_group.set_size_request(226, -1)
        right_group.set_hexpand(False)
        right_group.set_halign(Gtk.Align.END)
        right_group.set_valign(Gtk.Align.CENTER)

        status = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL,
            spacing=5,
        )
        status.add_css_class("driver-pill")
        status.set_size_request(92, 30)
        status.set_hexpand(False)
        status.set_vexpand(False)
        status.set_halign(Gtk.Align.END)
        status.set_valign(Gtk.Align.CENTER)
        self.driver_pill = status

        # Use a glyph instead of a Gtk.Box so it can never stretch vertically.
        self.driver_dot = Gtk.Label(label="●")
        self.driver_dot.add_css_class("driver-dot")
        self.driver_dot.set_halign(Gtk.Align.CENTER)
        self.driver_dot.set_valign(Gtk.Align.CENTER)

        self.driver_status = Gtk.Label(label="Connected")
        self.driver_status.add_css_class("driver-text")
        self.driver_status.set_hexpand(False)
        self.driver_status.set_halign(Gtk.Align.CENTER)
        self.driver_status.set_valign(Gtk.Align.CENTER)
        self.driver_status.set_single_line_mode(True)
        self.driver_status.set_ellipsize(Pango.EllipsizeMode.END)
        self.driver_status.set_width_chars(9)
        self.driver_status.set_max_width_chars(9)

        status.append(self.driver_dot)
        status.append(self.driver_status)
        right_group.append(status)

        minimize = Gtk.Button(label="—")
        minimize.add_css_class("window-button")
        minimize.set_size_request(34, 34)
        minimize.connect(
            "clicked",
            lambda *_: self.minimize()
        )

        maximize = Gtk.Button(label="□")
        maximize.add_css_class("window-button")
        maximize.set_size_request(34, 34)
        maximize.connect(
            "clicked",
            self.toggle_maximize
        )

        close = Gtk.Button(label="×")
        close.add_css_class("window-button")
        close.add_css_class("close")
        close.set_size_request(38, 38)
        close.connect(
            "clicked",
            lambda *_: self.close()
        )

        right_group.append(minimize)
        right_group.append(maximize)
        right_group.append(close)

        header.append(right_group)

        handle = Gtk.WindowHandle()
        handle.set_child(header)

        return handle

    def toggle_maximize(self, *_):
        if self.is_maximized():
            self.unmaximize()
        else:
            self.maximize()

    # =========================================================
    # SIDEBAR
    # =========================================================

    def nav_button(self, number, title, page):

        button = Gtk.Button()
        button.add_css_class("nav-button")
        button.set_hexpand(False)
        button.set_halign(Gtk.Align.FILL)

        row = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL,
            spacing=8,
        )

        num = Gtk.Label(label=number)
        num.add_css_class("nav-number")

        label = Gtk.Label(label=title)
        label.set_xalign(0)
        label.set_hexpand(True)
        label.add_css_class("nav-label")

        row.append(num)
        row.append(label)

        button.set_child(row)

        button.connect(
            "clicked",
            lambda *_: self.set_page(page)
        )

        self.nav_buttons[page] = button

        return button

    def build_sidebar(self):

        sidebar = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=2,
        )

        sidebar.add_css_class("sidebar")
        sidebar.set_size_request(185, -1)

        caption = Gtk.Label(label="SYSTEM CONTROL")
        caption.set_xalign(0)
        caption.add_css_class("sidebar-caption")

        sidebar.append(caption)

        sidebar.append(
            self.nav_button("01", "Dashboard", "dashboard")
        )
        sidebar.append(
            self.nav_button("02", "Performance", "performance")
        )
        sidebar.append(
            self.nav_button("03", "Cooling", "cooling")
        )
        sidebar.append(
            self.nav_button("04", "Keyboard", "keyboard")
        )

        spacer = Gtk.Box()
        spacer.set_vexpand(True)
        sidebar.append(spacer)

        device = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=3,
        )
        device.add_css_class("device-box")

        d1 = Gtk.Label(label="Monster Abra")
        d1.set_xalign(0)
        d1.add_css_class("device-title")

        d2 = Gtk.Label(label="GK5MP5V · CML")
        d2.set_xalign(0)
        d2.add_css_class("device-subtitle")

        d3 = Gtk.Label(label="monster_abra v0.1")
        d3.set_xalign(0)
        d3.add_css_class("device-subtitle")

        device.append(d1)
        device.append(d2)
        device.append(d3)

        sidebar.append(device)

        return sidebar

    # =========================================================
    # PAGE HELPERS
    # =========================================================

    def create_page(self, eyebrow, title, subtitle):

        scroll = Gtk.ScrolledWindow()
        scroll.add_css_class("content-scroll")
        scroll.set_hexpand(True)
        scroll.set_vexpand(True)

        content = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=12,
        )
        content.add_css_class("content")

        eye = Gtk.Label(label=eyebrow)
        eye.set_xalign(0)
        eye.add_css_class("eyebrow")

        heading = Gtk.Label(label=title)
        heading.set_xalign(0)
        heading.add_css_class("page-title")

        sub = Gtk.Label(label=subtitle)
        sub.set_xalign(0)
        sub.add_css_class("page-subtitle")

        content.append(eye)
        content.append(heading)
        content.append(sub)

        scroll.set_child(content)

        return scroll, content

    # =========================================================
    # DASHBOARD
    # =========================================================

    def build_dashboard(self):

        page, box = self.create_page(
            "LIVE HARDWARE",
            "System Overview",
            "Real-time telemetry directly from the embedded controller",
        )

        grid = Gtk.Grid(
            column_spacing=14,
            row_spacing=14,
        )

        grid.set_column_homogeneous(True)
        grid.set_hexpand(True)

        self.cpu_card = TelemetryCard(
            "◉",
            "CPU",
            " °C",
            100,
            show_details=True,
        )

        self.gpu_card = TelemetryCard(
            "◆",
            "GPU",
            " °C",
            100,
            show_details=True,
        )

        self.fan1_card = TelemetryCard(
            "✦",
            "MAIN FAN",
            " RPM",
            5500,
        )

        self.fan2_card = TelemetryCard(
            "✦",
            "SECONDARY FAN",
            " RPM",
            5500,
        )

        grid.attach(self.cpu_card, 0, 0, 1, 1)
        grid.attach(self.gpu_card, 1, 0, 1, 1)
        grid.attach(self.fan1_card, 0, 1, 1, 1)
        grid.attach(self.fan2_card, 1, 1, 1, 1)

        box.append(grid)

        state = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=4,
        )
        state.add_css_class("panel")

        title = Gtk.Label(label="Current State")
        title.set_xalign(0)
        title.add_css_class("panel-heading")

        description = Gtk.Label(
            label="Current firmware control state"
        )
        description.set_xalign(0)
        description.add_css_class("panel-description")

        state.append(title)
        state.append(description)

        profile_row = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL,
        )
        profile_row.add_css_class("state-row")

        p_label = Gtk.Label(
            label="Performance profile"
        )
        p_label.add_css_class("state-label")
        p_label.set_hexpand(True)
        p_label.set_xalign(0)

        self.profile_value = Gtk.Label()
        self.profile_value.add_css_class("state-value")
        self.profile_value.add_css_class("green")

        profile_row.append(p_label)
        profile_row.append(self.profile_value)

        fan_row = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL,
        )
        fan_row.add_css_class("state-row")

        f_label = Gtk.Label(label="Fan control")
        f_label.add_css_class("state-label")
        f_label.set_hexpand(True)
        f_label.set_xalign(0)

        self.fan_value = Gtk.Label()
        self.fan_value.add_css_class("state-value")
        self.fan_value.add_css_class("green")

        fan_row.append(f_label)
        fan_row.append(self.fan_value)

        state.append(profile_row)
        state.append(fan_row)

        box.append(state)

        notice = Gtk.Box()
        notice.add_css_class("notice")

        nt = Gtk.Label(
            label="EC communication is active · telemetry refreshes every second"
        )
        nt.set_xalign(0)
        nt.add_css_class("notice-text")

        notice.append(nt)
        box.append(notice)

        self.stack.add_named(page, "dashboard")

    # =========================================================
    # PERFORMANCE
    # =========================================================

    def profile_card(self, title, subtitle, key):

        button = Gtk.Button()
        button.add_css_class("mode-card")
        button.set_hexpand(True)

        content = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=6,
        )

        name = Gtk.Label(label=title)
        name.set_xalign(0)
        name.add_css_class("mode-card-title")

        desc = Gtk.Label(label=subtitle)
        desc.set_xalign(0)
        desc.set_wrap(True)
        desc.add_css_class("mode-card-subtitle")

        status = Gtk.Label(label="")
        status.set_xalign(0)
        status.add_css_class("mode-card-state")

        # Live facts for the active mode (turbo, tuned profile)
        details = Gtk.Label(label="")
        details.set_xalign(0)
        details.set_wrap(True)
        details.add_css_class("mode-card-details")

        content.append(name)
        content.append(desc)
        content.append(status)
        content.append(details)

        button.set_child(content)

        button.connect(
            "clicked",
            lambda _button, profile=key:
                self.set_profile(profile)
        )

        self.profile_buttons[key] = (button, status, details)

        return button

    def build_performance(self):

        page, box = self.create_page(
            "POWER MANAGEMENT",
            "Performance Mode",
            "The same two modes as the fan button next to the power button",
        )

        self.profile_buttons = {}

        grid = Gtk.Grid(
            column_spacing=12,
            row_spacing=12,
        )
        grid.set_column_homogeneous(True)

        office = self.profile_card(
            "Office",
            "Lower CPU power, cooler and quieter. Fan presets: "
            "automatic, quiet, balanced, high.",
            "power_save",
        )

        gaming = self.profile_card(
            "Gaming",
            "Full CPU power and turbo. Fan presets: automatic or max fan.",
            "gaming",
        )

        grid.attach(office, 0, 0, 1, 1)
        grid.attach(gaming, 1, 0, 1, 1)

        box.append(grid)

        advanced = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=12,
        )
        advanced.add_css_class("panel")

        a1 = Gtk.Label(label="Advanced firmware profiles")
        a1.set_xalign(0)
        a1.add_css_class("panel-heading")

        a2 = Gtk.Label(
            label="Other EC profiles the fan button never selects. "
                  "KDE shows them as Performance."
        )
        a2.set_xalign(0)
        a2.set_wrap(True)
        a2.add_css_class("panel-description")

        row = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL,
            spacing=9,
        )

        self.advanced_profile_buttons = {}
        for key, label in (("enthusiast", "ENTHUSIAST"), ("overboost", "OVERBOOST")):
            button = Gtk.Button(label=label)
            button.add_css_class("cooling-button")
            button.set_hexpand(True)
            button.connect(
                "clicked",
                lambda _button, profile=key: self.set_profile(profile)
            )
            self.advanced_profile_buttons[key] = button
            row.append(button)

        hint = Gtk.Label(
            label="EC values: Office 0xA0 · Gaming 0x20 · Enthusiast 0x00 · Overboost 0x10"
        )
        hint.set_xalign(0)
        hint.add_css_class("small-info")

        advanced.append(a1)
        advanced.append(a2)
        advanced.append(row)
        advanced.append(hint)

        box.append(advanced)

        self.stack.add_named(page, "performance")

    # =========================================================
    # COOLING
    # =========================================================

    def fan_preset_row(self, mode, presets):

        row = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL,
            spacing=9,
        )

        buttons = {}
        for key, label in presets:
            button = Gtk.Button(label=label)
            button.add_css_class(
                "max-fan-button" if key == "max" else "cooling-button"
            )
            button.set_hexpand(True)
            button.connect(
                "clicked",
                lambda _button, preset=key: self.set_fan_preset(mode, preset)
            )
            buttons[key] = button
            row.append(button)

        return row, buttons

    def fan_mode_panel(self, title, subtitle, mode, presets):

        panel = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=12,
        )
        panel.add_css_class("panel")

        header = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL,
            spacing=10,
        )

        labels = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=3,
        )
        labels.set_hexpand(True)

        heading = Gtk.Label(label=title)
        heading.set_xalign(0)
        heading.add_css_class("panel-heading")

        desc = Gtk.Label(label=subtitle)
        desc.set_xalign(0)
        desc.add_css_class("panel-description")

        labels.append(heading)
        labels.append(desc)

        badge = Gtk.Label(label="ACTIVE MODE")
        badge.add_css_class("mode-badge")
        badge.set_valign(Gtk.Align.CENTER)

        header.append(labels)
        header.append(badge)

        row, buttons = self.fan_preset_row(mode, presets)

        panel.append(header)
        panel.append(row)

        return panel, buttons, badge

    def build_cooling(self):

        page, box = self.create_page(
            "THERMAL CONTROL",
            "Cooling",
            "Fan presets like the Windows Control Center, per performance mode",
        )

        # Live state
        status = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL,
            spacing=12,
        )
        status.add_css_class("panel")

        status_labels = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=3,
        )
        status_labels.set_hexpand(True)

        s1 = Gtk.Label(label="Fan controller")
        s1.set_xalign(0)
        s1.add_css_class("panel-heading")

        self.fan_owner_desc = Gtk.Label(label="")
        self.fan_owner_desc.set_xalign(0)
        self.fan_owner_desc.add_css_class("panel-description")

        status_labels.append(s1)
        status_labels.append(self.fan_owner_desc)

        self.fan_owner_value = Gtk.Label(label="—")
        self.fan_owner_value.add_css_class("state-value")
        self.fan_owner_value.add_css_class("green")
        self.fan_owner_value.set_valign(Gtk.Align.CENTER)

        status.append(status_labels)
        status.append(self.fan_owner_value)

        box.append(status)

        office_panel, self.office_fan_buttons, self.office_badge = self.fan_mode_panel(
            "Office mode",
            "Quiet, balanced and high follow the curves below",
            "office",
            OFFICE_FAN_PRESETS,
        )
        gaming_panel, self.gaming_fan_buttons, self.gaming_badge = self.fan_mode_panel(
            "Gaming mode",
            "Let the EC decide, or run both fans at full speed",
            "gaming",
            GAMING_FAN_PRESETS,
        )

        self.office_panel = office_panel
        box.append(office_panel)
        box.append(gaming_panel)

        # Curve editor
        curve_panel = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=12,
        )
        curve_panel.add_css_class("panel")

        curve_header = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL,
            spacing=10,
        )

        curve_labels = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=3,
        )
        curve_labels.set_hexpand(True)

        self.curve_title = Gtk.Label(label="Fan curve")
        self.curve_title.set_xalign(0)
        self.curve_title.add_css_class("panel-heading")

        self.curve_desc = Gtk.Label(
            label="Drag the points to edit. Above the last point the EC takes over."
        )
        self.curve_desc.set_xalign(0)
        self.curve_desc.add_css_class("panel-description")

        curve_labels.append(self.curve_title)
        curve_labels.append(self.curve_desc)

        self.curve_reset = Gtk.Button(label="RESET")
        self.curve_reset.add_css_class("cooling-button")
        self.curve_reset.add_css_class("small-button")
        self.curve_reset.set_valign(Gtk.Align.CENTER)
        self.curve_reset.connect("clicked", lambda *_: self.reset_fan_curves())

        curve_header.append(curve_labels)
        curve_header.append(self.curve_reset)

        self.curve_area = Gtk.DrawingArea()
        self.curve_area.set_content_height(250)
        self.curve_area.set_hexpand(True)
        self.curve_area.set_draw_func(self.draw_curve)

        drag = Gtk.GestureDrag()
        drag.connect("drag-begin", self.on_curve_drag_begin)
        drag.connect("drag-update", self.on_curve_drag_update)
        drag.connect("drag-end", self.on_curve_drag_end)
        self.curve_area.add_controller(drag)

        self.curve_point_label = Gtk.Label(label="")
        self.curve_point_label.set_xalign(0)
        self.curve_point_label.add_css_class("small-info")

        curve_panel.append(curve_header)
        curve_panel.append(self.curve_area)
        curve_panel.append(self.curve_point_label)

        self.curve_panel = curve_panel
        box.append(curve_panel)

        safety = Gtk.Label(
            label="Safety: curves end at 85 °C at the latest, the fan-curve "
                  "service returns fans to the EC when it stops, and the driver "
                  "does so at 88 °C on its own."
        )
        safety.set_xalign(0)
        safety.set_wrap(True)
        safety.add_css_class("small-info")
        box.append(safety)

        self.stack.add_named(page, "cooling")

    # ---------------------------------------------------------
    # Curve graph
    # ---------------------------------------------------------

    def curve_preset(self):
        """Office preset whose curve is shown (QUIET when on automatic)."""
        office = self.fan_presets[0]
        return office if office in ("sessiz", "dengeli", "yuksek") else "sessiz"

    def curve_geometry(self, width, height):
        left, right, top, bottom = 38, 14, 12, 26
        return left, top, max(1, width - left - right), max(1, height - top - bottom)

    def curve_to_xy(self, temp, percent, geom):
        left, top, w, h = geom
        x = left + (temp - CURVE_T_MIN) / (CURVE_T_MAX - CURVE_T_MIN) * w
        y = top + (1 - percent / 100) * h
        return x, y

    def xy_to_curve(self, x, y, geom):
        left, top, w, h = geom
        temp = CURVE_T_MIN + (x - left) / w * (CURVE_T_MAX - CURVE_T_MIN)
        percent = (1 - (y - top) / h) * 100
        return temp, percent

    def curve_points(self):
        if self.drag_points is not None:
            return self.drag_points
        return self.fan_curves.get(self.curve_preset(), [])

    def draw_curve(self, area, cr, width, height):

        geom = self.curve_geometry(width, height)
        left, top, w, h = geom
        points = self.curve_points()
        active = (self.fan_presets[0] in ("sessiz", "dengeli", "yuksek")
                  and self.odm_profile == "power_save")
        green = (0.345, 1.0, 0.486)
        accent = green if active else (0.45, 0.50, 0.56)

        cr.select_font_face("Sans")
        cr.set_font_size(9.5)

        # EC zone (past the curve / 85 °C)
        ec_from = min(points[-1][0], CURVE_EC_FROM) if points else CURVE_EC_FROM
        ex, _ = self.curve_to_xy(ec_from, 0, geom)
        cr.set_source_rgba(0.93, 0.25, 0.33, 0.07)
        cr.rectangle(ex, top, left + w - ex, h)
        cr.fill()
        cr.set_source_rgba(0.93, 0.35, 0.42, 0.75)
        cr.move_to(ex + 6, top + 13)
        cr.show_text("EC")

        # Below the driver's minimum speed
        _, ymin = self.curve_to_xy(0, CURVE_P_MIN, geom)
        cr.set_source_rgba(1, 1, 1, 0.025)
        cr.rectangle(left, ymin, w, top + h - ymin)
        cr.fill()

        # Grid + labels
        cr.set_line_width(1)
        for percent in range(0, 101, 20):
            _, y = self.curve_to_xy(0, percent, geom)
            cr.set_source_rgba(1, 1, 1, 0.06)
            cr.move_to(left, round(y) + 0.5)
            cr.line_to(left + w, round(y) + 0.5)
            cr.stroke()
            cr.set_source_rgba(0.44, 0.48, 0.54, 1)
            cr.move_to(4, y + 3)
            cr.show_text(f"{percent}%")
        for temp in range(40, CURVE_T_MAX + 1, 10):
            x, _ = self.curve_to_xy(temp, 0, geom)
            cr.set_source_rgba(1, 1, 1, 0.06)
            cr.move_to(round(x) + 0.5, top)
            cr.line_to(round(x) + 0.5, top + h)
            cr.stroke()
            cr.set_source_rgba(0.44, 0.48, 0.54, 1)
            cr.move_to(x - 10, top + h + 16)
            cr.show_text(f"{temp}°C")

        if not points:
            return

        coords = [self.curve_to_xy(t, max(p, CURVE_P_MIN), geom) for t, p in points]
        first_x, first_y = coords[0]

        # Filled area under the curve
        cr.move_to(left, first_y)
        for x, y in coords:
            cr.line_to(x, y)
        cr.line_to(coords[-1][0], top + h)
        cr.line_to(left, top + h)
        cr.close_path()
        cr.set_source_rgba(*accent, 0.10)
        cr.fill()

        # Curve line
        cr.set_line_width(2.5)
        cr.set_line_join(1)  # round
        cr.move_to(left, first_y)
        for x, y in coords:
            cr.line_to(x, y)
        cr.set_source_rgba(*accent, 0.95)
        cr.stroke()

        # Points
        for i, (x, y) in enumerate(coords):
            r = 7 if i == self.drag_index else 5
            cr.arc(x, y, r, 0, 2 * math.pi)
            cr.set_source_rgb(0.06, 0.09, 0.11)
            cr.fill_preserve()
            cr.set_source_rgba(*accent, 1)
            cr.set_line_width(2)
            cr.stroke()

        # Live CPU temperature
        temp = self.live_cpu_temp
        if temp is not None and CURVE_T_MIN <= temp <= CURVE_T_MAX:
            x, _ = self.curve_to_xy(temp, 0, geom)
            cr.set_source_rgba(1, 1, 1, 0.55)
            cr.set_line_width(1)
            cr.set_dash([4, 4])
            cr.move_to(round(x) + 0.5, top)
            cr.line_to(round(x) + 0.5, top + h)
            cr.stroke()
            cr.set_dash([])
            cr.move_to(x + 5, top + h - 6)
            cr.show_text(f"CPU {temp:.0f}°C")

    def on_curve_drag_begin(self, gesture, x, y):

        width = self.curve_area.get_width()
        height = self.curve_area.get_height()
        geom = self.curve_geometry(width, height)
        points = self.fan_curves.get(self.curve_preset(), [])

        best, best_dist = None, 14.0
        for i, (t, p) in enumerate(points):
            px, py = self.curve_to_xy(t, max(p, CURVE_P_MIN), geom)
            dist = math.hypot(px - x, py - y)
            if dist < best_dist:
                best, best_dist = i, dist

        if best is None:
            gesture.set_state(Gtk.EventSequenceState.DENIED)
            return

        self.drag_index = best
        self.drag_points = [list(point) for point in points]
        self.drag_origin = (x, y)
        self.update_curve_point_label()
        self.curve_area.queue_draw()

    def on_curve_drag_update(self, gesture, dx, dy):

        if self.drag_index is None:
            return

        geom = self.curve_geometry(
            self.curve_area.get_width(),
            self.curve_area.get_height(),
        )
        ox, oy = self.drag_origin
        temp, percent = self.xy_to_curve(ox + dx, oy + dy, geom)

        i = self.drag_index
        points = self.drag_points
        low = points[i - 1][0] + 1 if i > 0 else CURVE_T_MIN
        high = points[i + 1][0] - 1 if i < len(points) - 1 else CURVE_T_MAX

        points[i][0] = round(max(low, min(high, temp)))
        points[i][1] = round(max(CURVE_P_MIN, min(100, percent)))

        self.update_curve_point_label()
        self.curve_area.queue_draw()

    def on_curve_drag_end(self, gesture, dx, dy):

        if self.drag_index is None:
            return

        curves = dict(self.fan_curves)
        curves[self.curve_preset()] = self.drag_points
        self.drag_index = None
        self.drag_points = None

        if self.backend_call("SetFanCurves", "(s)", (json.dumps(curves),)):
            self.fan_curves = curves
        self.update_curve_point_label()
        self.curve_area.queue_draw()

    def update_curve_point_label(self):
        if self.drag_index is None:
            self.curve_point_label.set_text(
                "Drag a point to change it · saved to /etc/monster-fancurve.json"
            )
        else:
            t, p = self.drag_points[self.drag_index]
            self.curve_point_label.set_text(f"Point {self.drag_index + 1}: {t}°C → {p}%")

    def load_fan_curves(self):
        raw = self.backend_query("GetFanCurves", None)
        try:
            self.fan_curves = json.loads(raw) if raw else {}
        except ValueError:
            self.fan_curves = {}
        if hasattr(self, "curve_area"):
            self.curve_area.queue_draw()

    def reset_fan_curves(self):
        if self.backend_call("ResetFanCurves"):
            self.load_fan_curves()

    # =========================================================
    # KEYBOARD
    # =========================================================

    def effect_button(self, key):

        meta = KEYBOARD_EFFECTS[key]

        button = Gtk.Button()
        button.add_css_class("effect-button")
        button.set_hexpand(True)

        content = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL,
            spacing=11,
        )

        swatch = Gtk.Box()
        swatch.add_css_class("effect-swatch")
        swatch.add_css_class(meta["swatch"])
        swatch.set_size_request(13, 13)

        labels = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=2,
        )
        labels.set_hexpand(True)

        title = Gtk.Label(label=meta["title"])
        title.set_xalign(0)
        title.add_css_class("effect-title")

        subtitle = Gtk.Label(label=meta["subtitle"])
        subtitle.set_xalign(0)
        subtitle.set_wrap(True)
        subtitle.add_css_class("effect-subtitle")

        labels.append(title)
        labels.append(subtitle)

        state = Gtk.Label(label="")
        state.add_css_class("effect-state")

        content.append(swatch)
        content.append(labels)
        content.append(state)

        button.set_child(content)
        button.connect(
            "clicked",
            lambda _button, effect=key:
                self.set_keyboard_effect(effect)
        )

        self.keyboard_effect_buttons[key] = (button, state)
        return button


    def build_keyboard(self):

        page, box = self.create_page(
            "LIGHTING",
            "Keyboard RGB",
            "Configure lighting effects, color and brightness",
        )

        # -----------------------------------------------------
        # Effects
        # -----------------------------------------------------
        effects = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=12,
        )
        effects.add_css_class("panel")

        effect_head = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL,
            spacing=12,
        )

        effect_head_text = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=2,
        )
        effect_head_text.set_hexpand(True)

        heading = Gtk.Label(label="Lighting Effect")
        heading.set_xalign(0)
        heading.add_css_class("panel-heading")

        description = Gtk.Label(
            label="Firmware presets plus the userspace manual cycle and thermal effect"
        )
        description.set_xalign(0)
        description.add_css_class("panel-description")

        effect_head_text.append(heading)
        effect_head_text.append(description)

        self.effect_value = Gtk.Label(label="STATIC")
        self.effect_value.add_css_class("keyboard-effect-value")

        effect_head.append(effect_head_text)
        effect_head.append(self.effect_value)
        effects.append(effect_head)

        effect_grid = Gtk.Grid(
            column_spacing=10,
            row_spacing=10,
        )
        effect_grid.set_column_homogeneous(True)
        effect_grid.set_hexpand(True)

        effect_order = [
            "static",
            "rainbow",
            "breathing1",
            "breathing2",
            "breathing3",
            "breathing4",
            "manual_cycle",
            "thermal",
        ]

        for index, key in enumerate(effect_order):
            row = index // 2
            column = index % 2
            effect_grid.attach(
                self.effect_button(key),
                column,
                row,
                1,
                1,
            )

        effects.append(effect_grid)
        box.append(effects)

        # -----------------------------------------------------
        # Brightness + static color
        # -----------------------------------------------------
        preview = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=14,
        )
        preview.add_css_class("panel")

        controls_head = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL,
            spacing=12,
        )

        controls_text = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=2,
        )
        controls_text.set_hexpand(True)

        controls_heading = Gtk.Label(label="Lighting Controls")
        controls_heading.set_xalign(0)
        controls_heading.add_css_class("panel-heading")

        self.color_mode_hint = Gtk.Label(
            label="Static mode · custom color enabled"
        )
        self.color_mode_hint.set_xalign(0)
        self.color_mode_hint.add_css_class("panel-description")

        controls_text.append(controls_heading)
        controls_text.append(self.color_mode_hint)
        controls_head.append(controls_text)

        preview.append(controls_head)

        glow = Gtk.Box()
        glow.add_css_class("rgb-glow")
        self.rgb_glow = glow
        preview.append(glow)

        # A small provider lets the preview follow the stored static color.
        self.rgb_css_provider = Gtk.CssProvider()
        Gtk.StyleContext.add_provider_for_display(
            Gdk.Display.get_default(),
            self.rgb_css_provider,
            Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION + 150,
        )

        brightness_label = Gtk.Label(label="Brightness")
        brightness_label.set_xalign(0)
        brightness_label.add_css_class("keyboard-control-label")
        preview.append(brightness_label)

        self.brightness_scale = Gtk.Scale.new_with_range(
            Gtk.Orientation.HORIZONTAL,
            0,
            200,
            1,
        )

        self.brightness_scale.set_hexpand(True)
        self.brightness_scale.set_draw_value(True)

        self.brightness_scale.connect(
            "value-changed",
            lambda scale:
                self.queue_brightness_write(
                    int(scale.get_value())
                )
        )

        preview.append(self.brightness_scale)

        color_row = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL,
            spacing=12,
        )
        color_row.set_hexpand(True)

        color_info = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=2,
        )
        color_info.set_hexpand(True)

        color_name = Gtk.Label(label="Static Color")
        color_name.set_xalign(0)
        color_name.add_css_class("panel-heading")

        self.color_desc = Gtk.Label(
            label="Choose the RGB color used by Static mode"
        )
        self.color_desc.set_xalign(0)
        self.color_desc.add_css_class("panel-description")

        color_info.append(color_name)
        color_info.append(self.color_desc)
        color_row.append(color_info)

        self.color_dialog = Gtk.ColorDialog()
        self.color_dialog.set_title("Keyboard RGB Color")
        self.color_dialog.set_with_alpha(False)

        self.color_button = Gtk.ColorDialogButton.new(
            self.color_dialog
        )
        self.color_button.set_size_request(90, 42)

        self.color_button.connect(
            "notify::rgba",
            self.on_color_changed
        )

        color_row.append(self.color_button)
        preview.append(color_row)

        safety = Gtk.Label(
            label=(
                "Color editing is available only in Static mode. "
                "Breathing presets use firmware-controlled brightness."
            )
        )
        safety.set_xalign(0)
        safety.set_wrap(True)
        safety.add_css_class("small-info")
        preview.append(safety)

        box.append(preview)

        # Initialize widgets without emitting a D-Bus color write before
        # the real daemon state is read by refresh().
        was_updating = self.updating_ui
        self.updating_ui = True
        self.update_keyboard_ui(
            self.keyboard_effect,
            self.keyboard_color,
        )
        self.updating_ui = was_updating

        # Windows (super) key lock
        superkey = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL,
            spacing=12,
        )
        superkey.add_css_class("panel")

        sk_labels = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=3,
        )
        sk_labels.set_hexpand(True)

        sk_title = Gtk.Label(label="Windows key lock")
        sk_title.set_xalign(0)
        sk_title.add_css_class("panel-heading")

        sk_desc = Gtk.Label(
            label="Disable the Windows/Super key, e.g. while gaming. Handled by the EC."
        )
        sk_desc.set_xalign(0)
        sk_desc.set_wrap(True)
        sk_desc.add_css_class("panel-description")

        sk_labels.append(sk_title)
        sk_labels.append(sk_desc)

        self.super_key_switch = Gtk.Switch()
        self.super_key_switch.set_valign(Gtk.Align.CENTER)
        self.super_key_switch.connect("state-set", self.on_super_key_lock)

        superkey.append(sk_labels)
        superkey.append(self.super_key_switch)

        self.super_key_panel = superkey
        box.append(superkey)

        self.stack.add_named(page, "keyboard")

    # =========================================================
    # HARDWARE BACKEND
    # =========================================================

    def set_backend_status(self, state):
        """Keep the titlebar backend indicator compact and visually stable."""
        labels = {
            "connected": "Connected",
            "offline": "Offline",
            "error": "Error",
        }

        self.driver_status.set_text(labels.get(state, state.title()))

        if hasattr(self, "driver_pill"):
            for css_class in ("connected", "offline", "error"):
                self.driver_pill.remove_css_class(css_class)
            self.driver_pill.add_css_class(
                state if state in ("connected", "offline", "error") else "offline"
            )

    def connect_backend(self):

        try:
            self.backend = Gio.DBusProxy.new_for_bus_sync(
                Gio.BusType.SYSTEM,
                Gio.DBusProxyFlags.NONE,
                None,
                "com.snowy.MonsterControlCenter",
                "/com/snowy/MonsterControlCenter",
                "com.snowy.MonsterControlCenter",
                None,
            )

            self.backend.call_sync(
                "Ping",
                None,
                Gio.DBusCallFlags.NONE,
                2000,
                None,
            )

            self.set_backend_status("connected")

        except Exception as exc:
            print("Backend connection failed:", exc)
            self.backend = None
            self.set_backend_status("offline")


    def backend_call(self, method, signature=None, values=None):

        if self.backend is None:
            self.connect_backend()

        if self.backend is None:
            return False

        try:
            params = None

            if signature is not None:
                params = GLib.Variant(signature, values)

            self.backend.call_sync(
                method,
                params,
                Gio.DBusCallFlags.NONE,
                3000,
                None,
            )

            self.set_backend_status("connected")
            return True

        except Exception as exc:
            print(f"{method} failed:", exc)
            self.set_backend_status("error")
            return False


    def backend_query(self, method, default=None):

        if self.backend is None:
            self.connect_backend()

        if self.backend is None:
            return default

        try:
            result = self.backend.call_sync(
                method,
                None,
                Gio.DBusCallFlags.NONE,
                2000,
                None,
            )

            unpacked = result.unpack()

            if isinstance(unpacked, tuple) and len(unpacked) == 1:
                return unpacked[0]

            return unpacked

        except Exception as exc:
            print(f"{method} failed:", exc)
            self.set_backend_status("error")
            return default


    # ---------------------------------------------------------
    # Performance
    # ---------------------------------------------------------

    def set_profile(self, profile):

        # Office/Gaming go through power-profiles so tuned and KDE follow.
        if profile in PPD_PROFILE and self.set_ppd_profile(PPD_PROFILE[profile]):
            GLib.timeout_add(400, self.refresh_once)
            return

        if self.backend_call(
            "SetProfile",
            "(s)",
            (profile,),
        ):
            GLib.timeout_add(100, self.refresh_once)

    def set_ppd_profile(self, name):

        try:
            if self.ppd is None:
                self.ppd = Gio.DBusProxy.new_for_bus_sync(
                    Gio.BusType.SYSTEM,
                    Gio.DBusProxyFlags.DO_NOT_LOAD_PROPERTIES,
                    None,
                    "net.hadess.PowerProfiles",
                    "/net/hadess/PowerProfiles",
                    "org.freedesktop.DBus.Properties",
                    None,
                )
            self.ppd.call_sync(
                "Set",
                GLib.Variant(
                    "(ssv)",
                    ("net.hadess.PowerProfiles", "ActiveProfile",
                     GLib.Variant("s", name)),
                ),
                Gio.DBusCallFlags.NONE,
                3000,
                None,
            )
            return True
        except Exception as exc:
            print("power-profiles failed, falling back to the daemon:", exc)
            self.ppd = None
            return False


    # ---------------------------------------------------------
    # Cooling
    # ---------------------------------------------------------

    def set_fan_preset(self, mode, preset):

        if self.updating_ui:
            return

        if self.backend_call(
            "SetFanPreset",
            "(ss)",
            (mode, preset),
        ):
            self.fan_presets[0 if mode == "office" else 1] = preset
            self.update_cooling_ui()
            self.curve_area.queue_draw()


    def update_cooling_ui(self):

        gaming = self.odm_profile not in ("power_save", "offline")
        office_preset, gaming_preset = self.fan_presets

        for key, button in self.office_fan_buttons.items():
            (button.add_css_class if key == office_preset else button.remove_css_class)("selected")
        for key, button in self.gaming_fan_buttons.items():
            (button.add_css_class if key == gaming_preset else button.remove_css_class)("selected")

        self.office_badge.set_visible(not gaming)
        self.gaming_badge.set_visible(gaming)

        # Office presets and curves only apply in Office mode
        for panel in (self.office_panel, self.curve_panel):
            (panel.add_css_class if gaming else panel.remove_css_class)("inactive-panel")

        preset = self.curve_preset()
        if gaming:
            note = "  ·  Office mode only"
        elif office_preset != preset:
            note = "  ·  not selected"
        else:
            note = ""
        self.curve_title.set_text(f"Fan curve · {FAN_PRESET_TITLES[preset].title()}{note}")


    # ---------------------------------------------------------
    # Keyboard
    # ---------------------------------------------------------

    def set_keyboard_effect(self, effect):

        if effect not in KEYBOARD_EFFECTS:
            return

        if self.backend_call(
            "SetKeyboardEffect",
            "(s)",
            (effect,),
        ):
            self.keyboard_effect = effect
            self.update_keyboard_ui(
                self.keyboard_effect,
                self.keyboard_color,
            )
            GLib.timeout_add(120, self.refresh_once)


    def on_super_key_lock(self, switch, locked):

        if self.updating_ui:
            return False

        if not self.backend_call("SetSuperKeyLock", "(b)", (locked,)):
            return True   # keep the switch where it was
        GLib.timeout_add(300, self.refresh_once)
        return False


    def update_keyboard_preview(self, color):

        if not self.rgb_css_provider:
            return

        red, green, blue = color
        css = (
            ".rgb-glow { "
            f"background: rgb({red}, {green}, {blue}); "
            "}"
        )

        try:
            self.rgb_css_provider.load_from_data(css.encode("utf-8"))
        except Exception:
            pass


    def update_keyboard_ui(self, effect, color):

        if effect not in KEYBOARD_EFFECTS:
            effect = "static"

        self.keyboard_effect = effect
        self.keyboard_color = tuple(color)

        meta = KEYBOARD_EFFECTS[effect]
        self.effect_value.set_text(meta["title"].upper())

        for key, (button, state) in self.keyboard_effect_buttons.items():
            if key == effect:
                button.add_css_class("selected")
                state.set_text("●")
            else:
                button.remove_css_class("selected")
                state.set_text("")

        static_mode = effect == "static"
        breathing_mode = effect.startswith("breathing")

        self.color_button.set_sensitive(static_mode)

        # The four OEM breathing presets run inside firmware and ignore the
        # normal global brightness value after the effect takes over.
        # Disable the slider there so the UI does not claim a brightness
        # level the hardware is not actually using.
        self.brightness_scale.set_sensitive(not breathing_mode)

        if static_mode:
            self.color_mode_hint.set_text(
                "Static mode · custom color enabled"
            )
            self.color_desc.set_text(
                "Choose the RGB color used by Static mode"
            )
        elif breathing_mode:
            self.color_mode_hint.set_text(
                f"{meta['title']} · firmware preset · brightness managed by firmware"
            )
            self.color_desc.set_text(
                "Switch to Static mode to edit the custom color"
            )
        else:
            self.color_mode_hint.set_text(
                f"{meta['title']} · firmware/userspace effect active"
            )
            self.color_desc.set_text(
                "Switch to Static mode to edit the custom color"
            )

        red, green, blue = self.keyboard_color
        rgba = Gdk.RGBA()
        rgba.red = max(0.0, min(1.0, red / 255.0))
        rgba.green = max(0.0, min(1.0, green / 255.0))
        rgba.blue = max(0.0, min(1.0, blue / 255.0))
        rgba.alpha = 1.0
        self.color_button.set_rgba(rgba)

        self.update_keyboard_preview(self.keyboard_color)


    def queue_brightness_write(self, value):

        if self.updating_ui:
            return

        if self.brightness_write_timer is not None:
            GLib.source_remove(
                self.brightness_write_timer
            )

        self.brightness_write_timer = GLib.timeout_add(
            140,
            self.flush_brightness_write,
            value,
        )


    def flush_brightness_write(self, value):

        self.brightness_write_timer = None

        self.backend_call(
            "SetKeyboardBrightness",
            "(u)",
            (value,),
        )

        return False


    def on_color_changed(self, button, _pspec):

        if self.updating_ui:
            return

        rgba = button.get_rgba()

        # Gtk RGBA gives 0.0..1.0.
        # D-Bus API uses standard RGB 0..255.
        red = round(rgba.red * 255)
        green = round(rgba.green * 255)
        blue = round(rgba.blue * 255)

        print(
            f"RGB selected: {red}, {green}, {blue}"
        )

        if self.backend_call(
            "SetKeyboardColor",
            "(uuu)",
            (
                red,
                green,
                blue,
            ),
        ):
            self.keyboard_color = (red, green, blue)
            self.update_keyboard_preview(self.keyboard_color)


    def refresh_once(self):

        self.refresh()
        return False


    # =========================================================
    # NAV
    # =========================================================

    def set_page(self, name):

        self.stack.set_visible_child_name(name)

        for key, button in self.nav_buttons.items():
            if key == name:
                button.add_css_class("active")
            else:
                button.remove_css_class("active")

    # =========================================================
    # DATA
    # =========================================================

    def hwmon_int(self, name, divisor=1):

        if not self.hwmon:
            self.hwmon = find_hwmon()

        if not self.hwmon:
            return None

        try:
            return int(
                read_text(
                    os.path.join(self.hwmon, name)
                )
            ) // divisor
        except Exception:
            return None

    def cpu_utilization(self):

        current = read_cpu_counters()
        previous = self._cpu_counters
        self._cpu_counters = current

        if current is None or previous is None:
            return None

        total_delta = current[0] - previous[0]
        idle_delta = current[1] - previous[1]

        if total_delta <= 0:
            return None

        utilization = 100.0 * (1.0 - idle_delta / total_delta)
        return max(0.0, min(100.0, utilization))

    def gpu_utilization_and_clock(self):

        if not self._nvidia_smi:
            return None, None

        try:
            result = subprocess.run(
                [
                    self._nvidia_smi,
                    "--query-gpu=utilization.gpu,clocks.current.graphics",
                    "--format=csv,noheader,nounits",
                ],
                capture_output=True,
                text=True,
                timeout=0.8,
                check=False,
            )

            if result.returncode != 0:
                return None, None

            line = result.stdout.strip().splitlines()[0]
            usage_text, clock_text = [
                value.strip() for value in line.split(",", 1)
            ]

            return float(usage_text), float(clock_text)

        except Exception:
            return None, None

    def refresh(self):

        self.updating_ui = True

        cpu = self.hwmon_int("temp1_input", 1000)
        gpu = self.hwmon_int("temp2_input", 1000)
        fan1 = self.hwmon_int("fan1_input")
        fan2 = self.hwmon_int("fan2_input")

        cpu_usage = self.cpu_utilization()
        cpu_mhz = read_cpu_average_mhz()
        gpu_usage, gpu_mhz = self.gpu_utilization_and_clock()

        self.cpu_card.set_value(cpu)
        self.cpu_card.set_details(cpu_usage, cpu_mhz)
        self.gpu_card.set_value(gpu)
        self.gpu_card.set_details(gpu_usage, gpu_mhz)
        self.fan1_card.set_value(fan1)
        self.fan2_card.set_value(fan2)

        self.live_cpu_temp = cpu

        profile = read_text(
            f"{CONTROL}/odm_profile",
            "offline",
        )

        fan_mode = read_text(
            f"{CONTROL}/fan_mode",
            "offline",
        )

        self.odm_profile = profile
        mode_names = {"power_save": "OFFICE", "gaming": "GAMING"}
        self.profile_value.set_text(
            mode_names.get(profile, profile.replace("_", " ").upper())
        )

        self.fan_value.set_text(
            fan_mode.upper()
        )

        # Profile selection visuals
        turbo = read_text("/sys/devices/system/cpu/intel_pstate/no_turbo", "") == "0"
        tuned = read_text("/etc/tuned/active_profile", "—")

        for key, (button, status, details) in self.profile_buttons.items():

            if key == profile:
                button.add_css_class("selected")
                status.set_text("● ACTIVE")
                details.set_text(
                    f"Turbo {'on' if turbo else 'off'}  ·  tuned: {tuned}"
                    + (f"  ·  CPU {cpu} °C" if cpu is not None else "")
                )
            else:
                button.remove_css_class("selected")
                status.set_text("")
                details.set_text("")

        for key, button in self.advanced_profile_buttons.items():
            (button.add_css_class if key == profile else button.remove_css_class)("selected")

        # Cooling: who drives the fans right now
        presets = self.backend_query("GetFanPresets", None)
        if presets:
            self.fan_presets = list(presets)

        if fan_mode == "manual":
            try:
                level = int(read_text(f"{CONTROL}/fan1_level", "0"))
                owner = f"CURVE · {round(level / 2)}%"
            except ValueError:
                owner = "CURVE"
            self.fan_owner_desc.set_text("fan-curve service is following its curve")
        elif fan_mode == "max":
            owner = "MAX FAN"
            self.fan_owner_desc.set_text("Both fans at full speed")
        elif fan_mode == "auto":
            owner = "EC AUTOMATIC"
            self.fan_owner_desc.set_text("The embedded controller's own fan table")
        else:
            owner = fan_mode.upper()
            self.fan_owner_desc.set_text("")
        self.fan_owner_value.set_text(owner)

        if not self.fan_curves:
            self.load_fan_curves()
        self.update_cooling_ui()
        if self.drag_index is None:
            self.curve_area.queue_draw()

        # Keyboard lighting state: prefer the daemon API so userspace
        # effects such as manual_cycle stay visible in the GUI.  Fall back
        # to sysfs if the daemon is unavailable.
        effect = self.backend_query("GetKeyboardEffect", None)
        brightness = self.backend_query("GetKeyboardBrightness", None)
        color = self.backend_query("GetKeyboardColor", None)

        if effect is None:
            effect = read_text(f"{CONTROL}/kbd_effect", "static")

        if brightness is None:
            try:
                brightness = int(
                    read_text(f"{LED}/brightness", "200")
                )
            except Exception:
                brightness = 200

        if color is None:
            try:
                raw = [
                    int(x)
                    for x in read_text(
                        f"{LED}/multi_intensity",
                        "0 200 200",
                    ).split()[:3]
                ]
                color = tuple(
                    round(max(0, min(200, value)) * 255 / 200)
                    for value in raw
                )
            except Exception:
                color = self.keyboard_color

        try:
            brightness = int(brightness)
            self.brightness_scale.set_value(brightness)
        except Exception:
            pass

        try:
            color = tuple(int(value) for value in color[:3])
            self.update_keyboard_ui(effect, color)
        except Exception:
            pass

        super_key = self.backend_query("GetSuperKeyLock", -1)
        self.super_key_panel.set_visible(super_key in (0, 1))
        if super_key in (0, 1):
            self.super_key_switch.set_active(bool(super_key))

        if self.backend is not None:
            self.set_backend_status("connected")
        else:
            self.set_backend_status("offline")

        self.updating_ui = False

        return True


class MonsterApp(Gtk.Application):

    def __init__(self):
        super().__init__(
            application_id="com.snowy.MonsterControlCenter",
            flags=Gio.ApplicationFlags.DEFAULT_FLAGS,
        )

    def do_startup(self):

        Gtk.Application.do_startup(self)

        css = Gtk.CssProvider()

        css.load_from_path(
            os.path.join(
                os.path.dirname(__file__),
                "style.css",
            )
        )

        Gtk.StyleContext.add_provider_for_display(
            Gdk.Display.get_default(),
            css,
            Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION + 100,
        )

    def do_activate(self):

        window = self.props.active_window

        if not window:
            window = MonsterWindow(self)

        window.present()


app = MonsterApp()
app.run()
