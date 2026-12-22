# Third-party notices

This project is licensed under AGPL-3.0 (see `LICENSE`). The files under
`resources/mtp/` are prebuilt, unmodified binaries from TeamWin Recovery
Project (TWRP), used here to serve MTP over the kernel `mtp.gs0` function:

- TWRP 3.7.0_9-0 for `dipper` (Xiaomi Mi 8).
- Source: <https://github.com/TeamWin/android_bootable_recovery>.
- The MTP server comes from TWRP's `bootable/recovery/mtp/ffs` code
  (`libtwrpmtp-ffs.so`); TWRP is distributed under GPL-3.0, and its MTP
  components are Apache-2.0 (derived from AOSP).
- The bundle also contains Android Open Source Project libraries
  (bionic `libc`, `libm`, `libdl`, `libc++`, `libbase`, `libcutils`,
  `libutils`, `liblog`, `libselinux`, `libziparchive`, `libcrypto`,
  `libpcre2`, `libz`, etc.) taken from the same TWRP ramdisk. Their
  copyright and license notices remain with their respective authors;
  most are Apache-2.0, BSD-3-Clause, OpenSSL, or zlib licenses.
- `resources/mtp/linker64` is TWRP's dynamic linker. It is used because the
  TWRP userland was built against a different Android bionic version than
  this recovery.
- `resources/mtp/twrp_mtp_server` is a small launcher written for this
  project from `resources/mtp/src/twrp_mtp_integrated.cpp`. The launcher
  itself is original code; it calls TWRP's exported `twrpMtp` API and uses
  TWRP's `/dev/mtp_usb` path.

License texts are in `licenses/`:

- `licenses/Apache-2.0.txt`
- `licenses/GPL-3.0.txt`
- `licenses/BSD-3-Clause.txt`

For the complete corresponding source of the TWRP binaries, see the TWRP
repository and the TWRP 3.7.0_9-0 build for `dipper`. This project does not
modify those binaries.
