// Monster Abra panel widget: temperatures, fans and Office/Gaming mode.
// Reads the monster_abra driver's hwmon (cached in the driver, so polling is
// cheap) and switches modes through power-profiles (tuned-ppd), which needs
// no root and keeps KDE's own power profile selector in sync.

import QtQuick
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.kde.plasma.plasmoid
import org.kde.plasma.components as PlasmaComponents
import org.kde.plasma.plasma5support as Plasma5Support

PlasmoidItem {
    id: root

    property real cpuTemp: NaN
    property real gpuTemp: NaN
    property int fan1: -1
    property int fan2: -1
    property string profile: ""           // driver odm_profile: power_save / gaming / ...
    readonly property bool gaming: profile !== "" && profile !== "power_save"
    readonly property bool driverMissing: isNaN(cpuTemp)
    // Fan presets (fan-curve service); empty = service not installed
    property string officeFan: ""
    property string gamingFan: ""
    readonly property string fanStateDir: "/var/lib/monster-fancurve"

    readonly property string readCmd:
        "for h in /sys/class/hwmon/hwmon*; do " +
        "[ \"$(cat $h/name)\" = monster_abra ] && " +
        "cat $h/temp1_input $h/temp2_input $h/fan1_input $h/fan2_input; done; " +
        // Not /sys/firmware/acpi/platform_profile: tuned-ppd ignores fan-button
        // changes that arrive while anyone has that file open.
        "echo profile=$(cat /sys/bus/wmi/devices/ABBC0F6F-*/control/odm_profile 2>/dev/null); " +
        "echo office=$(cat /var/lib/monster-fancurve/office 2>/dev/null); " +
        "echo gaming=$(cat /var/lib/monster-fancurve/gaming 2>/dev/null)"

    function setProfileCmd(ppdProfile) {
        return "gdbus call --system --dest net.hadess.PowerProfiles " +
               "--object-path /net/hadess/PowerProfiles " +
               "--method org.freedesktop.DBus.Properties.Set " +
               "net.hadess.PowerProfiles ActiveProfile \"<'" + ppdProfile + "'>\""
    }

    function tempText(t) { return isNaN(t) ? "—" : Math.round(t) + "°" }
    function fanText(rpm) { return rpm < 0 ? "—" : rpm + " RPM" }
    function tempColor(t) {
        if (t >= 90) return Kirigami.Theme.negativeTextColor
        if (t >= 80) return Kirigami.Theme.neutralTextColor
        return Kirigami.Theme.textColor
    }
    function modeIcon() { return gaming ? "input-gaming" : "battery-profile-powersave" }
    function modeName() { return gaming ? "Oyun modu" : "Ofis modu" }

    function parse(stdout) {
        const lines = stdout.trim().split("\n")
        const values = []
        for (const line of lines) {
            if (line.startsWith("profile="))
                profile = line.substring(8)
            else if (line.startsWith("office="))
                officeFan = line.substring(7)
            else if (line.startsWith("gaming="))
                gamingFan = line.substring(7)
            else
                values.push(parseInt(line))
        }
        if (values.length >= 4) {
            cpuTemp = values[0] / 1000
            gpuTemp = values[1] / 1000
            fan1 = values[2]
            fan2 = values[3]
        } else {
            cpuTemp = NaN; gpuTemp = NaN; fan1 = -1; fan2 = -1
        }
    }

    Plasma5Support.DataSource {
        id: executable
        engine: "executable"
        connectedSources: []
        onNewData: (sourceName, data) => {
            if (sourceName === root.readCmd)
                root.parse(data["stdout"] || "")
            disconnectSource(sourceName)
        }
        function run(cmd) {
            if (connectedSources.indexOf(cmd) === -1)
                connectSource(cmd)
        }
    }

    Timer {
        id: poll
        // Visible popup: refresh faster. The driver caches values for 1 s.
        interval: root.expanded ? 1000 : 3000
        running: true
        repeat: true
        triggeredOnStart: true
        onTriggered: executable.run(root.readCmd)
    }

    function switchMode(toGaming) {
        executable.run(setProfileCmd(toGaming ? "performance" : "power-saver"))
        refreshSoon.restart()
    }

    function setFanPreset(file, value) {
        executable.run("echo " + value + " > " + fanStateDir + "/" + file)
        refreshSoon.restart()
    }

    Timer {
        id: refreshSoon
        interval: 400
        onTriggered: executable.run(root.readCmd)
    }

    toolTipMainText: driverMissing ? "Monster Abra" : modeName()
    toolTipSubText: driverMissing
        ? "monster_abra sürücüsü bulunamadı"
        : "CPU " + tempText(cpuTemp) + "  ·  GPU " + tempText(gpuTemp) +
          "\nFan " + fanText(fan1) + "  ·  " + fanText(fan2)

    compactRepresentation: MouseArea {
        Layout.minimumWidth: row.implicitWidth
        Layout.preferredWidth: row.implicitWidth
        hoverEnabled: true
        acceptedButtons: Qt.LeftButton | Qt.MiddleButton
        onClicked: (mouse) => {
            // Middle click toggles the mode without opening the popup
            if (mouse.button === Qt.MiddleButton)
                root.switchMode(!root.gaming)
            else
                root.expanded = !root.expanded
        }

        RowLayout {
            id: row
            anchors.centerIn: parent
            spacing: Kirigami.Units.smallSpacing

            Kirigami.Icon {
                source: root.modeIcon()
                Layout.preferredWidth: Kirigami.Units.iconSizes.smallMedium
                Layout.preferredHeight: Kirigami.Units.iconSizes.smallMedium
            }
            PlasmaComponents.Label {
                text: root.tempText(root.cpuTemp)
                color: root.tempColor(root.cpuTemp)
                font.bold: root.cpuTemp >= 90
            }
        }
    }

    fullRepresentation: ColumnLayout {
        Layout.preferredWidth: Kirigami.Units.gridUnit * 16
        Layout.minimumWidth: Kirigami.Units.gridUnit * 14
        spacing: Kirigami.Units.largeSpacing

        RowLayout {
            spacing: Kirigami.Units.smallSpacing
            Kirigami.Icon {
                source: root.modeIcon()
                Layout.preferredWidth: Kirigami.Units.iconSizes.medium
                Layout.preferredHeight: Kirigami.Units.iconSizes.medium
            }
            Kirigami.Heading {
                level: 3
                text: root.driverMissing ? "Monster Abra" : root.modeName()
            }
        }

        PlasmaComponents.Label {
            visible: root.driverMissing
            text: "monster_abra sürücüsü yüklü değil."
            wrapMode: Text.WordWrap
            Layout.fillWidth: true
        }

        GridLayout {
            visible: !root.driverMissing
            columns: 2
            columnSpacing: Kirigami.Units.largeSpacing * 2
            rowSpacing: Kirigami.Units.smallSpacing

            PlasmaComponents.Label { text: "CPU"; opacity: 0.7 }
            PlasmaComponents.Label {
                text: root.tempText(root.cpuTemp)
                color: root.tempColor(root.cpuTemp)
                font.bold: true
            }
            PlasmaComponents.Label { text: "GPU"; opacity: 0.7 }
            PlasmaComponents.Label {
                text: root.tempText(root.gpuTemp)
                color: root.tempColor(root.gpuTemp)
                font.bold: true
            }
            PlasmaComponents.Label { text: "Ana fan"; opacity: 0.7 }
            PlasmaComponents.Label { text: root.fanText(root.fan1) }
            PlasmaComponents.Label { text: "İkinci fan"; opacity: 0.7 }
            PlasmaComponents.Label { text: root.fanText(root.fan2) }
        }

        RowLayout {
            visible: !root.driverMissing
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing

            PlasmaComponents.Button {
                Layout.fillWidth: true
                icon.name: "battery-profile-powersave"
                text: "Ofis"
                checkable: true
                checked: !root.gaming
                onClicked: root.switchMode(false)
            }
            PlasmaComponents.Button {
                Layout.fillWidth: true
                icon.name: "input-gaming"
                text: "Oyun"
                checkable: true
                checked: root.gaming
                onClicked: root.switchMode(true)
            }
        }

        // Fan presets, like the Windows Control Center
        ColumnLayout {
            visible: !root.driverMissing && (root.gaming ? root.gamingFan : root.officeFan) !== ""
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing

            PlasmaComponents.Label {
                text: "Fan"
                opacity: 0.7
            }

            RowLayout {
                Layout.fillWidth: true
                spacing: Kirigami.Units.smallSpacing

                Repeater {
                    model: root.gaming
                        ? [["otomatik", "Otomatik"], ["max", "Max"]]
                        : [["otomatik", "Otomatik"], ["sessiz", "Sessiz"],
                           ["dengeli", "Dengeli"], ["yuksek", "Yüksek"]]

                    PlasmaComponents.Button {
                        required property var modelData
                        Layout.fillWidth: true
                        text: modelData[1]
                        checkable: true
                        checked: (root.gaming ? root.gamingFan : root.officeFan) === modelData[0]
                        onClicked: root.setFanPreset(root.gaming ? "gaming" : "office", modelData[0])
                    }
                }
            }
        }

        // Keep everything packed at the top when the popup/window is taller
        Item { Layout.fillHeight: true }
    }
}
