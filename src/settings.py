import os
import sys
import subprocess
from pathlib import Path
from tempfile import NamedTemporaryFile

from PySide6.QtGui import QIcon, QImage, QPixmap
from PySide6.QtWidgets import (
    QApplication, QCheckBox, QDialog, QDialogButtonBox, QFileDialog,
    QFormLayout, QHBoxLayout, QLabel, QLineEdit, QPushButton, QSpinBox,
)

app = QApplication(sys.argv[:1])
app.setDesktopFileName("dog-companion")
icon_name, icon_size, icon_rgba = sys.argv[4:7]
size = int(icon_size)
image = QImage(bytes.fromhex(icon_rgba), size, size, QImage.Format.Format_RGBA8888)
icon = QIcon.fromTheme(icon_name, QIcon(QPixmap.fromImage(image)))
app.setWindowIcon(icon)
dialog = QDialog()
dialog.setWindowIcon(icon)
dialog.setWindowTitle("Dog Companion Settings")
dialog.resize(480, 0)
form = QFormLayout(dialog)
(cpu_enabled, cpu_high, cpu_low, ram_enabled, ram_high, ram_low,
 music_enabled, gravity_enabled) = map(
    int, sys.argv[1].split()
)


def checkbox(label, value):
    widget = QCheckBox()
    widget.setChecked(bool(value))
    form.addRow(label, widget)
    return widget


def threshold(label, value):
    widget = QSpinBox()
    widget.setRange(0, 100)
    widget.setSuffix("%")
    widget.setValue(value)
    form.addRow(label, widget)
    return widget


cpu = checkbox("CPU alerts", cpu_enabled)
cpu_on = threshold("CPU alert threshold", cpu_high)
cpu_off = threshold("CPU rearm threshold", cpu_low)
ram = checkbox("RAM alerts", ram_enabled)
ram_on = threshold("RAM alert threshold", ram_high)
ram_off = threshold("RAM rearm threshold", ram_low)
music = checkbox("Music bubble", music_enabled)
gravity = checkbox("Gravity", gravity_enabled)

config_home = Path(os.environ.get("XDG_CONFIG_HOME", ""))
if not config_home.is_absolute():
    config_home = Path.home() / ".config"
autostart = config_home / "autostart" / "dog-companion.desktop"
starts_at_login = autostart.is_file()
login = checkbox("Start at login", starts_at_login)


def set_autostart(enabled):
    if not enabled:
        autostart.unlink(missing_ok=True)
        return
    executable = sys.argv[3]
    if any(ord(char) < 32 for char in executable):
        raise ValueError("The executable path contains a control character.")
    # Escape the quoted Exec argument, then escape the desktop entry value.
    quoted = "".join(
        "\\" + char if char in '\\"$`' else "%%" if char == "%" else char
        for char in executable
    )
    command = ('"' + quoted + '"').replace("\\", "\\\\")
    autostart.parent.mkdir(parents=True, exist_ok=True)
    with NamedTemporaryFile(
        mode="w", encoding="utf-8", dir=autostart.parent, delete=False
    ) as entry:
        temporary = Path(entry.name)
        try:
            entry.write(
                "[Desktop Entry]\nType=Application\nName=Dog Companion\n"
                f"Exec={command}\nIcon={icon_name}\n"
            )
            entry.close()
            temporary.replace(autostart)
        finally:
            temporary.unlink(missing_ok=True)

original_path = sys.argv[2]
display_path = os.fsencode(original_path).decode("utf-8", errors="replace")
path = QLineEdit(display_path)
path.setPlaceholderText("Bundled sprite pack")
browse = QPushButton("Browse…")
row = QHBoxLayout()
row.addWidget(path)
row.addWidget(browse)
form.addRow("Sprite pack directory", row)


def choose_directory():
    directory = QFileDialog.getExistingDirectory(dialog, "Choose Sprite Pack", path.text())
    if directory:
        path.setText(directory)


browse.clicked.connect(choose_directory)
error = QLabel()
error.setWordWrap(True)
form.addRow(error)
buttons = QDialogButtonBox(
    QDialogButtonBox.StandardButton.Save | QDialogButtonBox.StandardButton.Cancel
)
form.addRow(buttons)
buttons.rejected.connect(dialog.reject)


def save():
    if cpu_off.value() > cpu_on.value() or ram_off.value() > ram_on.value():
        error.setText("Rearm thresholds must be at or below their alert thresholds.")
        return
    edited = path.text() != display_path
    selected = path.text() if edited else original_path
    if edited and selected:
        selected = os.path.abspath(selected)
        validation = subprocess.run(
            [sys.argv[3], "--validate-sprites", selected], stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        if validation.returncode:
            error.setText("Invalid sprite pack. Expected numbered PNGs in idle, dance, and pet.")
            return
    if login.isChecked() != starts_at_login:
        try:
            set_autostart(login.isChecked())
        except (OSError, ValueError) as failure:
            error.setText(f"Could not update start at login. {failure}")
            return
    values = (
        int(cpu.isChecked()), cpu_on.value(), cpu_off.value(),
        int(ram.isChecked()), ram_on.value(), ram_off.value(), int(music.isChecked()),
        int(gravity.isChecked()),
    )
    sys.stdout.buffer.write((" ".join(map(str, values)) + "\n").encode() + os.fsencode(selected))
    dialog.accept()


buttons.accepted.connect(save)
dialog.exec()
