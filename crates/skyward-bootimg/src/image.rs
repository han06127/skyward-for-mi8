use abootimg_oxide::{binrw::io::Cursor, Header, HeaderV3, OsVersionPatch};
use anyhow::{anyhow, bail, Context, Result};
use std::fs;
use std::path::Path;

const PAGE: usize = 4096;

/// How the image's parts are laid out. A version 3 or 4 header describes its
/// own sections and can be written back from its fields; a version 0 to 2
/// header is kept as the bytes the image held, so that its addresses, command
/// line and hash digest survive a rebuild unchanged.
enum Layout {
    V3,
    V0 { header: Vec<u8>, page: usize },
}

/// A boot image split into its header and its sections.
pub struct BootImage {
    /// The sizes and command line of the image; for a version 0 to 2 image
    /// this carries the sizes and the OS version of the kept header.
    pub header: HeaderV3,
    pub kernel: Vec<u8>,
    pub ramdisk: Vec<u8>,
    /// The header version the image itself declares.
    pub version: u32,
    layout: Layout,
    second: Vec<u8>,
    recovery_dtbo: Vec<u8>,
    dtb: Vec<u8>,
}

fn section(bytes: &[u8], at: usize, len: u32, what: &str) -> Result<Vec<u8>> {
    let end = at + len as usize;
    bytes.get(at..end).map(<[u8]>::to_vec).ok_or_else(|| anyhow!("{what} runs past the end of the image"))
}

fn round_up(size: usize, page: usize) -> usize {
    size.div_ceil(page) * page
}

fn pad(out: &mut Vec<u8>, page: usize) {
    let rest = out.len() % page;
    if rest != 0 {
        out.resize(out.len() + page - rest, 0);
    }
}

impl BootImage {
    /// A version 3 or 4 image from its parts (for tests that build one).
    pub fn new(header: HeaderV3, kernel: Vec<u8>, ramdisk: Vec<u8>) -> Self {
        Self {
            version: header.header_version(),
            header,
            kernel,
            ramdisk,
            layout: Layout::V3,
            second: Vec::new(),
            recovery_dtbo: Vec::new(),
            dtb: Vec::new(),
        }
    }

    pub fn read(path: &Path) -> Result<Self> {
        let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
        BootImage::parse(&bytes).with_context(|| format!("read {}", path.display()))
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < 64 || &bytes[0..8] != b"ANDROID!" {
            bail!("Not an Android boot image");
        }

        match Header::parse(&mut Cursor::new(bytes)) {
            // Header version 3 or 4: its sections follow from its own fields.
            Ok(Header::V3(h)) => {
                let kernel = section(bytes, HeaderV3::kernel_position(), h.kernel_size, "kernel")?;
                let ramdisk = section(bytes, h.ramdisk_position(), h.ramdisk_size, "ramdisk")?;
                Ok(Self {
                    version: h.header_version(),
                    header: h,
                    kernel,
                    ramdisk,
                    layout: Layout::V3,
                    second: Vec::new(),
                    recovery_dtbo: Vec::new(),
                    dtb: Vec::new(),
                })
            }
            // Header version 0 to 2, or a header this parser refuses: read the
            // sizes the layout defines and keep everything else as bytes.
            Ok(Header::V0(_)) | Err(_) => BootImage::parse_v0(bytes),
        }
    }

    /// The image with header versions 0 to 2, as the phone's own recovery
    /// carries it. 【终极防弹】 Only the sizes and the OS version are read out of
    /// the header; the header block itself is kept and patched, so whatever
    /// addresses, command line and digest it holds go into the rebuilt image
    /// exactly as they came out of the stock one.
    fn parse_v0(bytes: &[u8]) -> Result<Self> {
        let u32_at = |at: usize| -> Result<u32> {
            let field = bytes.get(at..at + 4).ok_or_else(|| anyhow!("the header ends before its {at}th byte"))?;
            Ok(u32::from_le_bytes(field.try_into().expect("four bytes")))
        };

        let kernel_size = u32_at(8)? as usize;
        let ramdisk_size = u32_at(16)? as usize;
        let second_size = u32_at(24)? as usize;
        let page = match u32_at(36)? as usize {
            0 => 2048,
            page => page,
        };
        let version = u32_at(40).unwrap_or(0);
        if version > 2 {
            bail!("header version {version} could not be read");
        }
        let os_version = u32_at(44).unwrap_or(0);
        // Version 1 added the recovery DTBO, version 2 the device tree.
        let (dtbo_size, dtb_size) = match version {
            1 => (u32_at(1632)? as usize, 0),
            2 => (u32_at(1632)? as usize, u32_at(1648)? as usize),
            _ => (0, 0),
        };

        let header = bytes.get(..page).ok_or_else(|| anyhow!("the image is shorter than one page"))?.to_vec();
        let kernel_at = page;
        let ramdisk_at = kernel_at + round_up(kernel_size, page);
        let second_at = ramdisk_at + round_up(ramdisk_size, page);
        let dtbo_at = second_at + round_up(second_size, page);
        let dtb_at = dtbo_at + round_up(dtbo_size, page);
        if bytes.len() < dtb_at + dtb_size {
            bail!("the image ends before its last section");
        }

        Ok(Self {
            header: HeaderV3 {
                kernel_size: kernel_size as u32,
                ramdisk_size: ramdisk_size as u32,
                osversionpatch: OsVersionPatch(os_version),
                cmdline: Box::new([0u8; 512 + 1024]),
                v4_signature_size: None,
            },
            kernel: bytes[kernel_at..kernel_at + kernel_size].to_vec(),
            ramdisk: bytes[ramdisk_at..ramdisk_at + ramdisk_size].to_vec(),
            version,
            layout: Layout::V0 { header, page },
            second: bytes[second_at..second_at + second_size].to_vec(),
            recovery_dtbo: bytes[dtbo_at..dtbo_at + dtbo_size].to_vec(),
            dtb: bytes[dtb_at..dtb_at + dtb_size].to_vec(),
        })
    }

