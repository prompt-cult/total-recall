# Windows installer

`total-recall.ico` is the four-size Windows icon derived from the licensed
project artwork. `total-recall.nsi` is the NSIS script for a per-user install;
it applies the icon to both the installer and uninstaller and installs the
release executable under `%LOCALAPPDATA%\total-recall`.

Build from the repository root after `cargo build --release`:

```powershell
makensis windows/installer/total-recall.nsi
```

The NSIS compiler is intentionally an external Windows packaging dependency.
CI should fail clearly when it is unavailable rather than silently publishing
an uniconed installer.
