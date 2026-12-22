# Skyward for MI 8 v1.3.0 (upstream 0.6.1) release notes

## MTP rewritten around the kernel MTP function

v1.2.0-pre and earlier used Skyward's own FunctionFS MTP service (`ffs.mtp`).
On dipper's 4.9 kernel, switching the gadget to `mtp,adb`, and even a
single `mtp,adb` bind, could leave the UDC stuck in `not attached`; only a
physical cable re-plug recovered it.

v1.3.0 keeps the kernel `mtp.gs0` function and `ffs.adb`, and runs TWRP's
MTP server (`libtwrpmtp-ffs.so`) over `/dev/mtp_usb`. Skyward's old
FunctionFS MTP service is no longer used.

- USB ids match OrangeFox: `2717:ff68` for MTP+ADB / MTP-only, `2717:ff60`
  for ADB-only.
- Init has a kernel-MTP-only action for `sys.usb.config=mtp`, so the
  file-transfer switch works in all four combinations:
  ADB+MTP, ADB-only, MTP-only, both off.
- The MTP server starts from an init service before USB enumerates. It
  adds `/sdcard` only after Skyward marks the data partition opened, and
  withdraws it when Skyward withholds storage (before wipe/install) or
  when data is not open. This uses TWRP's storage pipe for add/remove.
- A TWRP server crash makes the launcher exit; init restarts the whole
  service. A 5-second health grace avoids reacting to normal restarts.
- The bundle contains TWRP 3.7.0_9-0's launcher dependencies and its
  own `linker64`/bionic userland, because the TWRP binaries were built
  against a newer bionic than this Android 10 recovery. See
  `resources/mtp/README.md`, `THIRD_PARTY_NOTICES.md` and `licenses/`.

## Validation done on dipper

- 20/20 warm reboots with file transfer on and data open.
- File transfer switch: ADB+MTP, ADB-only, MTP-only, both off.
- MTP: 64MB and 6.36GB upload/download with SHA-256 match; >4GB tested.
- Data partition locked: MTP device visible, no storage; after manual
  decrypt the storage appears without re-plugging.
- Data wipe: monitor saw offer marker and Windows storage withdrawn
  before wipe, then restored after wipe.
- Service crash: child/parent kill both auto-recovered through init.
- Sideload and fastboot modes entered correctly; leaving sideload
  restored `mtp,adb` and storage.
- Long idle: MTP+ADB and storage remained after ~4h50m.

## Known limitations

- The bundle carries an Android 9-era TWRP userland; this is a
  compatibility shim, not a native Android 10 MTP implementation.
- On Mi8, `fastboot reboot recovery` from fastbootd boots the system
  instead of Skyward; use `adb reboot recovery` from the system or the
  key/recovery UI path.
- MTP storage is unavailable while data is locked, by design.
- The MTP server always runs from boot; the file-transfer switch controls
  USB exposure.
- The license and source-offer requirements in `THIRD_PARTY_NOTICES.md`
  must be kept with any distributed image/source.

## Candidate artifact

`skyward-dipper-v1.3.0-110d47a3.img` (64MB, based on upstream 0.6.1), SHA-256
`110d47a352285a97ea583ac698237b300ae292ddb0a6a764c439e37756b9531d`.