    /// The image with sizes taken from its parts. A version 4 header keeps its
    /// version but carries no boot signature; unlocked bootloaders do not ask
    /// for one. A version 0 to 2 header keeps every field it had but the two
    /// sizes, which are the only ones a rebuild changes.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let mut out = match &self.layout {
            Layout::V3 => {
                let mut header = self.header.clone();
                header.kernel_size = u32::try_from(self.kernel.len()).context("kernel size")?;
                header.ramdisk_size = u32::try_from(self.ramdisk.len()).context("ramdisk size")?;
                header.v4_signature_size = header.v4_signature_size.map(|_| 0);
                let mut out = Vec::new();
                Header::V3(header).write(&mut out).context("write header")?;
                pad(&mut out, PAGE);
                out
            }
            Layout::V0 { header, page } => {
                let mut out = header.clone();
                out[8..12].copy_from_slice(&u32::try_from(self.kernel.len()).context("kernel size")?.to_le_bytes());
                out[16..20].copy_from_slice(&u32::try_from(self.ramdisk.len()).context("ramdisk size")?.to_le_bytes());
                pad(&mut out, *page);
                out
            }
        };

        let page = match &self.layout {
            Layout::V3 => PAGE,
            Layout::V0 { page, .. } => *page,
        };
        for part in [&self.kernel, &self.ramdisk, &self.second, &self.recovery_dtbo, &self.dtb] {
            out.extend_from_slice(part);
            pad(&mut out, page);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A version 2 image: header, a kernel and ramdisk of sizes no page
    /// divides, and a device tree, with every header field the phone sets.
    fn v2_image(kernel: &[u8], ramdisk: &[u8], dtb: &[u8]) -> Vec<u8> {
        const PAGE: usize = 4096;
        let mut header = vec![0u8; 1660];
        header[0..8].copy_from_slice(b"ANDROID!");
        header[8..12].copy_from_slice(&(kernel.len() as u32).to_le_bytes());
        header[12..16].copy_from_slice(&0x8000_8000u32.to_le_bytes());
        header[16..20].copy_from_slice(&(ramdisk.len() as u32).to_le_bytes());
        header[20..24].copy_from_slice(&0x8100_0000u32.to_le_bytes());
        header[32..36].copy_from_slice(&0x8000_0100u32.to_le_bytes());
        header[36..40].copy_from_slice(&(PAGE as u32).to_le_bytes());
        header[40..44].copy_from_slice(&2u32.to_le_bytes());
        header[44..48].copy_from_slice(&(9u32 << 11 | 1u32 << 7 | 5u32 << 4 | 3u32).to_le_bytes());
        let cmdline = b"console=ttyMSM0,115200,n8 androidboot.hardware=qcom\0";
        header[64..64 + cmdline.len()].copy_from_slice(cmdline);
        header[1644..1648].copy_from_slice(&1660u32.to_le_bytes());
        header[1648..1652].copy_from_slice(&(dtb.len() as u32).to_le_bytes());
        header[1652..1660].copy_from_slice(&0x01f0_0000u64.to_le_bytes());

        let mut out = header;
        pad(&mut out, PAGE);
        for part in [kernel, ramdisk, dtb] {
            out.extend_from_slice(part);
            pad(&mut out, PAGE);
        }
        out
    }

    #[test]
    fn a_version_2_image_survives_a_rebuild_byte_for_byte() {
        let kernel = [0xAA; 5000];
        let ramdisk = [0xBB; 7000];
        let dtb = [0xCC; 300];
        let bytes = v2_image(&kernel, &ramdisk, &dtb);

        let img = BootImage::parse(&bytes).expect("a version 2 image is read");
        assert_eq!(img.version, 2);
        assert_eq!(img.kernel, kernel);
        assert_eq!(img.ramdisk, ramdisk);
        assert_eq!(img.dtb, dtb);
        assert_eq!(img.to_bytes().expect("an image is written"), bytes);
    }

    #[test]
    fn a_rebuilt_image_keeps_the_header_the_stock_one_had() {
        let bytes = v2_image(&[0xAA; 5000], &[0xBB; 7000], &[0xCC; 300]);
        let mut img = BootImage::parse(&bytes).expect("a version 2 image is read");
        img.ramdisk = vec![0xDD; 12_345];

        let rebuilt = img.to_bytes().expect("an image is written");
        assert_eq!(&rebuilt[..8], b"ANDROID!");
        assert_eq!(u32::from_le_bytes(rebuilt[8..12].try_into().unwrap()), 5000);
        assert_eq!(u32::from_le_bytes(rebuilt[16..20].try_into().unwrap()), 12_345);
        assert!(rebuilt[64..].starts_with(b"console=ttyMSM0,115200,n8"), "the command line is kept");
        assert_eq!(u32::from_le_bytes(rebuilt[36..40].try_into().unwrap()), 4096);
        assert_eq!(u32::from_le_bytes(rebuilt[1648..1652].try_into().unwrap()), 300, "the device tree size is kept");
        assert_eq!(BootImage::parse(&rebuilt).unwrap().ramdisk, img.ramdisk);
    }

    /// A version 0 image: header, kernel, ramdisk and the second stage, the
    /// layout a 2018 phone's stock recovery uses — no DTBO, no device tree.
    fn v0_image(kernel: &[u8], ramdisk: &[u8], second: &[u8], page: usize) -> Vec<u8> {
        let mut header = vec![0u8; 1632];
        header[0..8].copy_from_slice(b"ANDROID!");
        header[8..12].copy_from_slice(&(kernel.len() as u32).to_le_bytes());
        header[12..16].copy_from_slice(&0x8000_8000u32.to_le_bytes());
        header[16..20].copy_from_slice(&(ramdisk.len() as u32).to_le_bytes());
        header[20..24].copy_from_slice(&0x8200_0000u32.to_le_bytes());
        header[24..28].copy_from_slice(&(second.len() as u32).to_le_bytes());
        header[32..36].copy_from_slice(&0x8000_0100u32.to_le_bytes());
        header[36..40].copy_from_slice(&(page as u32).to_le_bytes());
        header[40..44].copy_from_slice(&0u32.to_le_bytes());
        header[44..48].copy_from_slice(&(9u32 << 11 | 1u32 << 7).to_le_bytes());
        let cmdline = b"console=ttyMSM0,115200,n8 androidboot.hardware=qcom androidboot.selinux=permissive\0";
        header[64..64 + cmdline.len()].copy_from_slice(cmdline);

        let mut out = header;
        pad(&mut out, page);
        for part in [kernel, ramdisk, second] {
            out.extend_from_slice(part);
            pad(&mut out, page);
        }
        out
    }

    #[test]
    fn a_version_0_image_survives_a_rebuild_byte_for_byte() {
        for page in [2048, 4096] {
            let kernel = [0xAA; 5000];
            let ramdisk = [0xBB; 7000];
            let second = [0xCC; 1000];
            let bytes = v0_image(&kernel, &ramdisk, &second, page);

            let img = BootImage::parse(&bytes).expect("a version 0 image is read");
            assert_eq!(img.version, 0);
            assert_eq!(img.kernel, kernel);
            assert_eq!(img.ramdisk, ramdisk);
            assert_eq!(img.second, second);
            assert_eq!(img.dtb.len(), 0);
            assert_eq!(img.to_bytes().expect("an image is written"), bytes, "page {page}");
        }
    }

    #[test]
    fn a_version_0_rebuild_keeps_its_addresses_and_command_line() {
        let bytes = v0_image(&[0xAA; 5000], &[0xBB; 7000], &[0xCC; 1000], 4096);
        let mut img = BootImage::parse(&bytes).expect("a version 0 image is read");
        img.ramdisk = vec![0xDD; 20_000];

        let rebuilt = img.to_bytes().expect("an image is written");
        assert_eq!(u32::from_le_bytes(rebuilt[12..16].try_into().unwrap()), 0x8000_8000, "kernel address");
        assert_eq!(u32::from_le_bytes(rebuilt[20..24].try_into().unwrap()), 0x8200_0000, "ramdisk address");
        assert_eq!(u32::from_le_bytes(rebuilt[16..20].try_into().unwrap()), 20_000, "new ramdisk size");
        assert!(rebuilt[64..].starts_with(b"console=ttyMSM0,115200,n8"));
        let again = BootImage::parse(&rebuilt).expect("the rebuilt image is read");
        assert_eq!(again.version, 0);
        assert_eq!(again.ramdisk.len(), 20_000);
        assert_eq!(again.second, [0xCC; 1000], "the second stage is kept");
    }
}
